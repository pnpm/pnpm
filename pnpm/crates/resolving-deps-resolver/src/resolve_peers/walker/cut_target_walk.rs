//! Resolving the peers of [`Walker::cut_only_targets`] where the importer
//! reaches them.

use super::{
    MissingSummary,
    NodeWalkContext,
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
    collections::BTreeMap,
    sync::Arc,
};

/// A canonical back-edge target queued for
/// [`Walker::drain_pending_canonical_nodes`].
pub(in super::super) struct PendingCanonicalNode {
    pub(super) node_id: NodeId,
    /// Where the cut edge is, for a target the importer reaches no other way.
    /// `None` resolves the target at importer context.
    pub(super) position: Option<CutPosition>,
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

/// Whether, and how, the walk is inside
/// [`Walker::drain_pending_canonical_nodes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CanonicalDrain {
    Inactive,
    /// The target is walked at importer context and emits no peer issues: its
    /// real positions report their own state, and a miss at importer context
    /// would demand an auto-install they do not need.
    Silent,
    /// The target is walked at its only position, which reports its issues.
    Reporting,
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
        self.traversal.cut_only_targets = self
            .cut_only_targets(direct)
            .targets
            .into_iter()
            .collect();
    }

    /// Queue the cut-only targets among the `children` of a node at that
    /// node's child context. The first node to reach a target decides.
    pub(super) fn queue_cut_only_children(
        &mut self,
        entry: &NodeEntry,
        children: &BTreeMap<String, NodeId>,
        child_walk: &NodeWalkContext<'_>,
    ) {
        if self.traversal.cut_only_targets.is_empty() {
            return;
        }
        let scc_ids = self.canonical_scc();
        for child_node_id in children.values() {
            let Some(child) = self.tree.dependencies_tree.get(child_node_id) else { continue };
            let child_pkg_id = Arc::clone(&child.resolved_package_id);
            if !Self::cuts_cycle_edge(&scc_ids, &entry.pkg.id, &child_pkg_id)
                || !self.traversal.cut_only_targets.remove(&child_pkg_id)
            {
                continue;
            }
            let target = self.canonical_backedge_node(&child_pkg_id, entry.depth + 1);
            let queued = self.traversal.pending_canonical_nodes
                .iter_mut()
                .rev()
                .find(|pending| pending.node_id == target);
            if let Some(pending) = queued {
                pending.position = Some(CutPosition::of(child_walk));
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
        for edge in edges {
            self.walk_cut_route_edge(edge, &entry, &child_walk, route_walk);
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

    /// Whether this walk must not emit peer issues.
    pub(super) fn is_silent_drain(&self) -> bool {
        self.traversal.canonical_drain == CanonicalDrain::Silent
    }
}
