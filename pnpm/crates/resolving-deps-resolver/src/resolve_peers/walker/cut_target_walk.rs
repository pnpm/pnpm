//! Resolving the peers of [`Walker::cut_only_targets`] where the importer
//! reaches them.

use super::{
    MissingSummary,
    NodeOutput,
    NodeWalkContext,
    PeerWalkMode,
    RootWalk,
    Walker,
    cut_targets::{
        CutOnlyTargets,
        CutRoutes,
    },
    walk_context::{
        ChildChains,
        NodeEntry,
    },
};
use crate::{
    dependencies_graph::{
        ParentChain,
        PeerDependencyIssues,
    },
    node_id::NodeId,
    resolve_peers::context::{
        ParentPkgInfo,
        ParentRefs,
        SharedChain,
    },
    resolved_tree::{
        ChildEdge,
        DependenciesTreeNode,
        DirectDep,
        TreeChildren,
    },
};
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    collections::{
        BTreeMap,
        VecDeque,
    },
    sync::Arc,
};

/// The final walk's handling of [`Walker::cut_only_targets`].
#[derive(Default)]
pub(super) struct CutTargetState {
    /// The targets of the importer being walked.
    planned: CutOnlyTargets,
    /// The planned targets no walked node has led to yet.
    unplaced: HashSet<Arc<str>>,
    /// Targets [`Walker::drain_pending_canonical_nodes`] still has to walk,
    /// with the position of the first cut edge that led to each.
    pub(super) positioned: VecDeque<(NodeId, CutPosition)>,
    /// The issues of each back-edge target's shared occurrence. Importers
    /// link that one occurrence, so its issues are theirs too.
    issues: HashMap<Arc<str>, CutTargetIssues>,
}

struct CutTargetIssues {
    issues: PeerDependencyIssues,
    /// How many packages above the target the parent chains start with.
    ancestor_count: usize,
}

impl CutTargetIssues {
    /// The issues as an importer sees them that reaches the target below
    /// `ancestors`.
    fn below(&self, ancestors: &SharedChain<Arc<str>>) -> PeerDependencyIssues {
        let mut issues = self.issues.clone();
        let missing = issues.missing
            .values_mut()
            .flatten()
            .map(|issue| &mut issue.parents);
        let bad = issues.bad
            .values_mut()
            .flatten()
            .map(|issue| &mut issue.parents);
        for ParentChain(chain) in missing.chain(bad) {
            *chain = chain
                .to_root_vec()
                .into_iter()
                .skip(self.ancestor_count)
                .fold(ancestors.clone(), |rebased, name| rebased.pushed(name));
        }
        issues
    }
}

/// The parent context a cut edge's target would have been walked in.
pub(super) struct CutPosition {
    parent_refs: Arc<ParentRefs>,
    parent_dep_paths: Arc<HashMap<String, ParentPkgInfo>>,
    chains: ChildChains,
}

impl CutPosition {
    fn of(walk: &NodeWalkContext<'_>) -> Self {
        CutPosition {
            parent_refs: Arc::clone(walk.parent_refs),
            parent_dep_paths: Arc::clone(walk.parent_dep_paths),
            chains: ChildChains {
                names: walk.chain_names.clone(),
                node_ids: walk.parent_node_ids.clone(),
                pkg_ids: walk.parent_pkg_ids.clone(),
            },
        }
    }

    pub(super) fn at_importer(
        parent_refs: Arc<ParentRefs>,
        parent_dep_paths: Arc<HashMap<String, ParentPkgInfo>>,
    ) -> Self {
        CutPosition {
            parent_refs,
            parent_dep_paths,
            chains: ChildChains {
                names: SharedChain::default(),
                node_ids: SharedChain::default(),
                pkg_ids: SharedChain::default(),
            },
        }
    }

    pub(super) fn context(&self) -> NodeWalkContext<'_> {
        self.chains.context(&self.parent_refs, &self.parent_dep_paths)
    }
}

/// One importer's walk of [`CutRoutes`].
struct CutRouteWalk<'a> {
    routes: &'a CutRoutes,
    /// The peers missing below the targets of each cycle.
    missing_by_scc: HashMap<usize, HashSet<String>>,
    summaries: Vec<Arc<MissingSummary>>,
}

impl Walker<'_> {
    /// Remember which back-edge targets the final walk of `direct` has to
    /// resolve at the position of the cut edge.
    pub(in super::super) fn plan_cut_only_targets(&mut self, direct: &[DirectDep]) {
        let planned = self.cut_only_targets(direct);
        self.traversal.cut_targets.unplaced = planned.targets
            .iter()
            .cloned()
            .collect();
        self.traversal.cut_targets.planned = planned;
    }

    /// Queue the cut-only targets among the `children` of a node at that
    /// node's child context. The first node to reach a target decides.
    pub(super) fn queue_cut_only_children(
        &mut self,
        node_id: &NodeId,
        entry: &NodeEntry,
        children: &BTreeMap<String, NodeId>,
        child_walk: &NodeWalkContext<'_>,
    ) {
        if self.traversal.cut_targets.unplaced.is_empty() {
            return;
        }
        let scc_ids = self.canonical_scc();
        for child_node_id in children.values() {
            let Some(child) = self.tree.dependencies_tree.get(child_node_id) else { continue };
            let child_pkg_id = Arc::clone(&child.resolved_package_id);
            if !Self::cuts_cycle_edge(&scc_ids, &entry.pkg.id, &child_pkg_id)
                || !self.traversal.cut_targets.unplaced.remove(&child_pkg_id)
            {
                continue;
            }
            let target = self.canonical_backedge_node(&child_pkg_id, entry.depth + 1);
            if !self.traversal.visited_this_call.contains(&target) {
                let position = self.cut_position(node_id, entry, child_walk);
                self.traversal.cut_targets.positioned.push_back((target, position));
            }
        }
    }

    /// The context `node_id` gives the targets of its cut edges: `child_walk`
    /// plus the providers behind those same edges, which the walk of the kept
    /// edges leaves out.
    fn cut_position(
        &mut self,
        node_id: &NodeId,
        entry: &NodeEntry,
        child_walk: &NodeWalkContext<'_>,
    ) -> CutPosition {
        let mut position = CutPosition::of(child_walk);
        let own = self.cut_provider_refs(entry);
        if !own.is_empty() {
            let refs = Arc::make_mut(&mut position.parent_refs);
            self.apply_own_parent_refs(refs, &own, node_id);
            position.parent_dep_paths = self.record_child_parent_context(
                &position.parent_refs,
                &own,
                true,
                child_walk.parent_dep_paths,
            );
        }
        position
    }

    /// The peer providers behind the cut edges of a package, as their shared
    /// occurrences.
    fn cut_provider_refs(&mut self, entry: &NodeEntry) -> ParentRefs {
        let scc_ids = self.canonical_scc();
        let edges = self.tree.children_by_id
            .get(&entry.pkg.id)
            .cloned()
            .unwrap_or_default();
        let mut providers = BTreeMap::new();
        for edge in edges
            .iter()
            .filter(|edge| edge.pkg_id != entry.pkg.id)
        {
            let is_provider = Self::cuts_cycle_edge(&scc_ids, &entry.pkg.id, &edge.pkg_id)
                && self.tree.packages
                    .get(&edge.pkg_id)
                    .is_some_and(|pkg| self.is_peer_relevant(&edge.alias, pkg));
            if is_provider {
                let provider = self.canonical_backedge_node(&edge.pkg_id, entry.depth + 1);
                providers.insert(edge.alias.clone(), provider);
            }
        }
        self.peer_provider_parent_refs(&providers)
    }

    /// Resolve a back-edge target's shared occurrence. Its issues are kept
    /// apart: only the importers without another position for the target
    /// report them, see [`Self::publish_cut_only_issues`].
    pub(super) fn resolve_canonical_node(
        &mut self,
        node_id: &NodeId,
        walk: &NodeWalkContext<'_>,
    ) -> NodeOutput {
        let importer_issues = std::mem::take(&mut self.output.issues);
        let output = self.resolve_node(node_id, walk);
        let issues = std::mem::replace(&mut self.output.issues, importer_issues);
        if !issues.missing.is_empty() || !issues.bad.is_empty() {
            let pkg_id = Arc::clone(&self.tree.dependencies_tree[node_id].resolved_package_id);
            let ancestor_count = walk.chain_names.iter().count();
            self.traversal.cut_targets.issues.insert(
                pkg_id,
                CutTargetIssues { issues, ancestor_count },
            );
        }
        output
    }

    /// Report the issues of the planned targets for the importer being
    /// walked, whichever importer's walk resolved them.
    pub(in super::super) fn publish_cut_only_issues(&mut self) {
        let planned = std::mem::take(&mut self.traversal.cut_targets.planned);
        for target in &planned.targets {
            let Some(target_issues) = self.traversal.cut_targets.issues.get(target) else {
                continue;
            };
            let ancestors = planned
                .ancestors_of(target)
                .into_iter()
                .fold(SharedChain::default(), |chain, pkg_id| {
                    chain.pushed(Arc::clone(self.tree.packages[pkg_id].name()))
                });
            let PeerDependencyIssues { missing, bad } = target_issues.below(&ancestors);
            for (peer_name, missing) in missing {
                self.output.issues.missing
                    .entry(peer_name)
                    .or_default()
                    .extend(missing);
            }
            for (peer_name, bad) in bad {
                self.output.issues.bad
                    .entry(peer_name)
                    .or_default()
                    .extend(bad);
            }
        }
    }

    /// Discovery's walk of the cut-only targets of `direct`, an importer's
    /// full direct set. Returns their missing-peer summaries.
    pub(in super::super) fn discover_cut_only_targets(
        &mut self,
        direct: &[DirectDep],
        root: &RootWalk,
    ) -> Vec<Arc<MissingSummary>> {
        let found = self.cut_only_targets(direct);
        if found.targets.is_empty() {
            return Vec::new();
        }
        let routes = found.routes();
        let mut route_walk = CutRouteWalk {
            routes: &routes,
            missing_by_scc: HashMap::default(),
            summaries: Vec::new(),
        };
        for (pkg_id, node_id) in &routes.starts {
            self.walk_cut_route(pkg_id, node_id, &root.context(), &mut route_walk);
        }
        self.summarize_cycle_members(&found, route_walk)
    }

    /// Resolve the targets at and below `node_id` in the parent context the
    /// walk builds along their routes, without walking other children.
    fn walk_cut_route(
        &mut self,
        pkg_id: &Arc<str>,
        node_id: &NodeId,
        walk: &NodeWalkContext<'_>,
        route_walk: &mut CutRouteWalk<'_>,
    ) {
        if self.traversal.snapshot_budget.poll_cancelled_amortized()
            || self.traversal.snapshot_budget.is_stopped()
        {
            return;
        }
        if route_walk.routes.targets.contains(pkg_id) {
            self.resolve_cut_target(pkg_id, node_id, walk, route_walk);
        }
        let Some(edges) = route_walk.routes.edges.get(pkg_id) else { return };
        let mut entry = self.enter_package(node_id);
        let refs = self.node_child_parent_refs(node_id, &entry, walk);
        let parent_dep_paths = self.record_child_parent_context(
            &refs.refs,
            &refs.own,
            refs.changed,
            walk.parent_dep_paths,
        );
        let chains = self.cut_route_chains(node_id, &entry, walk);
        let child_walk = chains.context(&refs.refs, &parent_dep_paths);
        let scc_ids = self.canonical_scc();
        let mut cut_position = None;
        for edge in edges {
            if Self::cuts_cycle_edge(&scc_ids, pkg_id, &edge.pkg_id) {
                let position = cut_position.get_or_insert_with(|| {
                    self.cut_position(node_id, &entry, &child_walk)
                });
                self.walk_cut_route_edge(edge, &entry, &position.context(), route_walk);
            } else {
                self.walk_cut_route_edge(edge, &entry, &child_walk, route_walk);
            }
        }
        self.undo_realize(node_id, entry.preview_undo.take());
    }

    fn walk_cut_route_edge(
        &mut self,
        edge: &ChildEdge,
        entry: &NodeEntry,
        child_walk: &NodeWalkContext<'_>,
        route_walk: &mut CutRouteWalk<'_>,
    ) {
        let child_node_id = self.child_node_id_for_edge(edge, Some(&entry.provider_children));
        let is_new = !self.tree.dependencies_tree.contains_key(&child_node_id);
        if is_new {
            self.tree.dependencies_tree.insert(
                child_node_id.clone(),
                DependenciesTreeNode::new(
                    Arc::clone(&edge.pkg_id),
                    TreeChildren::Lazy,
                    entry.depth + 1,
                ),
            );
        }
        self.walk_cut_route(&edge.pkg_id, &child_node_id, child_walk, route_walk);
        if is_new
            && !self.caches.parent_pkgs_of_node.contains_key(&child_node_id)
            && !self.caches.retained_peer_node_ids.contains(&child_node_id)
        {
            self.discard_unretained_node(&child_node_id);
        }
    }

    fn resolve_cut_target(
        &mut self,
        pkg_id: &Arc<str>,
        node_id: &NodeId,
        walk: &NodeWalkContext<'_>,
        route_walk: &mut CutRouteWalk<'_>,
    ) {
        let output = self.resolve_node(node_id, walk);
        if self.traversal.snapshot_budget.is_stopped() {
            self.traversal.snapshot_budget.clear_in_flight();
            return;
        }
        self.record_canonical_budget(&output);
        self.caches.retained_peer_node_ids.extend(
            output.external_resolved_peers
                .values()
                .chain(output.auto_install_resolved_peers.values())
                .cloned(),
        );
        route_walk.missing_by_scc
            .entry(self.canonical_scc()[pkg_id])
            .or_default()
            .extend(output.missing_peers.keys().cloned());
        route_walk.summaries.extend(output.subtree_missing_by_pkg);
    }

    /// The chains below a route node. The package-id chain starts over at
    /// every cycle the route enters, so a target sees only members of its own
    /// cycle: [`Self::summarize_cycle_members`] reports its misses under those
    /// packages, which another importer's walk may answer for.
    fn cut_route_chains(
        &self,
        node_id: &NodeId,
        entry: &NodeEntry,
        walk: &NodeWalkContext<'_>,
    ) -> ChildChains {
        let scc_ids = self.canonical_scc();
        let continues_cycle = walk.parent_pkg_ids
            .iter()
            .next()
            .is_some_and(|parent| scc_ids.get(parent) == scc_ids.get(&entry.pkg.id));
        let cycle_chain =
            if continues_cycle { walk.parent_pkg_ids.clone() } else { SharedChain::default() };
        ChildChains {
            names: walk.chain_names.pushed(Arc::clone(&entry.pkg_name)),
            node_ids: walk.parent_node_ids.pushed(node_id.clone()),
            pkg_ids: cycle_chain.pushed(Arc::clone(&entry.pkg.id)),
        }
    }

    /// The targets' misses, attributed to every member of their cycle the
    /// importer reaches: each of them has the targets in its subtree.
    fn summarize_cycle_members(
        &self,
        found: &CutOnlyTargets,
        route_walk: CutRouteWalk<'_>,
    ) -> Vec<Arc<MissingSummary>> {
        let CutRouteWalk { missing_by_scc, mut summaries, .. } = route_walk;
        let scc_ids = self.canonical_scc();
        summaries.extend(
            found
                .reached()
                .filter_map(|pkg_id| {
                    let missing = missing_by_scc
                        .get(scc_ids.get(pkg_id)?)
                        .filter(|missing| !missing.is_empty())?;
                    Some(Arc::new(MissingSummary {
                        own: Some((pkg_id.to_string(), missing.clone())),
                        children: Vec::new(),
                    }))
                }),
        );
        summaries
    }

    /// Whether this walk must not emit peer issues. A discovery drain walks
    /// its targets at importer context, where a miss would demand an
    /// auto-install their real positions do not need.
    pub(super) fn is_silent_drain(&self) -> bool {
        self.traversal.in_canonical_drain && self.traversal.mode == PeerWalkMode::Discovery
    }
}
