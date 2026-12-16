use std::{
    cell::OnceCell,
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
        HashSet,
    },
};

use node_semver::{
    Range,
    Version,
};
use pnpm_semver_include_prerelease::parse_strict_semver_range;

use super::{
    Participant,
    ResolvedEpic,
    ResolvedWorkspace,
    materialize_workspace_range,
};
use crate::{
    intents::{
        ChangeIntent,
        IntentBumpType,
    },
    ledger::PackageConsumption,
    settings::ReleaseBumpType,
};

/// Intents affecting a single participant in input order together with their
/// highest release bump.
pub(super) struct ParticipantIntents<'i> {
    pub(super) intents: Vec<&'i ChangeIntent>,
    pub(super) max_bump: ReleaseBumpType,
}

/// Workspace-wide intent indices built once per plan assembly.
pub(super) struct PlanIntents<'i> {
    pub(super) pending_by_dir: HashMap<&'i str, ParticipantIntents<'i>>,
    pub(super) lane_consumed_by_dir: HashMap<&'i str, ParticipantIntents<'i>>,
}

impl PlanIntents<'_> {
    /// The bump a graduating package's version has to clear: the planned bump,
    /// widened by every bump its lane already consumed.
    pub(super) fn cumulative_bump(&self, dir: &str, planned: ReleaseBumpType) -> ReleaseBumpType {
        self.lane_consumed_by_dir
            .get(dir)
            .map(|lane_consumed| lane_consumed.max_bump.max(planned))
            .unwrap_or(planned)
    }
}

enum ParsedDepRange {
    Unconstrained,
    Invalid,
    Range(Range),
}

pub(super) struct DependentEdge<'a> {
    pub(super) dependent_dir: &'a str,
    pub(super) target_name: &'a str,
    spec: &'a str,
    target_current_version: &'a str,
    accepted_range: OnceCell<ParsedDepRange>,
}

impl DependentEdge<'_> {
    pub(super) fn accepts(&self, parsed_version: Option<&Version>) -> bool {
        let accepted = self.accepted_range.get_or_init(|| {
            let Some(materialized) =
                materialize_workspace_range(self.spec, self.target_current_version)
            else {
                return ParsedDepRange::Unconstrained;
            };
            match parse_strict_semver_range(&materialized) {
                Some(range) => ParsedDepRange::Range(range),
                None => ParsedDepRange::Invalid,
            }
        });
        match (accepted, parsed_version) {
            (ParsedDepRange::Unconstrained, _) => true,
            (ParsedDepRange::Invalid, _) | (_, None) => false,
            (ParsedDepRange::Range(range), Some(version)) => version.satisfies(range),
        }
    }
}

/// Reverse dependency adjacency index keyed by dependency target directory,
/// built and parsed lazily as targets participate in propagation.
pub(super) struct ReverseDepIndex<'a> {
    participants: &'a BTreeMap<String, Participant<'a>>,
    dependents_by_target: OnceCell<HashMap<&'a str, Vec<DependentEdge<'a>>>>,
}

impl<'a> ReverseDepIndex<'a> {
    fn new(participants: &'a BTreeMap<String, Participant<'a>>) -> Self {
        Self { participants, dependents_by_target: OnceCell::new() }
    }

    pub(super) fn edges_for(&self, target_dir: &str) -> &[DependentEdge<'a>] {
        self.dependents_by_target
            .get_or_init(|| build_reverse_dep_map(self.participants))
            .get(target_dir)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

/// Reverse lookup from participant directory to fixed groups and epics.
pub(super) struct GroupIndex<'a> {
    fixed_groups_by_dir: HashMap<&'a str, Vec<usize>>,
    component_of_group: Vec<usize>,
    fixed_group_components: Vec<Vec<usize>>,
    epics_by_lead_dir: HashMap<&'a str, Vec<usize>>,
    epic_by_member_dir: HashMap<&'a str, usize>,
}

impl GroupIndex<'_> {
    pub(super) fn mark_fixed_groups_for(&self, dir: &str, dirty: &mut BTreeSet<usize>) {
        let Some(groups) = self.fixed_groups_by_dir.get(dir) else {
            return;
        };
        for &group_idx in groups {
            let component = &self.fixed_group_components[self.component_of_group[group_idx]];
            if let Some(&first_group) = component.first()
                && !dirty.contains(&first_group)
            {
                dirty.extend(component);
            }
        }
    }

    pub(super) fn mark_epics_for(&self, dir: &str, dirty: &mut BTreeSet<usize>) {
        if let Some(epics) = self.epics_by_lead_dir.get(dir) {
            dirty.extend(epics);
        }
        if let Some(&epic_idx) = self.epic_by_member_dir.get(dir) {
            dirty.insert(epic_idx);
        }
    }

    pub(super) fn epics_led_by(&self, dir: &str) -> &[usize] {
        self.epics_by_lead_dir
            .get(dir)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

pub(super) struct PlanIndices<'a> {
    pub(super) intents: PlanIntents<'a>,
    pub(super) reverse_deps: ReverseDepIndex<'a>,
    pub(super) groups: GroupIndex<'a>,
}

pub(super) fn build_plan_indices<'a>(
    workspace: &'a ResolvedWorkspace<'a>,
    intents: &'a [ChangeIntent],
    intent_bumps: &'a HashMap<String, BTreeMap<String, IntentBumpType>>,
    consumption: &HashMap<String, PackageConsumption>,
) -> PlanIndices<'a> {
    PlanIndices {
        intents: collect_plan_intents(intents, intent_bumps, consumption),
        reverse_deps: ReverseDepIndex::new(&workspace.participants),
        groups: build_group_index(&workspace.fixed_groups, &workspace.epics),
    }
}

fn collect_plan_intents<'a>(
    intents: &'a [ChangeIntent],
    intent_bumps: &'a HashMap<String, BTreeMap<String, IntentBumpType>>,
    consumption: &HashMap<String, PackageConsumption>,
) -> PlanIntents<'a> {
    let mut pending_by_dir: HashMap<&'a str, ParticipantIntents<'a>> = HashMap::new();
    let mut lane_consumed_by_dir: HashMap<&'a str, ParticipantIntents<'a>> = HashMap::new();

    for intent in intents {
        let Some(by_dir) = intent_bumps.get(&intent.id) else {
            continue;
        };
        index_intent_releases(
            intent,
            by_dir,
            consumption,
            &mut pending_by_dir,
            &mut lane_consumed_by_dir,
        );
    }

    PlanIntents { pending_by_dir, lane_consumed_by_dir }
}

fn index_intent_releases<'a>(
    intent: &'a ChangeIntent,
    by_dir: &'a BTreeMap<String, IntentBumpType>,
    consumption: &HashMap<String, PackageConsumption>,
    pending_by_dir: &mut HashMap<&'a str, ParticipantIntents<'a>>,
    lane_consumed_by_dir: &mut HashMap<&'a str, ParticipantIntents<'a>>,
) {
    for (dir, &bump) in by_dir {
        let Some(release_bump) = bump.release() else {
            continue;
        };
        let dir_key = dir.as_str();
        let pkg_consumption = consumption.get(dir_key);
        if !pkg_consumption.is_some_and(|entry| entry.all_ids.contains(&intent.id)) {
            record_participant_intent(pending_by_dir, dir_key, intent, release_bump);
        }
        if pkg_consumption.is_some_and(|entry| entry.prerelease_only_ids.contains(&intent.id)) {
            record_participant_intent(lane_consumed_by_dir, dir_key, intent, release_bump);
        }
    }
}

fn record_participant_intent<'a>(
    by_dir: &mut HashMap<&'a str, ParticipantIntents<'a>>,
    dir: &'a str,
    intent: &'a ChangeIntent,
    release_bump: ReleaseBumpType,
) {
    let entry = by_dir
        .entry(dir)
        .or_insert_with(|| ParticipantIntents { intents: Vec::new(), max_bump: release_bump });
    entry.intents.push(intent);
    entry.max_bump = entry.max_bump.max(release_bump);
}

fn build_reverse_dep_map<'a>(
    participants: &'a BTreeMap<String, Participant<'a>>,
) -> HashMap<&'a str, Vec<DependentEdge<'a>>> {
    let mut dependents_by_target: HashMap<&'a str, Vec<DependentEdge<'a>>> = HashMap::new();
    for participant in participants.values() {
        for dep in &participant.internal_deps {
            if !dep.spec.starts_with("workspace:") {
                continue;
            }
            let Some(target) = participants.get(dep.target_dir.as_str()) else {
                continue;
            };
            dependents_by_target
                .entry(target.dir.as_str())
                .or_default()
                .push(DependentEdge {
                    dependent_dir: participant.dir.as_str(),
                    target_name: dep.target_name.as_str(),
                    spec: dep.spec,
                    target_current_version: target.current_version,
                    accepted_range: OnceCell::new(),
                });
        }
    }
    dependents_by_target
}

fn build_group_index<'a>(
    fixed_groups: &'a [Vec<String>],
    epics: &'a [ResolvedEpic],
) -> GroupIndex<'a> {
    let mut fixed_groups_by_dir: HashMap<&'a str, Vec<usize>> = HashMap::new();
    for (group_idx, group) in fixed_groups.iter().enumerate() {
        for dir in group {
            let entry = fixed_groups_by_dir.entry(dir.as_str()).or_default();
            if entry.last() != Some(&group_idx) {
                entry.push(group_idx);
            }
        }
    }
    let (component_of_group, fixed_group_components) =
        build_fixed_group_components(fixed_groups, &fixed_groups_by_dir);

    let mut epics_by_lead_dir: HashMap<&'a str, Vec<usize>> = HashMap::new();
    let mut epic_by_member_dir: HashMap<&'a str, usize> = HashMap::new();
    for (epic_idx, epic) in epics.iter().enumerate() {
        epics_by_lead_dir
            .entry(epic.lead_dir.as_str())
            .or_default()
            .push(epic_idx);
        for member_dir in &epic.member_dirs {
            epic_by_member_dir.insert(member_dir.as_str(), epic_idx);
        }
    }

    GroupIndex {
        fixed_groups_by_dir,
        component_of_group,
        fixed_group_components,
        epics_by_lead_dir,
        epic_by_member_dir,
    }
}

fn build_fixed_group_components(
    fixed_groups: &[Vec<String>],
    fixed_groups_by_dir: &HashMap<&str, Vec<usize>>,
) -> (Vec<usize>, Vec<Vec<usize>>) {
    let mut component_of_group = vec![0; fixed_groups.len()];
    let mut components = Vec::new();
    let mut visited = vec![false; fixed_groups.len()];
    let mut visited_dirs = HashSet::new();
    for start_idx in 0..fixed_groups.len() {
        if visited[start_idx] {
            continue;
        }
        let component = collect_fixed_group_component(
            start_idx,
            fixed_groups,
            fixed_groups_by_dir,
            &mut visited,
            &mut visited_dirs,
        );
        let component_idx = components.len();
        for &group_idx in &component {
            component_of_group[group_idx] = component_idx;
        }
        components.push(component);
    }
    (component_of_group, components)
}

fn collect_fixed_group_component<'a>(
    start_idx: usize,
    fixed_groups: &'a [Vec<String>],
    fixed_groups_by_dir: &HashMap<&'a str, Vec<usize>>,
    visited: &mut [bool],
    visited_dirs: &mut HashSet<&'a str>,
) -> Vec<usize> {
    let mut component = BTreeSet::from([start_idx]);
    let mut queue = vec![start_idx];
    visited[start_idx] = true;
    while let Some(group_idx) = queue.pop() {
        for dir in &fixed_groups[group_idx] {
            if !visited_dirs.insert(dir.as_str()) {
                continue;
            }
            enqueue_overlapping_groups(
                fixed_groups_by_dir.get(dir.as_str()),
                visited,
                &mut component,
                &mut queue,
            );
        }
    }
    component.into_iter().collect()
}

fn enqueue_overlapping_groups(
    groups: Option<&Vec<usize>>,
    visited: &mut [bool],
    component: &mut BTreeSet<usize>,
    queue: &mut Vec<usize>,
) {
    let Some(groups) = groups else {
        return;
    };
    for &next_idx in groups {
        if visited[next_idx] {
            continue;
        }
        visited[next_idx] = true;
        component.insert(next_idx);
        queue.push(next_idx);
    }
}
