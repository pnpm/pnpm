use super::{
    CycleTable,
    PeerWalkMode,
    Walker,
    cut_providers::CutProviders,
    cut_target_walk::CutPosition,
    walk_context::NodeOutput,
};
use crate::{
    node_id::NodeId,
    resolve_peers::context::{
        ParentPkgInfo,
        ParentRefs,
    },
    resolved_tree::{
        DependenciesTreeNode,
        TreeChildren,
    },
};
use rustc_hash::FxHashMap as HashMap;
use std::sync::Arc;

impl Walker<'_> {
    /// The cycle table of the walked children graph; see
    /// [`CanonicalCycleGate::cycle_table`](super::super::discovery::CanonicalCycleGate::cycle_table).
    pub(super) fn cycle_table(&self) -> Arc<CycleTable> {
        self.caches.canonical_cycles.cycle_table(self.tree, self.caches.view_generation())
    }

    /// The children-graph SCC table behind the canonical cycle gate; see
    /// [`CanonicalCycleGate::table`](super::super::discovery::CanonicalCycleGate::table).
    pub(in super::super) fn canonical_scc(&self) -> Arc<HashMap<Arc<str>, usize>> {
        self.caches.canonical_cycles.table(self.tree, self.caches.view_generation())
    }

    /// Whether the peer walk drops the `pkg_id → child_pkg_id` edge:
    /// a self-edge, or an intra-SCC edge whose target is not later in
    /// package-id order, the same answer at every occurrence.
    pub(in super::super) fn cuts_cycle_edge(
        scc_of: &HashMap<Arc<str>, usize>,
        pkg_id: &str,
        child_pkg_id: &str,
    ) -> bool {
        pkg_id == child_pkg_id
            || match (scc_of.get(pkg_id), scc_of.get(child_pkg_id)) {
                (Some(pkg_scc), Some(child_scc)) => pkg_scc == child_scc && child_pkg_id <= pkg_id,
                _ => false,
            }
    }

    /// The record-only node a canonical back-edge references in a walk with
    /// `providers`; created lazily and queued for the driver's walk. See
    /// [`CanonicalCycleGate::backedge_nodes`](super::super::discovery::CanonicalCycleGate::backedge_nodes).
    pub(in super::super) fn backedge_node(
        &mut self,
        pkg_id: &Arc<str>,
        depth: i32,
        providers: CutProviders,
    ) -> NodeId {
        if self.tree.packages.get(&**pkg_id).is_some_and(|pkg| pkg.is_leaf) {
            let node_id = NodeId::leaf(pkg_id);
            if !self.tree.dependencies_tree.contains_key(&node_id) {
                self.tree.dependencies_tree.insert(
                    node_id.clone(),
                    DependenciesTreeNode::new(Arc::clone(pkg_id), TreeChildren::Lazy, depth),
                );
            }
            return node_id;
        }
        let known = self
            .backedge_nodes_of(pkg_id)
            .iter()
            .position(|(known, _)| *known == providers);
        if let Some(position) = known {
            let node_id = &self.backedge_nodes_of(pkg_id)[position].1;
            if self.tree.dependencies_tree.contains_key(node_id) {
                return node_id.clone();
            }
        }
        let node_id = NodeId::next();
        self.tree.dependencies_tree.insert(
            node_id.clone(),
            DependenciesTreeNode::new(Arc::clone(pkg_id), TreeChildren::Lazy, depth),
        );
        let nodes = self.caches.canonical_cycles.backedge_nodes
            .entry(Arc::clone(pkg_id))
            .or_default();
        match known {
            Some(position) => nodes[position].1 = node_id.clone(),
            None => nodes.push((providers, node_id.clone())),
        }
        self.traversal.pending_canonical_nodes.push(node_id.clone());
        node_id
    }

    pub(super) fn backedge_nodes_of(&self, pkg_id: &Arc<str>) -> &[(CutProviders, NodeId)] {
        self.caches.canonical_cycles.backedge_nodes
            .get(pkg_id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// Walk every queued canonical back-edge target where the cut edge to it
    /// is, or at importer-root context when no walked node led to it. Targets
    /// realized during these walks queue more, so the drain loops until quiet.
    ///
    /// A cut-only target goes first. A walk that reuses a cached subtree
    /// does not report its mismatched peers again, so the walk whose issues
    /// count has to come before the others.
    pub(in super::super) fn drain_pending_canonical_nodes(
        &mut self,
        importer_parents: &Arc<ParentRefs>,
        importer_parent_dep_paths: &Arc<HashMap<String, ParentPkgInfo>>,
    ) {
        let importer_position = CutPosition::at_importer(
            Arc::clone(importer_parents),
            Arc::clone(importer_parent_dep_paths),
        );
        self.traversal.in_canonical_drain = true;
        while let Some((node_id, position)) = self.next_canonical_node() {
            if self.traversal.snapshot_budget.poll_cancelled()
                || self.traversal.snapshot_budget.is_stopped()
            {
                break;
            }
            if self.traversal.visited_this_call.contains(&node_id) {
                continue;
            }
            let position = position.as_ref().unwrap_or(&importer_position);
            let output = self.resolve_canonical_node(&node_id, &position.context());
            self.settle_canonical_budget(&output);
        }
        self.traversal.in_canonical_drain = false;
    }

    fn next_canonical_node(&mut self) -> Option<(NodeId, Option<CutPosition>)> {
        if let Some((node_id, position)) = self.traversal.cut_targets.positioned.pop_front() {
            return Some((node_id, Some(position)));
        }
        let node_id = self.traversal.pending_canonical_nodes.pop()?;
        let position = self.traversal.cut_targets.positions.remove(&node_id);
        Some((node_id, position))
    }

    fn settle_canonical_budget(&mut self, output: &NodeOutput) {
        match self.traversal.mode {
            PeerWalkMode::Discovery if !self.traversal.snapshot_budget.is_stopped() => {
                self.record_canonical_budget(output);
            }
            PeerWalkMode::Discovery => {
                self.traversal.snapshot_budget.clear_in_flight();
            }
            PeerWalkMode::Final => {}
        }
    }
}
