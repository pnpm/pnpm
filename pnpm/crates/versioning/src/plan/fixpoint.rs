use super::{
    AssembleContext,
    BumpState,
    ReleaseCause,
    epic_bands::{
        epic_rebase_floor,
        rebased_member_version,
    },
    indices::PlanIndices,
    propagation::bump_at_least,
    versions::{
        FixedGroupOutcome,
        VersionErrors,
        compute_fixed_group_version,
        compute_new_version,
        max_bump_type_of,
    },
};
use crate::settings::ReleaseBumpType;
use node_semver::Version;
use std::collections::{
    BTreeMap,
    BTreeSet,
};

struct RoundState<'a> {
    new_versions: &'a mut BTreeMap<String, String>,
    old_versions: BTreeMap<String, Option<String>>,
    dirty_fixed_groups: BTreeSet<usize>,
    dirty_epics: BTreeSet<usize>,
    epics_to_bump: BTreeSet<usize>,
    active_epic_floors: Vec<Option<u64>>,
    unversioned: VersionErrors,
}

impl<'a> RoundState<'a> {
    fn new(new_versions: &'a mut BTreeMap<String, String>, epic_count: usize) -> Self {
        Self {
            new_versions,
            old_versions: BTreeMap::new(),
            dirty_fixed_groups: BTreeSet::new(),
            dirty_epics: BTreeSet::new(),
            epics_to_bump: BTreeSet::new(),
            active_epic_floors: vec![None; epic_count],
            unversioned: VersionErrors::new(),
        }
    }

    fn reset_round(&mut self) {
        self.old_versions.clear();
        self.dirty_fixed_groups.clear();
        self.dirty_epics.clear();
        self.epics_to_bump.clear();
    }

    fn set_version(&mut self, dir: &str, version: String) {
        if !self.old_versions.contains_key(dir) {
            self.old_versions.insert(dir.to_string(), self.new_versions.get(dir).cloned());
        }
        self.new_versions.insert(dir.to_string(), version);
    }

    fn remove_version(&mut self, dir: &str) {
        if !self.old_versions.contains_key(dir) {
            self.old_versions.insert(dir.to_string(), self.new_versions.get(dir).cloned());
        }
        self.new_versions.remove(dir);
    }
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
    let mut round = RoundState::new(new_versions, ctx.workspace.epics.len());
    while !dirty_bump_dirs.is_empty() {
        round.reset_round();
        apply_dirty_own_versions(ctx, indices, &dirty_bump_dirs, state, &mut round);
        apply_dirty_fixed_groups(ctx, indices, state, &mut round);
        apply_dirty_epics(ctx, indices, state, &mut round);
        dirty_bump_dirs.clear();
        propagate_round(ctx, indices, &round, state, &mut dirty_bump_dirs);
    }
    round.unversioned
}

fn apply_dirty_own_versions(
    ctx: &AssembleContext<'_>,
    indices: &PlanIndices<'_>,
    dirty_bump_dirs: &BTreeSet<String>,
    state: &BTreeMap<String, BumpState>,
    round: &mut RoundState<'_>,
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
            Ok(version) => round.set_version(dir, version),
            Err(error) => {
                round.remove_version(dir);
                round.unversioned.insert(dir.clone(), error);
            }
        }
        indices.groups.mark_fixed_groups_for(dir, &mut round.dirty_fixed_groups);
        indices.groups.mark_epics_for(dir, &mut round.dirty_epics);
    }
}

fn apply_dirty_fixed_groups(
    ctx: &AssembleContext<'_>,
    indices: &PlanIndices<'_>,
    state: &BTreeMap<String, BumpState>,
    round: &mut RoundState<'_>,
) {
    let cumulative =
        |dir: &str, planned: ReleaseBumpType| indices.intents.cumulative_bump(dir, planned);
    let dirty_groups: Vec<usize> = round.dirty_fixed_groups
        .iter()
        .copied()
        .collect();
    for group_idx in dirty_groups {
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
                apply_fixed_group_shared_version(group, &shared_version, indices, state, round);
            }
            // Recorded for every member, including any that join the plan in
            // a later pass.
            FixedGroupOutcome::Overflow(overflow) => {
                for dir in group {
                    round.remove_version(dir);
                    round.unversioned.insert(dir.clone(), overflow.clone());
                    indices.groups.mark_epics_for(dir, &mut round.dirty_epics);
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
    round: &mut RoundState<'_>,
) {
    for dir in group {
        if !state.contains_key(dir) {
            continue;
        }
        round.set_version(dir, shared_version.to_string());
        indices.groups.mark_epics_for(dir, &mut round.dirty_epics);
    }
}

fn apply_dirty_epics(
    ctx: &AssembleContext<'_>,
    indices: &PlanIndices<'_>,
    state: &BTreeMap<String, BumpState>,
    round: &mut RoundState<'_>,
) {
    let mut pending = round.dirty_epics.clone();
    while let Some(epic_idx) = pending.pop_first() {
        let epic = &ctx.workspace.epics[epic_idx];
        let new_floor = epic_rebase_floor(epic, &ctx.workspace.participants, round.new_versions);
        let floor_changed = new_floor != round.active_epic_floors[epic_idx];
        round.active_epic_floors[epic_idx] = new_floor;
        let Some(floor) = new_floor else {
            continue;
        };
        let target = format!("{floor}.0.0");
        let members = epic_members_to_rebase(floor_changed, epic, state, round);
        if floor_changed {
            round.epics_to_bump.insert(epic_idx);
        }
        rebase_epic_members(ctx, indices, &members, &target, round, &mut pending);
    }
}

fn epic_members_to_rebase(
    floor_changed: bool,
    epic: &super::ResolvedEpic,
    state: &BTreeMap<String, BumpState>,
    round: &RoundState<'_>,
) -> Vec<String> {
    if floor_changed {
        return epic.member_dirs
            .iter()
            .filter(|dir| state.contains_key(*dir))
            .cloned()
            .collect();
    }
    if epic.member_dirs.len() <= round.old_versions.len() {
        return epic.member_dirs
            .iter()
            .filter(|dir| state.contains_key(*dir))
            .filter(|dir| round.old_versions.contains_key(*dir))
            .cloned()
            .collect();
    }
    round.old_versions
        .keys()
        .filter(|dir| state.contains_key(*dir))
        .filter(|dir| epic.member_dirs.contains(*dir))
        .cloned()
        .collect()
}

fn rebase_epic_members(
    ctx: &AssembleContext<'_>,
    indices: &PlanIndices<'_>,
    member_dirs: &[String],
    target: &str,
    round: &mut RoundState<'_>,
    pending_epics: &mut BTreeSet<usize>,
) {
    for member_dir in member_dirs {
        let current = ctx.workspace.participants[member_dir.as_str()]
            .parsed_version
            .version();
        let lane = ctx.workspace.lanes_by_dir.get(member_dir);
        let version_before = round.new_versions.get(member_dir).cloned();
        match rebased_member_version(current, target, lane) {
            Ok(version) => round.set_version(member_dir, version),
            Err(error) => {
                round.remove_version(member_dir);
                round.unversioned.insert(member_dir.clone(), error);
            }
        }
        if round.new_versions.get(member_dir) != version_before.as_ref() {
            pending_epics.extend(indices.groups.epics_led_by(member_dir));
        }
    }
}

fn propagate_round(
    ctx: &AssembleContext<'_>,
    indices: &PlanIndices<'_>,
    round: &RoundState<'_>,
    state: &mut BTreeMap<String, BumpState>,
    next_dirty: &mut BTreeSet<String>,
) {
    let mut fixed_groups_to_propagate = round.dirty_fixed_groups.clone();
    propagate_dependency_bumps(
        indices,
        &round.old_versions,
        round.new_versions,
        state,
        next_dirty,
        &mut fixed_groups_to_propagate,
    );
    propagate_epic_bumps(
        ctx,
        indices,
        &round.epics_to_bump,
        state,
        next_dirty,
        &mut fixed_groups_to_propagate,
    );
    propagate_fixed_group_bumps(ctx, &fixed_groups_to_propagate, state, next_dirty);
}

fn propagate_dependency_bumps(
    indices: &PlanIndices<'_>,
    old_versions: &BTreeMap<String, Option<String>>,
    new_versions: &BTreeMap<String, String>,
    state: &mut BTreeMap<String, BumpState>,
    next_dirty: &mut BTreeSet<String>,
    fixed_groups_to_propagate: &mut BTreeSet<usize>,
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
        propagate_target_dependents(
            indices,
            edges,
            target_new_version,
            state,
            next_dirty,
            fixed_groups_to_propagate,
        );
    }
}

fn propagate_target_dependents(
    indices: &PlanIndices<'_>,
    edges: &[super::indices::DependentEdge<'_>],
    target_new_version: &str,
    state: &mut BTreeMap<String, BumpState>,
    next_dirty: &mut BTreeSet<String>,
    fixed_groups_to_propagate: &mut BTreeSet<usize>,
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
            indices.groups.mark_fixed_groups_for(edge.dependent_dir, fixed_groups_to_propagate);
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
    indices: &PlanIndices<'_>,
    epics_to_bump: &BTreeSet<usize>,
    state: &mut BTreeMap<String, BumpState>,
    next_dirty: &mut BTreeSet<String>,
    fixed_groups_to_propagate: &mut BTreeSet<usize>,
) {
    // When the lead crosses to a new stable major, every member re-bases
    // to the band floor. Seed a release for each so the override in
    // apply_dirty_epics has a version to replace and dependents propagate.
    for &epic_idx in epics_to_bump {
        for member_dir in &ctx.workspace.epics[epic_idx].member_dirs {
            if bump_at_least(state, member_dir, ReleaseBumpType::Major, ReleaseCause::Epic) {
                next_dirty.insert(member_dir.clone());
                indices.groups.mark_fixed_groups_for(member_dir, fixed_groups_to_propagate);
            }
        }
    }
}
