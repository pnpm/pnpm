//! Giving the cut edges of a walked node the occurrences of their targets.

use super::{
    MissingPeerInfo,
    NodeWalkContext,
    PeerWalkMode,
    Walker,
    cut_target_walk::CutPosition,
    walk_context::{
        ChildOutputs,
        NodeEntry,
        merge_missing_peer_info,
    },
};
use crate::{
    node_id::NodeId,
    resolve_peers::context::ParentRefs,
    resolved_tree::{
        ChildEdge,
        PeerDep,
    },
};
use rustc_hash::FxHashMap as HashMap;
use std::{
    collections::BTreeMap,
    sync::Arc,
};

/// The targets of a node's cut edges, with the varying peers those edges take
/// from above the node. The node carries them in its own depPath and cached
/// verdict, so that it links the occurrence that sees the same providers.
#[derive(Default)]
pub(super) struct CutChildren {
    nodes: BTreeMap<String, NodeId>,
    resolved_peers: BTreeMap<String, NodeId>,
    missing_peers: BTreeMap<String, MissingPeerInfo>,
}

impl CutChildren {
    /// Add the peers to `outputs`, and return the targets.
    pub(super) fn add_peers_to(self, outputs: &mut ChildOutputs) -> BTreeMap<String, NodeId> {
        for (name, node_id) in self.resolved_peers {
            outputs.external_peers.entry(name).or_insert(node_id);
        }
        for (name, info) in self.missing_peers {
            merge_missing_peer_info(&mut outputs.missing_peers, &name, &info);
        }
        self.nodes
    }
}

impl Walker<'_> {
    pub(super) fn cut_edges(&self, pkg_id: &str) -> Vec<ChildEdge> {
        let Some(edges) = self.tree.children_by_id.get(pkg_id) else { return Vec::new() };
        let scc_ids = self.canonical_scc();
        edges
            .iter()
            .filter(|edge| {
                *edge.pkg_id != *pkg_id && Self::cuts_cycle_edge(&scc_ids, pkg_id, &edge.pkg_id)
            })
            .cloned()
            .collect()
    }

    /// Find or queue the occurrence every cut edge of `node_id` leads to in
    /// the context the node gives its children. Discovery has no use for the
    /// edges themselves, see [`Self::discover_cut_only_targets`].
    pub(super) fn place_cut_children(
        &mut self,
        node_id: &NodeId,
        entry: &NodeEntry,
        child_walk: &NodeWalkContext<'_>,
    ) -> CutChildren {
        let mut cut_children = CutChildren::default();
        match self.traversal.mode {
            PeerWalkMode::Discovery => return cut_children,
            PeerWalkMode::Final => {}
        }
        let edges = self.cut_edges(&entry.pkg.id);
        if !edges
            .iter()
            .any(|edge| self.needs_cut_position(&edge.pkg_id))
        {
            for edge in edges {
                let target = self.cut_target_node(&edge.pkg_id, entry, child_walk);
                cut_children.nodes.insert(edge.alias, target);
            }
            return cut_children;
        }
        let position = self.cut_position(node_id, entry, child_walk);
        let mut own_refs = self.peer_provider_parent_refs(&entry.provider_children);
        own_refs.extend(self.cut_provider_refs(entry, child_walk));
        for edge in edges {
            let target = self.cut_target_node(&edge.pkg_id, entry, child_walk);
            self.place_cut_target(&edge.pkg_id, &target, &position);
            self.add_peers_behind(&edge.pkg_id, entry, &own_refs, child_walk, &mut cut_children);
            cut_children.nodes.insert(edge.alias, target);
        }
        cut_children
    }

    /// Whether the context around a cut edge to `pkg_id` matters. The other
    /// targets are resolved at importer level and have no varying peers.
    fn needs_cut_position(&self, pkg_id: &Arc<str>) -> bool {
        let cut_targets = &self.traversal.cut_targets;
        cut_targets.unplaced.contains(pkg_id)
            || cut_targets.providers.varying.is_placed_at_edge(pkg_id)
    }

    /// The occurrence of `pkg_id` behind a cut edge of the package of `entry`.
    pub(super) fn cut_target_node(
        &mut self,
        pkg_id: &Arc<str>,
        entry: &NodeEntry,
        child_walk: &NodeWalkContext<'_>,
    ) -> NodeId {
        let providers = self.cut_providers(pkg_id, entry, child_walk);
        self.backedge_node(pkg_id, entry.depth + 1, providers)
    }

    /// Add the varying peers `target` takes from above the node of `entry`.
    fn add_peers_behind(
        &mut self,
        target: &str,
        entry: &NodeEntry,
        own_refs: &ParentRefs,
        child_walk: &NodeWalkContext<'_>,
        cut_children: &mut CutChildren,
    ) {
        let varying = &self.traversal.cut_targets.providers.varying;
        let peers: HashMap<String, MissingPeerInfo> = varying
            .peers_of_target(target)
            .into_iter()
            .flatten()
            .filter(|(name, _)| {
                !entry.pkg.peer_set.taken().contains_key(*name) && !own_refs.contains_key(*name)
            })
            .map(|(name, info)| (name.clone(), info.clone()))
            .collect();
        for (name, info) in peers {
            let peer_dep = PeerDep { version: info.range.clone(), optional: info.optional };
            let range = self.comparable_peer_range(&peer_dep.version);
            let provider =
                Self::inherited_provider(child_walk.parent_refs, &name, &peer_dep, &range);
            match provider {
                None => {
                    cut_children.missing_peers.insert(name, info);
                }
                Some(parent) => {
                    cut_children.resolved_peers.extend(
                        parent.node_id
                            .clone()
                            .map(|node_id| (name, node_id)),
                    );
                }
            }
        }
    }

    /// Remember where to resolve `target`, unless it has a place already. The
    /// first node to reach a cut-only target decides, and gives it the chain
    /// its issues are reported with.
    fn place_cut_target(&mut self, pkg_id: &Arc<str>, target: &NodeId, position: &CutPosition) {
        let is_cut_only = self.traversal.cut_targets.unplaced.remove(pkg_id);
        if is_cut_only {
            self.traversal.cut_targets.placed.insert(target.clone());
        }
        if self.traversal.visited_this_call.contains(target) {
            return;
        }
        if is_cut_only {
            self.traversal.cut_targets.positioned.push_back((target.clone(), position.clone()));
        } else if self.traversal.cut_targets.providers.varying.is_placed_at_edge(pkg_id) {
            self.traversal.cut_targets.positions
                .entry(target.clone())
                .or_insert_with(|| position.without_ancestors());
        }
    }
}
