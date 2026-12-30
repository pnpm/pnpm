//! Which cycle members an importer reaches only through the edges
//! [`Walker::cuts_cycle_edge`] cuts. The walk of the importer's dependencies
//! never visits those members, so their peers are resolved where the cut edge
//! is instead.

use super::{
    Walker,
    missing_names::children_graph_adjacency,
};
use crate::{
    node_id::NodeId,
    resolved_tree::{
        ChildEdge,
        DirectDep,
        ResolvedTree,
    },
};
use pnpm_strongly_connected_components::StronglyConnectedComponents;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    collections::VecDeque,
    sync::Arc,
};

/// The SCC table of one children graph, with the packages
/// [`Walker::cut_only_targets`] has to search.
#[derive(Debug, Default)]
pub(in super::super) struct CycleTable {
    pub(in super::super) scc_ids: Arc<HashMap<Arc<str>, usize>>,
    pub(in super::super) cut_search: Arc<CutTargetSearch>,
}

/// Bounds the search for cut-only targets, so that a graph whose cycles are
/// all entered at a member that reaches the rest costs no search.
#[derive(Debug, Default)]
pub(in super::super) struct CutTargetSearch {
    /// Members of peer-bearing cycles that do not reach every other member
    /// through the edges the walk keeps.
    partial_entries: HashSet<Arc<str>>,
    /// Packages that reach a cycle some package outside it enters at a
    /// partial entry, the members of that cycle included.
    scope: HashSet<Arc<str>>,
}

impl CycleTable {
    pub(in super::super) fn of(tree: &ResolvedTree) -> Self {
        let (pkg_ids, adjacency) = children_graph_adjacency(tree);
        let components =
            StronglyConnectedComponents::compute(&adjacency, &vec![false; adjacency.len()]);
        let cut_search = CutTargetSearch::of(tree, &pkg_ids, &adjacency, &components);
        let scc_ids = pkg_ids
            .into_iter()
            .zip(
                components
                    .component_ids()
                    .iter()
                    .copied(),
            )
            .collect();
        CycleTable { scc_ids: Arc::new(scc_ids), cut_search: Arc::new(cut_search) }
    }

    pub(super) fn has_peer_cycles(&self) -> bool {
        !self.cut_search.partial_entries.is_empty()
    }
}

impl CutTargetSearch {
    fn of(
        tree: &ResolvedTree,
        pkg_ids: &[Arc<str>],
        adjacency: &[Vec<usize>],
        components: &StronglyConnectedComponents,
    ) -> Self {
        if tree.all_peer_dep_names.is_empty() {
            return Self::default();
        }
        let mut partial: Vec<usize> = components
            .components()
            .iter()
            .filter(|members| members.len() > 1)
            .flat_map(|members| partial_entries_of(members, pkg_ids, adjacency, components))
            .collect();
        if partial.is_empty() {
            return Self::default();
        }
        let dependents = reversed(adjacency);
        let declares_peers = (0..pkg_ids.len()).filter(|&node| {
            tree.packages
                .get(&pkg_ids[node])
                .is_some_and(|pkg| !pkg.peer_set.taken().is_empty())
        });
        let bears_peers = reachable_from(declares_peers, &dependents);
        partial.retain(|&node| bears_peers[node]);
        let entered_partially = partial
            .iter()
            .copied()
            .filter(|&node| {
                dependents[node]
                    .iter()
                    .any(|&dependent| !components.shares_component(dependent, node))
            });
        let scope = reachable_from(entered_partially, &dependents);
        let ids_of = |nodes: &mut dyn Iterator<Item = usize>| {
            nodes
                .map(|node| Arc::clone(&pkg_ids[node]))
                .collect()
        };
        CutTargetSearch {
            partial_entries: ids_of(&mut partial.into_iter()),
            scope: ids_of(&mut (0..pkg_ids.len()).filter(|&node| scope[node])),
        }
    }

    /// How far the search from `direct` has to go.
    fn extent(&self, direct: &[DirectDep]) -> SearchExtent {
        let mut extent = SearchExtent::Nothing;
        for dep in direct {
            if self.scope.contains(&dep.id) {
                extent = SearchExtent::Scope;
            } else if self.partial_entries.contains(&dep.id) {
                return SearchExtent::Everything;
            }
        }
        extent
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SearchExtent {
    Nothing,
    /// Only [`CutTargetSearch::scope`].
    Scope,
    /// The importer itself enters a cycle that no package enters partially,
    /// which [`CutTargetSearch::scope`] does not cover.
    Everything,
}

/// The members of one cycle that the kept edges do not connect to every other
/// member. A kept edge leads to a later id, so only the first id can.
fn partial_entries_of(
    members: &[usize],
    pkg_ids: &[Arc<str>],
    adjacency: &[Vec<usize>],
    components: &StronglyConnectedComponents,
) -> Vec<usize> {
    let Some(&first) = members
        .iter()
        .min_by_key(|&&node| &pkg_ids[node])
    else {
        return Vec::new();
    };
    let mut reached = HashSet::from_iter([first]);
    let mut pending = vec![first];
    while let Some(node) = pending.pop() {
        for &child in &adjacency[node] {
            let is_kept =
                components.shares_component(node, child) && pkg_ids[child] > pkg_ids[node];
            if is_kept && reached.insert(child) {
                pending.push(child);
            }
        }
    }
    let first_reaches_all = reached.len() == members.len();
    members
        .iter()
        .copied()
        .filter(|&node| node != first || !first_reaches_all)
        .collect()
}

fn reversed(adjacency: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut dependents = vec![Vec::new(); adjacency.len()];
    for (node, children) in adjacency.iter().enumerate() {
        for &child in children {
            dependents[child].push(node);
        }
    }
    dependents
}

fn reachable_from(seeds: impl Iterator<Item = usize>, adjacency: &[Vec<usize>]) -> Vec<bool> {
    let mut reached = vec![false; adjacency.len()];
    let mut pending: Vec<usize> = seeds.collect();
    while let Some(node) = pending.pop() {
        if !std::mem::replace(&mut reached[node], true) {
            pending.extend(&adjacency[node]);
        }
    }
    reached
}

/// How the search first arrived at a package.
enum Arrival {
    Direct(NodeId),
    Child { parent: Arc<str>, edge: ChildEdge },
}

/// The packages one importer reaches, and the ones among them it reaches only
/// through a cut edge.
#[derive(Default)]
pub(super) struct CutOnlyTargets {
    arrivals: HashMap<Arc<str>, Arrival>,
    /// In the order the walk meets the cut edges. A target reached from an
    /// earlier target through kept edges is not listed.
    pub(super) targets: Vec<Arc<str>>,
}

/// The routes from an importer to its [`CutOnlyTargets`], merged into a
/// forest: every package is on it once.
pub(super) struct CutRoutes {
    pub(super) targets: HashSet<Arc<str>>,
    pub(super) starts: Vec<(Arc<str>, NodeId)>,
    pub(super) edges: HashMap<Arc<str>, Vec<ChildEdge>>,
}

impl CutOnlyTargets {
    pub(super) fn routes(&self) -> CutRoutes {
        let mut starts = Vec::new();
        let mut edges: HashMap<Arc<str>, Vec<ChildEdge>> = HashMap::default();
        let mut on_route: HashSet<&Arc<str>> = HashSet::default();
        for target in &self.targets {
            let mut pkg_id = target;
            while on_route.insert(pkg_id) {
                match &self.arrivals[pkg_id] {
                    Arrival::Direct(node_id) => {
                        starts.push((Arc::clone(pkg_id), node_id.clone()));
                        break;
                    }
                    Arrival::Child { parent, edge } => {
                        edges
                            .entry(Arc::clone(parent))
                            .or_default()
                            .push(edge.clone());
                        pkg_id = parent;
                    }
                }
            }
        }
        CutRoutes { targets: self.targets.iter().cloned().collect(), starts, edges }
    }

    /// The packages the importer goes through to reach `target`, its direct
    /// dependency first.
    pub(super) fn ancestors_of<'a>(&'a self, target: &'a Arc<str>) -> Vec<&'a Arc<str>> {
        let parent_of = |pkg_id: &&'a Arc<str>| match &self.arrivals[*pkg_id] {
            Arrival::Direct(_) => None,
            Arrival::Child { parent, .. } => Some(parent),
        };
        let mut ancestors: Vec<_> = std::iter::successors(parent_of(&target), parent_of).collect();
        ancestors.reverse();
        ancestors
    }

    pub(super) fn reached(&self) -> impl Iterator<Item = &Arc<str>> {
        self.arrivals.keys()
    }
}

/// A depth-first search in the order the final walk visits packages.
struct CutSearchWalk<'a> {
    tree: &'a ResolvedTree,
    scc_ids: &'a HashMap<Arc<str>, usize>,
    /// `None` searches the whole graph.
    scope: Option<&'a HashSet<Arc<str>>>,
    pending: Vec<(Arc<str>, Arrival)>,
    cut: VecDeque<(Arc<str>, Arrival)>,
    found: CutOnlyTargets,
}

impl CutSearchWalk<'_> {
    fn run(mut self) -> CutOnlyTargets {
        self.visit_pending();
        while let Some((target, arrival)) = self.cut.pop_front() {
            if self.found.arrivals.contains_key(&target) {
                continue;
            }
            self.found.targets.push(Arc::clone(&target));
            self.pending.push((target, arrival));
            self.visit_pending();
        }
        self.found
    }

    fn visit_pending(&mut self) {
        while let Some((pkg_id, arrival)) = self.pending.pop() {
            if self.found.arrivals.contains_key(&pkg_id) {
                continue;
            }
            self.found.arrivals.insert(Arc::clone(&pkg_id), arrival);
            self.queue_children(&pkg_id);
        }
    }

    fn queue_children(&mut self, pkg_id: &Arc<str>) {
        let Some(children) = self.tree.children_by_id.get(pkg_id) else { return };
        let mut edges: Vec<&ChildEdge> = children
            .iter()
            .filter(|edge| edge.pkg_id != *pkg_id)
            .filter(|edge| self.scope.is_none_or(|scope| scope.contains(&edge.pkg_id)))
            .collect();
        edges.sort_by(|left, right| left.alias.cmp(&right.alias));
        let (cut, kept): (Vec<&ChildEdge>, Vec<&ChildEdge>) = edges
            .into_iter()
            .partition(|edge| Walker::cuts_cycle_edge(self.scc_ids, pkg_id, &edge.pkg_id));
        let arrive = |edge: &ChildEdge| {
            let arrival = Arrival::Child { parent: Arc::clone(pkg_id), edge: edge.clone() };
            (Arc::clone(&edge.pkg_id), arrival)
        };
        self.cut.extend(cut.into_iter().map(arrive));
        self.pending.extend(kept.into_iter().rev().map(arrive));
    }
}

impl Walker<'_> {
    /// The cycle members `direct` reaches only through cut edges.
    pub(super) fn cut_only_targets(&self, direct: &[DirectDep]) -> CutOnlyTargets {
        let table = self.cycle_table();
        let scope = match table.cut_search.extent(direct) {
            SearchExtent::Nothing => return CutOnlyTargets::default(),
            SearchExtent::Scope => Some(&table.cut_search.scope),
            SearchExtent::Everything => None,
        };
        let (providers, own): (Vec<&DirectDep>, Vec<&DirectDep>) = direct
            .iter()
            .partition(|dep| self.opts.scope.hoisted_peer_provider_node_ids.contains(&dep.node_id));
        CutSearchWalk {
            tree: self.tree,
            scc_ids: &table.scc_ids,
            scope,
            pending: own
                .into_iter()
                .chain(providers)
                .rev()
                .map(|dep| (Arc::clone(&dep.id), Arrival::Direct(dep.node_id.clone())))
                .collect(),
            cut: VecDeque::new(),
            found: CutOnlyTargets::default(),
        }
        .run()
    }
}

#[cfg(test)]
mod tests;
