use super::{
    AssembleContext,
    BumpState,
    DependencyUpdate,
    PlannedRelease,
    ReleaseCause,
    indices::PlanIntents,
};
use crate::{
    error::VersioningError,
    intents::ChangeIntent,
    settings::ReleaseBumpType,
};
use std::collections::{
    BTreeMap,
    BTreeSet,
    HashMap,
    HashSet,
};

/// Seed the state with the bump each participant's own intents ask for,
/// returning the set of seeded directories.
pub(super) fn seed_bumps(
    ctx: &AssembleContext<'_>,
    intents: &PlanIntents<'_>,
    selection: Option<&HashSet<String>>,
    state: &mut BTreeMap<String, BumpState>,
) -> BTreeSet<String> {
    let mut dirty = BTreeSet::new();
    seed_pending_bumps(intents, selection, state, &mut dirty);
    seed_graduated_bumps(ctx, intents, selection, state, &mut dirty);
    dirty
}

fn seed_pending_bumps(
    intents: &PlanIntents<'_>,
    selection: Option<&HashSet<String>>,
    state: &mut BTreeMap<String, BumpState>,
    dirty: &mut BTreeSet<String>,
) {
    if let Some(selected) = selection
        && selected.len() <= intents.pending_by_dir.len()
    {
        for dir in selected {
            let bump = intents.pending_by_dir.get(dir.as_str()).map(|entry| entry.max_bump);
            record_seeded_bump(state, dirty, dir, bump);
        }
        return;
    }
    for (&dir, pending) in &intents.pending_by_dir {
        if selection.is_none_or(|selected| selected.contains(dir)) {
            record_seeded_bump(state, dirty, dir, Some(pending.max_bump));
        }
    }
}

/// A package that left its lane releases the accumulated stable version
/// even when no new intents are pending.
fn seed_graduated_bumps(
    ctx: &AssembleContext<'_>,
    intents: &PlanIntents<'_>,
    selection: Option<&HashSet<String>>,
    state: &mut BTreeMap<String, BumpState>,
    dirty: &mut BTreeSet<String>,
) {
    if let Some(selected) = selection
        && selected.len() <= intents.lane_consumed_by_dir.len()
    {
        for dir in selected {
            let bump = (!ctx.workspace.lanes_by_dir.contains_key(dir))
                .then(|| intents.lane_consumed_by_dir.get(dir.as_str()))
                .flatten()
                .map(|entry| entry.max_bump);
            record_seeded_bump(state, dirty, dir, bump);
        }
        return;
    }
    for (&dir, lane_consumed) in &intents.lane_consumed_by_dir {
        let on_lane = ctx.workspace.lanes_by_dir.contains_key(dir);
        if !on_lane && selection.is_none_or(|selected| selected.contains(dir)) {
            record_seeded_bump(state, dirty, dir, Some(lane_consumed.max_bump));
        }
    }
}

fn record_seeded_bump(
    state: &mut BTreeMap<String, BumpState>,
    dirty: &mut BTreeSet<String>,
    dir: &str,
    bump: Option<ReleaseBumpType>,
) {
    let Some(max_bump) = bump else {
        return;
    };
    if bump_at_least(state, dir, max_bump, ReleaseCause::Intent) {
        dirty.insert(dir.to_string());
    }
}

pub(super) fn planned_releases(
    ctx: &AssembleContext<'_>,
    intents: &PlanIntents<'_>,
    state: &BTreeMap<String, BumpState>,
    new_versions: &BTreeMap<String, String>,
) -> Vec<PlannedRelease> {
    let mut releases: Vec<PlannedRelease> = state
        .iter()
        .map(|(dir, pkg_state)| {
            let participant = &ctx.workspace.participants[dir.as_str()];
            PlannedRelease {
                name: participant.name.to_string(),
                dir: dir.clone(),
                root_dir: participant.root_dir.to_path_buf(),
                intents: changelog_intents(ctx, intents, dir),
                dependency_updates: pkg_state.dependency_updates
                    .iter()
                    .map(|(dep_name, new_version)| DependencyUpdate {
                        name: dep_name.clone(),
                        new_version: new_version.clone(),
                    })
                    .collect(),
                causes: pkg_state.causes
                    .iter()
                    .copied()
                    .collect(),
                version: crate::ReleaseVersion {
                    current: participant.current_version.to_string(),
                    next: match &ctx.opts.snapshot_suffix {
                        Some(suffix) => format!("0.0.0-{suffix}"),
                        None => new_versions[dir].clone(),
                    },
                    bump: pkg_state.bump_type,
                },
            }
        })
        .collect();
    releases.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.dir.cmp(&right.dir))
    });
    releases
}

/// The intents this release's changelog covers. A package still on a lane
/// leaves its lane-consumed intents for the graduating release.
fn changelog_intents(
    ctx: &AssembleContext<'_>,
    intents: &PlanIntents<'_>,
    dir: &str,
) -> Vec<ChangeIntent> {
    let mut consumed: Vec<ChangeIntent> = intents.pending_by_dir
        .get(dir)
        .map(|entry| {
            entry.intents
                .iter()
                .map(|&intent| intent.clone())
                .collect()
        })
        .unwrap_or_default();
    if !ctx.workspace.lanes_by_dir.contains_key(dir)
        && let Some(lane_consumed) = intents.lane_consumed_by_dir.get(dir)
    {
        consumed.extend(lane_consumed.intents.iter().map(|&intent| intent.clone()));
    }
    consumed
}

/// A published `package@version` identifies exactly one artifact, so two
/// projects that share a name cannot both release the same version, the
/// registry would reject the second publish, and the name-keyed ledger entry
/// would collide. Caught here, before any manifest is written, naming both
/// directories.
pub(super) fn assert_no_duplicate_release_identity(
    releases: &[PlannedRelease],
) -> Result<(), VersioningError> {
    let mut by_identity: HashMap<String, String> = HashMap::new();
    for release in releases {
        let identity = format!("{}@{}", release.name, release.version.next);
        if let Some(other) = by_identity.insert(identity.clone(), release.dir.clone()) {
            return Err(VersioningError::DuplicateRelease {
                identity,
                first_dir: other,
                second_dir: release.dir.clone(),
            });
        }
    }
    Ok(())
}

pub(super) fn bump_at_least(
    state: &mut BTreeMap<String, BumpState>,
    dir: &str,
    bump_type: ReleaseBumpType,
    cause: ReleaseCause,
) -> bool {
    let Some(existing) = state.get_mut(dir) else {
        state.insert(
            dir.to_string(),
            BumpState {
                bump_type,
                causes: BTreeSet::from([cause]),
                dependency_updates: BTreeMap::new(),
            },
        );
        return true;
    };
    existing.causes.insert(cause);
    if bump_type > existing.bump_type {
        existing.bump_type = bump_type;
        return true;
    }
    false
}
