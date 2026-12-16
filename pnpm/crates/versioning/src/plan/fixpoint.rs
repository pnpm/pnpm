use super::{
    AssembleContext,
    BTreeMap,
    BTreeSet,
    BumpState,
    FixedGroupOutcome,
    PlanIndices,
    ReleaseBumpType,
    ReleaseCause,
    Version,
    VersionErrors,
    bump_at_least,
    compute_fixed_group_version,
    compute_new_version,
    epic_rebase_floor,
    max_bump_type_of,
    rebased_member_version,
};

struct RoundUpdates {
    old_versions: BTreeMap<String, Option<String>>,
    dirty_fixed_groups: BTreeSet<usize>,
    epics_to_bump: Vec<usize>,
}

/// Runs the incremental fixpoint loop until dependents, fixed groups, and epic
/// bands settle, returning every lane overflow observed across rounds.
pub(super) fn solve_fixpoint(
    ctx: &AssembleContext<'_>,
    indices: &PlanIndices<'_>,
    mut dirty_bump_dirs: BTreeSet<String>,
    state: &mut BTreeMap<String, BumpState>,
    new_versions: &mut BTreeMap<String, String>,
) -> VersionErrors {
    let mut active_epic_floors = vec![None; ctx.workspace.epics.len()];
    let mut unversioned = VersionErrors::new();
    while !dirty_bump_dirs.is_empty() {
        let round = compute_version_round(
            ctx,
            indices,
            &dirty_bump_dirs,
            state,
            new_versions,
            &mut active_epic_floors,
            &mut unversioned,
        );
        dirty_bump_dirs.clear();
        propagate_round(ctx, indices, &round, new_versions, state, &mut dirty_bump_dirs);
    }
    unversioned
}

fn compute_version_round(
    ctx: &AssembleContext<'_>,
    indices: &PlanIndices<'_>,
    dirty_bump_dirs: &BTreeSet<String>,
    state: &BTreeMap<String, BumpState>,
    new_versions: &mut BTreeMap<String, String>,
    active_epic_floors: &mut [Option<u64>],
    unversioned: &mut VersionErrors,
) -> RoundUpdates {
    let mut old_versions = BTreeMap::new();
    let mut dirty_fixed_groups = BTreeSet::new();
    let mut dirty_epics = BTreeSet::new();

    apply_dirty_own_versions(
        ctx,
        indices,
        dirty_bump_dirs,
        state,
        new_versions,
        &mut old_versions,
        &mut dirty_fixed_groups,
        &mut dirty_epics,
        unversioned,
    );
    apply_dirty_fixed_groups(
        ctx,
        indices,
        &dirty_fixed_groups,
        state,
        new_versions,
        &mut old_versions,
        &mut dirty_epics,
        unversioned,
    );
    let epics_to_bump = apply_dirty_epics(
        ctx,
        indices,
        &dirty_epics,
        state,
        new_versions,
        &mut old_versions,
        active_epic_floors,
        unversioned,
    );

    RoundUpdates { old_versions, dirty_fixed_groups, epics_to_bump }
}

#[expect(clippy::too_many_arguments, reason = "internal round-state buffers")]
fn apply_dirty_own_versions(
    ctx: &AssembleContext<'_>,
    indices: &PlanIndices<'_>,
    dirty_bump_dirs: &BTreeSet<String>,
    state: &BTreeMap<String, BumpState>,
    new_versions: &mut BTreeMap<String, String>,
    old_versions: &mut BTreeMap<String, Option<String>>,
    dirty_fixed_groups: &mut BTreeSet<usize>,
    dirty_epics: &mut BTreeSet<usize>,
    unversioned: &mut VersionErrors,
) {
    for dir in dirty_bump_dirs {
        let participant = &ctx.workspace.participants[dir.as_str()];
        let pkg_state = &state[dir.as_str()];
        let version_result = compute_new_version(
            participant,
            pkg_state.bump_type,
            ctx.workspace.lanes_by_dir.get(dir).map(String::as_str),
            indices.intents.cumulative_bump(dir, pkg_state.bump_type),
            ctx.opts.unpublished_dirs.contains(dir),
        );
        match version_result {
            Ok(version) => set_new_version(new_versions, old_versions, dir, version),
            Err(error) => {
                remove_new_version(new_versions, old_versions, dir);
                unversioned.insert(dir.clone(), error);
            }
        }
        indices.groups.mark_fixed_groups_for(dir, dirty_fixed_groups);
        indices.groups.mark_epics_for(dir, dirty_epics);
    }
}

#[expect(clippy::too_many_arguments, reason = "internal round-state buffers")]
fn apply_dirty_fixed_groups(
    ctx: &AssembleContext<'_>,
    indices: &PlanIndices<'_>,
    dirty_fixed_groups: &BTreeSet<usize>,
    state: &BTreeMap<String, BumpState>,
    new_versions: &mut BTreeMap<String, String>,
    old_versions: &mut BTreeMap<String, Option<String>>,
    dirty_epics: &mut BTreeSet<usize>,
    unversioned: &mut VersionErrors,
) {
    let cumulative =
        |dir: &str, planned: ReleaseBumpType| indices.intents.cumulative_bump(dir, planned);
    for &group_idx in dirty_fixed_groups {
        let group = &ctx.workspace.fixed_groups[group_idx];
        match compute_fixed_group_version(
            &ctx.workspace.participants,
            state,
            &cumulative,
            group,
            &ctx.workspace.lanes_by_dir,
        ) {
            FixedGroupOutcome::Empty => {}
            FixedGroupOutcome::Version(shared_version) => {
                apply_fixed_group_shared_version(
                    group,
                    &shared_version,
                    indices,
                    state,
                    new_versions,
                    old_versions,
                    dirty_epics,
                );
            }
            // Recorded for every member, including any that join the plan in
            // a later pass.
            FixedGroupOutcome::Overflow(overflow) => {
                for dir in group {
                    remove_new_version(new_versions, old_versions, dir);
                    unversioned.insert(dir.clone(), overflow.clone());
                    indices.groups.mark_epics_for(dir, dirty_epics);
                }
            }
        }
    }
}

fn apply_fixed_group_shared_version(
    group: &[String],
    shared_version: &str,
    indices: &PlanIndices<'_>,
    state: &BTreeMap<String, BumpState>,
    new_versions: &mut BTreeMap<String, String>,
    old_versions: &mut BTreeMap<String, Option<String>>,
    dirty_epics: &mut BTreeSet<usize>,
) {
    for dir in group {
        if !state.contains_key(dir) {
            continue;
        }
        set_new_version(new_versions, old_versions, dir, shared_version.to_string());
        indices.groups.mark_epics_for(dir, dirty_epics);
    }
}

#[expect(clippy::too_many_arguments, reason = "internal round-state buffers")]
fn apply_dirty_epics(
    ctx: &AssembleContext<'_>,
    indices: &PlanIndices<'_>,
    dirty_epics: &BTreeSet<usize>,
    state: &BTreeMap<String, BumpState>,
    new_versions: &mut BTreeMap<String, String>,
    old_versions: &mut BTreeMap<String, Option<String>>,
    active_epic_floors: &mut [Option<u64>],
    unversioned: &mut VersionErrors,
) -> Vec<usize> {
    let mut epics_to_bump = Vec::new();
    for &epic_idx in dirty_epics {
        let epic = &ctx.workspace.epics[epic_idx];
        let new_floor = epic_rebase_floor(epic, &ctx.workspace.participants, new_versions);
        let floor_changed = new_floor != active_epic_floors[epic_idx];
        active_epic_floors[epic_idx] = new_floor;
        let Some(floor) = new_floor else {
            continue;
        };
        let target = format!("{floor}.0.0");
        if floor_changed {
            epics_to_bump.push(epic_idx);
            let members: Vec<String> = epic.member_dirs
                .iter()
                .filter(|dir| state.contains_key(*dir))
                .cloned()
                .collect();
            rebase_epic_members(ctx, &members, &target, new_versions, old_versions, unversioned);
            continue;
        }
        let touched: Vec<String> = old_versions
            .keys()
            .filter(|dir| {
                state.contains_key(*dir) && indices.groups.epic_of_member(dir) == Some(epic_idx)
            })
            .cloned()
            .collect();
        rebase_epic_members(ctx, &touched, &target, new_versions, old_versions, unversioned);
    }
    epics_to_bump
}

fn rebase_epic_members(
    ctx: &AssembleContext<'_>,
    member_dirs: &[String],
    target: &str,
    new_versions: &mut BTreeMap<String, String>,
    old_versions: &mut BTreeMap<String, Option<String>>,
    unversioned: &mut VersionErrors,
) {
    for member_dir in member_dirs {
        let current = ctx.workspace.participants[member_dir.as_str()]
            .parsed_version
            .version();
        let lane = ctx.workspace.lanes_by_dir.get(member_dir);
        match rebased_member_version(current, target, lane) {
            Ok(version) => set_new_version(new_versions, old_versions, member_dir, version),
            Err(error) => {
                remove_new_version(new_versions, old_versions, member_dir);
                unversioned.insert(member_dir.clone(), error);
            }
        }
    }
}

fn set_new_version(
    new_versions: &mut BTreeMap<String, String>,
    old_versions: &mut BTreeMap<String, Option<String>>,
    dir: &str,
    version: String,
) {
    if !old_versions.contains_key(dir) {
        old_versions.insert(dir.to_string(), new_versions.get(dir).cloned());
    }
    new_versions.insert(dir.to_string(), version);
}

fn remove_new_version(
    new_versions: &mut BTreeMap<String, String>,
    old_versions: &mut BTreeMap<String, Option<String>>,
    dir: &str,
) {
    if !old_versions.contains_key(dir) {
        old_versions.insert(dir.to_string(), new_versions.get(dir).cloned());
    }
    new_versions.remove(dir);
}

fn propagate_round(
    ctx: &AssembleContext<'_>,
    indices: &PlanIndices<'_>,
    round: &RoundUpdates,
    new_versions: &BTreeMap<String, String>,
    state: &mut BTreeMap<String, BumpState>,
    next_dirty: &mut BTreeSet<String>,
) {
    propagate_dependency_bumps(indices, &round.old_versions, new_versions, state, next_dirty);
    propagate_fixed_group_bumps(ctx, &round.dirty_fixed_groups, state, next_dirty);
    propagate_epic_bumps(ctx, &round.epics_to_bump, state, next_dirty);
}

fn propagate_dependency_bumps(
    indices: &PlanIndices<'_>,
    old_versions: &BTreeMap<String, Option<String>>,
    new_versions: &BTreeMap<String, String>,
    state: &mut BTreeMap<String, BumpState>,
    next_dirty: &mut BTreeSet<String>,
) {
    for (target_dir, old_version) in old_versions {
        let Some(target_new_version) = new_versions.get(target_dir) else {
            continue;
        };
        if old_version.as_deref() == Some(target_new_version.as_str()) {
            continue;
        }
        let edges = indices.reverse_deps.edges_for(target_dir);
        if edges.is_empty() {
            continue;
        }
        propagate_target_dependents(edges, target_new_version, state, next_dirty);
    }
}

fn propagate_target_dependents(
    edges: &[super::indices::DependentEdge<'_>],
    target_new_version: &str,
    state: &mut BTreeMap<String, BumpState>,
    next_dirty: &mut BTreeSet<String>,
) {
    let parsed_version = Version::parse(target_new_version).ok();
    for edge in edges {
        if edge.accepts(parsed_version.as_ref()) {
            continue;
        }
        if bump_at_least(
            state,
            edge.dependent_dir,
            ReleaseBumpType::Patch,
            ReleaseCause::Dependencies,
        ) {
            next_dirty.insert(edge.dependent_dir.to_string());
        }
        let dep_updates = &mut state
            .get_mut(edge.dependent_dir)
            .expect("bump_at_least inserted the state")
            .dependency_updates;
        if dep_updates
            .get(edge.target_name)
            .is_none_or(|existing| existing != target_new_version)
        {
            dep_updates.insert(edge.target_name.to_string(), target_new_version.to_string());
        }
    }
}

fn propagate_fixed_group_bumps(
    ctx: &AssembleContext<'_>,
    dirty_fixed_groups: &BTreeSet<usize>,
    state: &mut BTreeMap<String, BumpState>,
    next_dirty: &mut BTreeSet<String>,
) {
    for &group_idx in dirty_fixed_groups {
        let group = &ctx.workspace.fixed_groups[group_idx];
        let Some(group_bump) = max_bump_type_of(
            group
                .iter()
                .filter_map(|dir| state.get(dir).map(|entry| entry.bump_type)),
        ) else {
            continue;
        };
        for dir in group {
            if bump_at_least(state, dir, group_bump, ReleaseCause::Fixed) {
                next_dirty.insert(dir.clone());
            }
        }
    }
}

fn propagate_epic_bumps(
    ctx: &AssembleContext<'_>,
    epics_to_bump: &[usize],
    state: &mut BTreeMap<String, BumpState>,
    next_dirty: &mut BTreeSet<String>,
) {
    // When the lead crosses to a new stable major, every member re-bases
    // to the band floor. Seed a release for each so the override in
    // apply_dirty_epics has a version to replace and dependents propagate.
    for &epic_idx in epics_to_bump {
        for member_dir in &ctx.workspace.epics[epic_idx].member_dirs {
            if bump_at_least(state, member_dir, ReleaseBumpType::Major, ReleaseCause::Epic) {
                next_dirty.insert(member_dir.clone());
            }
        }
    }
}
