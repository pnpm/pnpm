use super::{
    DepPathRecording,
    NodeOutput,
    NodeWalkContext,
    PeerWalkMode,
    SubtreePaths,
    Walker,
    walk_context::{
        ChildOutputs,
        ChildParentRefs,
        DeferredChildren,
        WalkResult,
    },
};
use crate::{
    node_id::NodeId,
    resolve_peers::{
        cache::{
            DeferredChildContext,
            PeersCacheItem,
        },
        context::{
            ParentRef,
            ParentRefs,
            SharedChain,
            insert_parent_ref,
        },
    },
    resolved_tree::{
        ChildEdge,
        ResolvedPackage,
        TreeChildren,
    },
};
use rustc_hash::FxHashMap as HashMap;
use std::{
    collections::BTreeMap,
    sync::Arc,
};

impl Walker<'_> {
    /// The still-lazy children a discovery walk descends into directly.
    /// `None` outside discovery, or once the node's children have been
    /// realized.
    pub(super) fn discovery_children(
        &self,
        node_id: &NodeId,
        pkg_id: &Arc<str>,
    ) -> Option<Arc<Vec<ChildEdge>>> {
        match self.traversal.mode {
            PeerWalkMode::Final => return None,
            PeerWalkMode::Discovery => {}
        }
        if !matches!(self.tree.dependencies_tree[node_id].children, TreeChildren::Lazy) {
            return None;
        }
        Some(
            self.tree.children_by_id
                .get(&**pkg_id)
                .cloned()
                .unwrap_or_default(),
        )
    }

    pub(super) fn resolve_deferred_children(
        &mut self,
        deferred: DeferredChildren<'_>,
        walk: &NodeWalkContext<'_>,
    ) -> ChildOutputs {
        let DeferredChildren {
            pkg_id,
            children,
            provider_children,
            depth,
        } = deferred;
        let canonical_scc = self.canonical_scc();
        let mut child_outputs = ChildOutputs::default();
        for repeated in [true, false] {
            for edge in children {
                if self.traversal.snapshot_budget.is_stopped() {
                    return child_outputs;
                }
                if walk.parent_refs.contains_key(&edge.alias) != repeated
                    || Self::cuts_cycle_edge(&canonical_scc, pkg_id, &edge.pkg_id)
                {
                    continue;
                }
                let child_node_id = self.child_node_id_for_edge(edge, Some(provider_children));
                let child_output = self.resolve_deferred_edge(edge, child_node_id, depth, walk);
                child_outputs.push(
                    &edge.alias,
                    child_output,
                    provider_children,
                    DepPathRecording::Skip,
                );
            }
        }
        child_outputs
    }

    pub(super) fn resolve_deferred_edge(
        &mut self,
        edge: &ChildEdge,
        child_node_id: NodeId,
        parent_depth: i32,
        walk: &NodeWalkContext<'_>,
    ) -> NodeOutput {
        if self.tree.dependencies_tree.contains_key(&child_node_id) {
            return self.resolve_node(&child_node_id, walk);
        }
        self.resolve_deferred_child(&DeferredChildContext {
            edge,
            node_id: child_node_id,
            walk,
            depth: parent_depth + 1,
        })
    }

    pub(super) fn resolve_realized_children(
        &mut self,
        pkg_id: &Arc<str>,
        children_map: &BTreeMap<String, NodeId>,
        provider_children: &BTreeMap<String, NodeId>,
        walk: &NodeWalkContext<'_>,
    ) -> ChildOutputs {
        let canonical_scc = self.canonical_scc();
        let mut child_outputs = ChildOutputs::default();
        let ordered = children_map
            .iter()
            .filter(|(alias, _)| walk.parent_refs.contains_key(*alias))
            .chain(
                children_map
                    .iter()
                    .filter(|(alias, _)| !walk.parent_refs.contains_key(*alias)),
            );
        for (alias, child_node_id) in ordered {
            if self.traversal.snapshot_budget.is_stopped() {
                break;
            }
            if self.is_realized_backedge(&canonical_scc, pkg_id, child_node_id) {
                continue;
            }
            let child_output = self.resolve_node(child_node_id, walk);
            child_outputs.push(
                alias,
                child_output,
                provider_children,
                self.traversal.mode.dep_path_recording(),
            );
        }
        child_outputs
    }

    /// A canonical back-edge child is record-only: it stays in the realized
    /// map for the snapshot edge, while the position walk skips it and the
    /// importer-context drain walks its target once.
    fn is_realized_backedge(
        &self,
        canonical_scc: &HashMap<Arc<str>, usize>,
        pkg_id: &Arc<str>,
        child_node_id: &NodeId,
    ) -> bool {
        self.tree.dependencies_tree
            .get(child_node_id)
            .is_some_and(|child| {
                Self::cuts_cycle_edge(canonical_scc, pkg_id, &child.resolved_package_id)
            })
    }

    /// Record this walk's outcome in the per-`pkgIdWithPatchHash` caches.
    /// Pure subtrees go in [`crate::resolve_peers::discovery::PeerDiscoveryCaches::pure_pkgs`] for the fast-path early
    /// return at the top of [`Walker::resolve_node`]; non-pure subtrees push
    /// a [`PeersCacheItem`] so a future visit with a compatible parent
    /// context can short-circuit via [`Walker::find_hit`]. The canonical
    /// cycle gate makes every occurrence of a package see the same subtree,
    /// so a verdict is a plain function of the parent context.
    pub(super) fn record_walk_result(
        &mut self,
        node_id: &NodeId,
        pkg_id: &Arc<str>,
        result: &WalkResult<'_>,
        dep_path_subtrees: &mut Vec<Arc<SubtreePaths>>,
    ) -> Option<Arc<SubtreePaths>> {
        self.remember_provider_bindings(node_id, result.all_resolved_peers);
        let subtree_dep_paths = self.record_mode_subtree(node_id, result, dep_path_subtrees);
        if self.traversal.snapshot_budget.is_stopped() {
            return None;
        }
        if result.is_pure {
            self.caches.pure_pkgs.insert(Arc::clone(pkg_id), result.dep_path.clone());
            return subtree_dep_paths;
        }
        self.caches.retained_peer_node_ids.extend(result.all_resolved_peers.values().cloned());
        self.caches.peers_cache.push(
            pkg_id,
            PeersCacheItem {
                owner_node_id: node_id.clone(),
                dep_path: result.dep_path.clone(),
                resolved_peers: Arc::clone(result.all_resolved_peers),
                restricted_providers: self.restricted_providers(
                    result.parent_refs,
                    result.all_resolved_peers.keys().chain(result.all_missing_peers.keys()),
                ),
                missing_peers: Arc::clone(result.all_missing_peers),
                missing_peers_of_children: Arc::clone(result.missing_peers_of_children),
                subtree_missing_by_pkg: result.subtree_missing_by_pkg.clone(),
            },
        );
        subtree_dep_paths
    }

    fn record_mode_subtree(
        &mut self,
        node_id: &NodeId,
        result: &WalkResult<'_>,
        dep_path_subtrees: &mut Vec<Arc<SubtreePaths>>,
    ) -> Option<Arc<SubtreePaths>> {
        match self.traversal.mode {
            PeerWalkMode::Final => {
                self.nodes.missing_peers.insert(
                    node_id.clone(),
                    Arc::clone(result.all_missing_peers),
                );
                self.nodes.children_missing_peers.insert(
                    node_id.clone(),
                    Arc::clone(result.missing_peers_of_children),
                );
                None
            }
            PeerWalkMode::Discovery => {
                let children = std::mem::take(dep_path_subtrees);
                self.traversal.snapshot_budget.settle_discovery_subtree(result.dep_path, children)
            }
        }
    }

    /// Build the [`ParentRefs`] map that descendants of this node see:
    /// the parent's view, plus the node's own peer-relevant children,
    /// plus the pins the wanted lockfile locked in. Kept behind `Arc`
    /// copy-on-write: most nodes contribute nothing, so they pass the
    /// parent's map down by refcount instead of cloning it, the
    /// per-node map clones dominated the walker's CPU time on
    /// peer-heavy workspaces.
    pub(super) fn build_child_parent_refs(
        &self,
        node_id: &NodeId,
        pkg: &ResolvedPackage,
        parent_parent_refs: &Arc<ParentRefs>,
        provider_children: &BTreeMap<String, NodeId>,
        parent_node_ids: &SharedChain<NodeId>,
    ) -> ChildParentRefs {
        let mut refs_changed = false;
        let mut child_parent_refs = Arc::clone(parent_parent_refs);

        let new_parent_refs = self.peer_provider_parent_refs(provider_children);
        if !new_parent_refs.is_empty() {
            refs_changed = true;
            let refs = Arc::make_mut(&mut child_parent_refs);
            self.apply_own_parent_refs(refs, &new_parent_refs, node_id);
        }

        let locked_pins =
            self.locked_peer_context_pins(node_id, pkg, &child_parent_refs, parent_node_ids);
        if !locked_pins.is_empty() {
            refs_changed = true;
            let refs = Arc::make_mut(&mut child_parent_refs);
            for (name, parent_ref) in locked_pins {
                refs.insert(name, parent_ref);
            }
        }

        ChildParentRefs { refs: child_parent_refs, own: new_parent_refs, changed: refs_changed }
    }

    /// What this node itself contributes to its descendants' parent context:
    /// its peer-relevant children.
    pub(super) fn peer_provider_parent_refs(
        &self,
        provider_children: &BTreeMap<String, NodeId>,
    ) -> ParentRefs {
        let mut new_parent_refs = ParentRefs::default();
        for (alias, child_node_id) in provider_children {
            let Some(child_tree) = self.tree.dependencies_tree.get(child_node_id) else { continue };
            let Some(child_pkg) = self.tree.packages.get(&child_tree.resolved_package_id) else {
                continue;
            };
            let hoisted_provider = false;
            insert_parent_ref(
                &mut new_parent_refs,
                alias,
                child_node_id.clone(),
                child_pkg,
                hoisted_provider,
            );
        }
        new_parent_refs
    }

    /// Overlay this node's own providers onto the inherited parent context.
    /// A name the inherited context already binds is only shadowed when the
    /// two providers disagree. When they agree, the inherited provider is
    /// kept, and it is no longer only a hoisted provider.
    pub(super) fn apply_own_parent_refs(
        &self,
        refs: &mut ParentRefs,
        new_parent_refs: &ParentRefs,
        node_id: &NodeId,
    ) {
        // Built only when a name collision actually consults it, the
        // common no-collision node never pays for the extra map clone.
        let mut refs_with_new: Option<ParentRefs> = None;
        for (name, new_parent_ref) in new_parent_refs.clone() {
            if let Some(existing) = refs.get(&name) {
                let with_new = refs_with_new.get_or_insert_with(|| {
                    let mut with_new = refs.clone();
                    with_new.extend(new_parent_refs.clone());
                    with_new
                });
                if !self.parent_refs_match(existing, &new_parent_ref)
                    || self.inherited_parent_pkg_breaks_peer_diamond(
                        with_new,
                        existing,
                        &new_parent_ref,
                        node_id,
                    )
                {
                    refs.insert(name, new_parent_ref);
                } else if existing.hoisted_provider {
                    let provider = ParentRef { hoisted_provider: false, ..existing.clone() };
                    refs.insert(name, provider);
                }
            } else {
                refs.insert(name, new_parent_ref);
            }
        }
    }
}
