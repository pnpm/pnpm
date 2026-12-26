use super::{
    MissingPeerInfo,
    Walker,
    walk_context::{
        NodePeers,
        NodePeersContext,
    },
};
use crate::{
    node_id::NodeId,
    peer_provider::{
        LockedProvider,
        PeerScope,
        ProviderPick,
        provider_for,
    },
    resolve_peers::context::{
        CurrentProviderSource,
        ParentRef,
        ParentRefs,
        SharedChain,
    },
    resolved_tree::{
        ResolvedPackage,
        TreeChildren,
    },
};
use pnpm_deps_path::{
    DepPath,
    PeerId,
};
use rustc_hash::FxHashMap as HashMap;
use std::sync::Arc;

impl Walker<'_> {
    /// Resolve this node's own peer requirements against the augmented
    /// [`ParentRefs`] visible at it, fold the result with what its
    /// children reported, and render the depPath. Empty resolved-peers
    /// ⇒ pure node: depPath = `pkgIdWithPatchHash`.
    pub(super) fn resolve_node_peers(
        &mut self,
        node_id: &NodeId,
        context: NodePeersContext<'_>,
    ) -> NodePeers {
        let mut own_resolved: HashMap<String, NodeId> = HashMap::default();
        let mut own_missing: HashMap<String, MissingPeerInfo> = HashMap::default();
        for (peer_name, peer_dep) in context.pkg.peer_set.taken() {
            self.resolve_one_peer(
                peer_name,
                peer_dep,
                &context,
                &mut own_resolved,
                &mut own_missing,
            );
        }

        let mut all_resolved = context.external_from_children;
        for (peer_alias, peer_node_id) in &own_resolved {
            all_resolved.insert(peer_alias.clone(), peer_node_id.clone());
        }
        if all_resolved
            .get(context.pkg_name)
            .and_then(|id| self.tree.dependencies_tree.get(id))
            .is_some_and(|node| node.resolved_package_id == context.pkg.id)
        {
            all_resolved.remove(context.pkg_name);
        }

        let mut all_missing = context.missing_from_children.clone();
        for (peer_alias, info) in &own_missing {
            super::walk_context::merge_missing_peer_info(&mut all_missing, peer_alias, info);
        }

        let dep_path = self.peer_dep_path(node_id, &context.pkg.id, &all_resolved);
        NodePeers { own_resolved, all_resolved, all_missing, dep_path }
    }

    /// Empty resolved peers ⇒ pure node: depPath = `pkgIdWithPatchHash`.
    pub(super) fn peer_dep_path(
        &self,
        node_id: &NodeId,
        pkg_id: &Arc<str>,
        all_resolved: &HashMap<String, NodeId>,
    ) -> DepPath {
        if all_resolved.is_empty() {
            return DepPath::from(Arc::<str>::clone(pkg_id));
        }
        let peer_ids: Vec<PeerId> = all_resolved
            .iter()
            .map(|(peer_alias, peer_node_id)| self.build_peer_id(node_id, peer_alias, peer_node_id))
            .collect();
        let suffix =
            pnpm_lockfile::PeerBindings::suffix_of(&peer_ids, self.opts.peers_suffix_max_length);
        DepPath::from(format!("{pkg_id}{suffix}"))
    }

    /// The pins the wanted lockfile's peer context puts into `parent_refs`:
    /// for each peer the node declares, the recorded provider when
    /// [`provider_for`] picks it. The inherited binding already sits in `parent_refs`, so only the pins are
    /// returned. They are computed without mutating `parent_refs`, so the
    /// caller can keep sharing an unchanged map. Each pin reads only its own
    /// name's current binding, so collecting against the pre-pin map is
    /// equivalent to inserting while iterating.
    pub(super) fn locked_peer_context_pins(
        &self,
        node_id: &NodeId,
        pkg: &ResolvedPackage,
        parent_refs: &ParentRefs,
        parent_node_ids: &SharedChain<NodeId>,
    ) -> Vec<(String, ParentRef)> {
        let mut pins = Vec::new();
        let (Some(locked_peer_context), Some(provider_paths)) = (
            self.tree.dependencies_tree
                .get(node_id)
                .and_then(crate::resolved_tree::DependenciesTreeNode::locked_peer_context),
            self.opts.scope.resolved_peer_provider_paths.as_ref(),
        ) else {
            return pins;
        };
        if !self.needs_locked_peer_context(node_id)
            || self.ancestor_path_was_reresolved(node_id, parent_node_ids)
        {
            return pins;
        }
        let site = PinSite { pkg, provider_paths, parent_refs, parent_node_ids };
        pins.extend(
            locked_peer_context
                .iter()
                .filter_map(|(peer_name, previous_dep_path)| {
                    self.locked_peer_pin(peer_name, previous_dep_path, &site)
                }),
        );
        pins
    }

    pub(super) fn needs_locked_peer_context(&self, node_id: &NodeId) -> bool {
        let Some(paths) = &self.opts.scope.resolved_peer_provider_paths else { return false };
        let Some(node) = self.tree.dependencies_tree.get(node_id) else { return false };
        node.locked_peer_context().is_some() && node.previous_dep_path() != paths.get(node_id)
    }

    /// The pin one entry of the wanted lockfile's peer context puts into the
    /// scope, when [`provider_for`] picks the recorded provider. A recorded
    /// provider only stands in for one the scope already has: without one,
    /// it would come from another project's graph.
    fn locked_peer_pin(
        &self,
        peer_name: &str,
        previous_dep_path: &DepPath,
        site: &PinSite<'_>,
    ) -> Option<(String, ParentRef)> {
        site.parent_refs.get(peer_name)?;
        let peer_dep = site.pkg.peer_set.taken().get(peer_name)?;
        let locked = self.locked_provider(previous_dep_path, site.provider_paths)?;
        let scope = PeerScope {
            inherited: site.parent_refs.get(peer_name),
            inherited_must_win: || {
                self.has_current_peer_provider_that_must_win(
                    peer_name,
                    site.parent_refs,
                    site.parent_node_ids,
                )
            },
            locked: Some(locked),
        };
        let ProviderPick::Locked((peer_node_id, version)) = provider_for(peer_dep, scope) else {
            return None;
        };
        Some((
            peer_name.to_string(),
            ParentRef {
                version: Arc::clone(version),
                node_id: Some(peer_node_id.clone()),
                alias: Some(peer_name.to_string()),
                hoisted_provider: false,
            },
        ))
    }

    /// The provider the wanted lockfile recorded at `previous_dep_path`, as
    /// its node, depth, and version, or `None` when this pass resolved it elsewhere or
    /// to a path with peers of its own, which depends on the bindings this
    /// pass is still computing.
    pub(super) fn locked_provider(
        &self,
        previous_dep_path: &DepPath,
        provider_paths: &HashMap<NodeId, DepPath>,
    ) -> Option<LockedProvider<'_, (&NodeId, &Arc<str>)>> {
        let peer_node_id = self.providers.node_ids_by_previous_dep_path.get(previous_dep_path)?;
        let unchanged =
            super::super::locked::stable_provider_path(self.tree, peer_node_id, provider_paths)
                == Some(previous_dep_path)
                && self.caches.node_dep_paths
                    .get(peer_node_id)
                    .is_none_or(|current| current == previous_dep_path);
        if !unchanged {
            return None;
        }
        let peer_tree_node = self.tree.dependencies_tree.get(peer_node_id)?;
        let peer_pkg = self.tree.packages.get(&peer_tree_node.resolved_package_id)?;
        Some(LockedProvider {
            provider: (peer_node_id, peer_pkg.version()),
            version: peer_pkg.version(),
        })
    }

    /// The upstream `hasCurrentPeerProviderThatMustWin`: the current
    /// provider bound for `peer_name` wins over a locked one when it is
    /// an importer direct dep under a *different* alias, one the user
    /// explicitly requested, one the manifest declares with no
    /// wanted-lockfile resolution, or a child an ancestor re-resolved
    /// away from the lockfile.
    pub(super) fn has_current_peer_provider_that_must_win(
        &self,
        peer_name: &str,
        parent_refs: &ParentRefs,
        parent_node_ids: &SharedChain<NodeId>,
    ) -> bool {
        let Some(peer_node_id) =
            parent_refs.get(peer_name).and_then(|parent| parent.node_id.as_ref())
        else {
            return false;
        };
        self.direct_dep_provider_must_win(peer_name, peer_node_id)
            || self.ancestor_reresolved_provider(peer_node_id, parent_node_ids)
    }

    pub(super) fn direct_dep_provider_must_win(
        &self,
        peer_name: &str,
        peer_node_id: &NodeId,
    ) -> bool {
        self.providers.current_provider_sources
            .iter()
            .any(|source| {
                source.direct_node_ids_by_alias
                    .iter()
                    .any(|(alias, direct_node_id)| {
                        direct_node_id == peer_node_id
                            && self.direct_alias_must_win(source, alias, peer_name, peer_node_id)
                    })
            })
    }

    pub(super) fn direct_alias_must_win(
        &self,
        source: &CurrentProviderSource,
        alias: &str,
        peer_name: &str,
        peer_node_id: &NodeId,
    ) -> bool {
        alias != peer_name
            || source.explicitly_requested_direct_dependencies.contains(alias)
            || (source.declared_direct_dependencies.contains(alias)
                && self.tree.dependencies_tree
                    .get(peer_node_id)
                    .map(crate::DependenciesTreeNode::previous_dep_path)
                    .is_none_or(|previous_dep_path| previous_dep_path.is_none()))
    }

    fn ancestor_path_was_reresolved(
        &self,
        node_id: &NodeId,
        parent_node_ids: &SharedChain<NodeId>,
    ) -> bool {
        let mut child_id = node_id;
        for parent_id in parent_node_ids.iter() {
            let changed = self.tree.dependencies_tree
                .get(parent_id)
                .is_some_and(|parent| child_was_reresolved(parent, child_id));
            if changed {
                return true;
            }
            child_id = parent_id;
        }
        false
    }

    /// A new ancestor provider or an ancestor's re-resolved child keeps its current binding.
    pub(super) fn ancestor_reresolved_provider(
        &self,
        peer_node_id: &NodeId,
        parent_node_ids: &SharedChain<NodeId>,
    ) -> bool {
        for parent_node_id in parent_node_ids.iter() {
            let Some(parent_node) = self.tree.dependencies_tree.get(parent_node_id) else {
                continue;
            };
            if parent_node_id == peer_node_id && parent_node.previous_dep_path().is_none() {
                return true;
            }
            if child_was_reresolved(parent_node, peer_node_id) {
                return true;
            }
        }
        false
    }
}

fn child_was_reresolved(
    parent: &crate::resolved_tree::DependenciesTreeNode,
    child_id: &NodeId,
) -> bool {
    let Some(names) = parent.must_win_dependency_names() else { return false };
    let TreeChildren::Realized(children) = &parent.children else { return false };
    names
        .iter()
        .any(|name| children.get(name) == Some(child_id))
}

/// What one node's locked peer pins are checked against.
struct PinSite<'a> {
    pkg: &'a ResolvedPackage,
    provider_paths: &'a HashMap<NodeId, DepPath>,
    parent_refs: &'a ParentRefs,
    parent_node_ids: &'a SharedChain<NodeId>,
}
