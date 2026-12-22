use super::sort_variants;
use crate::{
    dep_path_compatibility::is_compatible_and_has_more_deps,
    dependencies_graph::DependenciesGraph,
    peer_dependents_dedupe::CollapseGuard,
};
use pnpm_deps_path::DepPath;
use pnpm_strongly_connected_components::StronglyConnectedComponents;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};

struct Component<'a> {
    groups: Vec<&'a Vec<DepPath>>,
    dependencies: HashSet<usize>,
    cyclic: bool,
}

// Break one pair per independent cycle, deferring parents of changed components
// until their children have settled in the next ordinary round.
pub(super) fn collapse_cycles(
    graph: &DependenciesGraph,
    duplicates: &[Vec<DepPath>],
    guard: CollapseGuard<'_>,
) -> HashMap<DepPath, DepPath> {
    let components = cycle_components(graph, duplicates);
    let mut changed = vec![false; components.len()];
    let mut replacements = HashMap::default();
    for (index, component) in components.iter().enumerate() {
        if component.dependencies
            .iter()
            .any(|dependency| changed[*dependency])
        {
            changed[index] = true;
            continue;
        }
        if !component.cyclic {
            continue;
        }
        if let Some((candidate, target)) = component.groups
            .iter()
            .find_map(|group| compatible_pair(graph, (*group).clone(), guard))
        {
            replacements.insert(candidate, target);
            changed[index] = true;
        }
    }
    replacements
}

fn compatible_pair(
    graph: &DependenciesGraph,
    group: Vec<DepPath>,
    guard: CollapseGuard<'_>,
) -> Option<(DepPath, DepPath)> {
    let mut paths = group;
    sort_variants(graph, &mut paths);
    while let Some(largest) = paths.pop() {
        let candidate = paths
            .iter()
            .rev()
            .find(|candidate| is_compatible_and_has_more_deps(graph, &largest, candidate, guard));
        if let Some(candidate) = candidate {
            return Some((candidate.clone(), largest));
        }
    }
    None
}

fn cycle_components<'a>(
    graph: &DependenciesGraph,
    duplicates: &'a [Vec<DepPath>],
) -> Vec<Component<'a>> {
    let by_id: HashMap<&str, usize> = duplicates
        .iter()
        .enumerate()
        .filter(|(_, group)| !group.is_empty())
        .map(|(index, group)| (graph[&group[0]].resolved_package_id.as_str(), index))
        .collect();
    let adjacency: Vec<_> = duplicates
        .iter()
        .map(|group| group_dependencies(graph, group, &by_id))
        .collect();
    let found = StronglyConnectedComponents::compute(&adjacency, &vec![false; adjacency.len()]);
    found
        .components()
        .iter()
        .enumerate()
        .map(|(index, nodes)| {
            component(index, nodes.clone(), found.component_ids(), &adjacency, duplicates)
        })
        .collect()
}

fn component<'a>(
    index: usize,
    mut nodes: Vec<usize>,
    component_of: &[usize],
    adjacency: &[Vec<usize>],
    duplicates: &'a [Vec<DepPath>],
) -> Component<'a> {
    nodes.sort_unstable();
    let cyclic = nodes.len() > 1 || adjacency[nodes[0]].contains(&nodes[0]);
    let mut dependencies = HashSet::default();
    for node in &nodes {
        for child in &adjacency[*node] {
            let child_component = component_of[*child];
            if child_component != index {
                dependencies.insert(child_component);
            }
        }
    }
    Component {
        groups: nodes
            .iter()
            .map(|node| &duplicates[*node])
            .collect(),
        dependencies,
        cyclic,
    }
}

fn group_dependencies(
    graph: &DependenciesGraph,
    group: &[DepPath],
    by_id: &HashMap<&str, usize>,
) -> Vec<usize> {
    let mut dependencies = HashSet::default();
    for variant in group {
        for child in graph[variant].edges.children.values() {
            if let Some(node) = graph.get(child)
                && let Some(index) = by_id.get(node.resolved_package_id.as_str())
            {
                dependencies.insert(*index);
            }
        }
    }
    let mut dependencies: Vec<_> = dependencies.into_iter().collect();
    dependencies.sort_unstable();
    dependencies
}
