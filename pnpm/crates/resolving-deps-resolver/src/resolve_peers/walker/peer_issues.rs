use super::{
    MissingPeerInfo,
    PeerWalkMode,
    Walker,
    walk_context::NodePeersContext,
};
use crate::{
    dependencies_graph::{
        MissingPeer,
        ParentChain,
        PeerDependencyIssue,
    },
    node_id::NodeId,
    peer_provider::{
        PeerScope,
        ProviderPick,
        provider_for,
    },
    resolve_peers::context::{
        ComparablePeerRange,
        ParentPkgInfo,
        SharedChain,
        link_node_id_as_dep_path,
        peer_id_pair,
    },
    resolved_tree::{
        PeerDep,
        ResolvedPackage,
    },
};
use pnpm_deps_path::{
    DepPath,
    PeerId,
    link_path_to_peer_version,
};
use rustc_hash::FxHashMap as HashMap;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct OwnPeers {
    pub(super) resolved: HashMap<String, NodeId>,
    pub(super) missing: HashMap<String, MissingPeerInfo>,
    pub(super) bad: Vec<(String, PeerDependencyIssue)>,
}

impl Walker<'_> {
    /// `true` when a missing-peer issue for `peer_name` under the
    /// given ancestor chain must not be emitted for the hoist input.
    /// See [`crate::PeerResolutionScope::hoist_missing_scope`](crate::PeerResolutionScope::hoist_missing_scope).
    pub(in super::super) fn missing_issue_suppressed(
        &self,
        ancestor_pkg_ids: &SharedChain<Arc<str>>,
        peer_name: &str,
    ) -> bool {
        let Some(scope) = self.opts.scope.hoist_missing_scope.as_ref() else { return false };
        scope.suppresses_iter(ancestor_pkg_ids.iter(), peer_name)
    }

    pub(in super::super) fn record_missing_issue(
        &mut self,
        peer_name: &str,
        issue: MissingPeer,
        ancestor_pkg_ids: &SharedChain<Arc<str>>,
    ) {
        if self.is_silent_drain() {
            return;
        }
        self.output.issues.missing
            .entry(peer_name.to_string())
            .or_default()
            .push(issue);
        match self.traversal.mode {
            PeerWalkMode::Discovery => {
                self.output.missing_ancestor_pkg_ids
                    .entry(peer_name.to_string())
                    .or_default()
                    .push(ancestor_pkg_ids.clone());
            }
            PeerWalkMode::Final => {}
        }
    }

    pub(in super::super) fn issue_parents(&self, chain: &SharedChain<Arc<str>>) -> ParentChain {
        match self.traversal.mode {
            PeerWalkMode::Discovery => ParentChain::default(),
            PeerWalkMode::Final => ParentChain(chain.clone()),
        }
    }

    pub(super) fn resolve_one_peer(
        &mut self,
        peer_name: &str,
        peer_dep: &PeerDep,
        context: &NodePeersContext<'_>,
        own: &mut OwnPeers,
    ) {
        let raw_range = peer_dep.version.as_str();
        // The satisfaction check needs a comparable semver range, so
        // named-registry/`npm:` bodies are extracted and opaque specs become `*`.
        let comparable_range = self.comparable_peer_range(raw_range);
        let optional = peer_dep.optional;

        let scope = PeerScope {
            inherited: Self::inherited_provider(
                context.parent_refs,
                peer_name,
                peer_dep,
                &comparable_range,
            ),
            inherited_must_win: || false,
            locked: None,
        };
        match provider_for(peer_dep, scope) {
            ProviderPick::Missing => {
                let info = MissingPeerInfo {
                    range: raw_range.to_string(),
                    declaring_pkg_id: Arc::clone(&context.pkg.id),
                    optional,
                    is_behind_cut_edge: false,
                };
                self.record_missing_peer_if_needed(peer_name, &info, context, &comparable_range);
                own.missing.insert(peer_name.to_string(), info);
            }
            ProviderPick::Inherited(parent) | ProviderPick::Locked(parent) => {
                if !comparable_range.satisfies(&parent.version) {
                    self.record_bad_peer(
                        peer_name,
                        &comparable_range,
                        parent,
                        optional,
                        &mut own.bad,
                    );
                }
                if let Some(parent_node_id) = parent.node_id.as_ref() {
                    own.resolved.insert(peer_name.to_string(), parent_node_id.clone());
                }
            }
        }
    }

    /// The provider `parent_refs` holds for `peer_name`. Like an optional
    /// peer hoist, a [`super::ParentRef::hoisted_provider`](crate::resolve_peers::context::ParentRef::hoisted_provider) binds an
    /// optional peer only inside the peer's range.
    pub(super) fn inherited_provider<'refs>(
        parent_refs: &'refs crate::resolve_peers::context::ParentRefs,
        peer_name: &str,
        peer_dep: &PeerDep,
        comparable_range: &ComparablePeerRange,
    ) -> Option<&'refs crate::resolve_peers::context::ParentRef> {
        let parent = parent_refs.get(peer_name)?;
        let is_hoisted_outside_optional_range = parent.hoisted_provider
            && peer_dep.optional
            && !comparable_range.satisfies(&parent.version);
        (!is_hoisted_outside_optional_range).then_some(parent)
    }

    /// Report that `parent` provides `peer_name` at a version outside
    /// `comparable_range`.
    #[cfg_attr(
        dylint_lib = "perfectionist",
        expect(
            perfectionist::needless_borrowed_parameters,
            reason = "`peer_name` is copied only after the canonical-drain early return, and the caller borrows it, so an owned parameter would allocate on every call."
        )
    )]
    fn record_bad_peer(
        &mut self,
        peer_name: &str,
        comparable_range: &ComparablePeerRange,
        parent: &crate::resolve_peers::context::ParentRef,
        optional: bool,
        bad: &mut Vec<(String, PeerDependencyIssue)>,
    ) {
        if self.is_silent_drain() {
            return;
        }
        let peer_name = peer_name.to_string();
        let issue = PeerDependencyIssue {
            wanted_range: comparable_range.text.clone(),
            found_version: parent.version.to_string(),
            optional,
            parents: ParentChain::default(),
            resolved_from: ParentChain::default(),
        };
        match self.traversal.mode {
            PeerWalkMode::Final => bad.push((peer_name, issue)),
            PeerWalkMode::Discovery => self.output.issues.bad
                .entry(peer_name)
                .or_default()
                .push(issue),
        }
    }

    pub(super) fn record_missing_peer_if_needed(
        &mut self,
        peer_name: &str,
        info: &MissingPeerInfo,
        context: &NodePeersContext<'_>,
        comparable_range: &ComparablePeerRange,
    ) {
        if !self.missing_issue_suppressed(context.ancestor_pkg_ids, peer_name) {
            self.record_missing_issue(
                peer_name,
                MissingPeer {
                    wanted_range: comparable_range.text.clone(),
                    raw_range: self.hoist_peer_specifier(info),
                    optional: info.optional,
                    parents: self.issue_parents(context.chain_names),
                },
                context.ancestor_pkg_ids,
            );
        }
    }

    pub(in super::super) fn hoist_peer_specifier(&self, info: &MissingPeerInfo) -> String {
        if !crate::resolve_dependency_tree::resolves_from_declaring_manifest(&info.range) {
            return info.range.clone();
        }
        let (Some(project_dir), Some(lockfile_dir)) =
            (self.opts.project_dir.as_deref(), self.opts.links.lockfile_dir.as_deref())
        else {
            return info.range.clone();
        };
        let result = self.tree.packages[&info.declaring_pkg_id].result();
        let Some(declaring_dir) =
            crate::resolve_dependency_tree::declaring_manifest_dir(lockfile_dir, result)
        else {
            return info.range.clone();
        };
        pnpm_local_spec::LocalSpec::parse(&info.range, &declaring_dir)
            .or_else(|| {
                pnpm_local_spec::LocalSpec::parse_workspace_path(&info.range, &declaring_dir)
            })
            .expect("file: or workspace: path checked above")
            .render(Some(project_dir))
    }

    /// Build the [`PeerId`] contribution for one resolved peer.
    ///
    /// Precedence:
    ///
    /// 1. **`link:<rel>` `NodeIds`**, emit
    ///    `PeerId::Pair { name: peer_alias, version: link_path_to_peer_version(rel) }`
    ///    so the peer-suffix segment reads as `name@encoded_path`
    ///    instead of carrying the raw link target. This branch fires
    ///    for both workspace-link parents and the
    ///    `excludeLinksFromLockfile` remap that points the parent at
    ///    `link:node_modules/<alias>`.
    /// 2. **`dedupe_peers` enabled**, emit `name@version` from the
    ///    resolved package so recursive peer suffixes collapse like
    ///    `(foo@1.0.0(bar@2.0.0))` → `(foo@1.0.0)`.
    /// 3. **The peer's `DepPath`** once it has been walked,
    ///    `node_dep_paths` lookup, emitted as [`PeerId::DepPath`].
    /// 4. **Cycle fallback**, `name@version` from the resolved package,
    ///    emitted as [`PeerId::Pair`].
    pub(super) fn build_peer_id(
        &self,
        node_id: &NodeId,
        peer_alias: &str,
        peer_node_id: &NodeId,
    ) -> PeerId {
        if let NodeId::Leaf(id) = peer_node_id
            && let Some(rel) = id.strip_prefix("link:")
        {
            return PeerId::Pair {
                name: peer_alias.to_string(),
                version: link_path_to_peer_version(rel),
            };
        }
        if self.collapses_peer_to_pair(node_id, peer_node_id)
            && let Some(tree_node) = self.tree.dependencies_tree.get(peer_node_id)
            && let Some(pkg) = self.tree.packages.get(&tree_node.resolved_package_id)
        {
            return peer_id_pair(pkg.result());
        }
        if let Some(dep_path) = self.caches.node_dep_paths.get(peer_node_id) {
            return PeerId::DepPath(dep_path.clone());
        }
        let tree_node = &self.tree.dependencies_tree[peer_node_id];
        let pkg = &self.tree.packages[&tree_node.resolved_package_id];
        peer_id_pair(pkg.result())
    }

    fn collapses_peer_to_pair(&self, node_id: &NodeId, peer_node_id: &NodeId) -> bool {
        self.opts.dedupe_peers
            || (matches!(self.traversal.mode, PeerWalkMode::Discovery)
                && self.traversal.snapshot_budget.is_cyclic_peer_pair(node_id, peer_node_id))
    }

    /// Resolve `node_id` to the depPath computed during the main walk.
    /// Peerless nodes are already final at this point; nodes with peers
    /// may still be missing a pending peer provider's own final suffix.
    pub(in super::super) fn provisional_dep_path_of(&self, node_id: &NodeId) -> DepPath {
        if let Some(dep_path) = self.caches.node_dep_paths.get(node_id) {
            return dep_path.clone();
        }
        if let Some(dep_path) = link_node_id_as_dep_path(node_id) {
            return dep_path;
        }
        let pkg_id = &self.tree.dependencies_tree[node_id].resolved_package_id;
        DepPath::from(std::sync::Arc::<str>::clone(&self.tree.packages[pkg_id].id))
    }

    pub(in super::super) fn remember_parent_context_if_peer_provider(
        &mut self,
        alias: &str,
        node_id: &NodeId,
        parent_context: &Arc<HashMap<String, ParentPkgInfo>>,
    ) {
        let Some(tree_node) = self.tree.dependencies_tree.get(node_id) else { return };
        let Some(pkg) = self.tree.packages.get(&tree_node.resolved_package_id) else { return };
        if self.is_peer_relevant(alias, pkg) {
            self.caches.parent_pkgs_of_node.insert(node_id.clone(), Arc::clone(parent_context));
        }
    }

    pub(in super::super) fn owned_package(&mut self, pkg_id: &Arc<str>) -> Arc<ResolvedPackage> {
        if let Some(pkg) = self.providers.packages_by_id.get(pkg_id) {
            return Arc::clone(pkg);
        }
        let pkg = Arc::new(self.tree.packages[pkg_id].clone());
        self.providers.packages_by_id.insert(Arc::clone(pkg_id), Arc::clone(&pkg));
        pkg
    }

    pub(in super::super) fn remember_provider_bindings(
        &mut self,
        node_id: &NodeId,
        peers: &Arc<HashMap<String, NodeId>>,
    ) {
        if !self.caches.node_dep_paths.contains_key(node_id) {
            return;
        }
        let changed = self.nodes.external_peers
            .insert(node_id.clone(), Arc::clone(peers))
            .is_none_or(|prev| prev.as_ref() != peers.as_ref());
        match self.traversal.mode {
            PeerWalkMode::Discovery if changed => {
                self.traversal.snapshot_budget.mark_dirty_provider(node_id);
            }
            PeerWalkMode::Discovery | PeerWalkMode::Final => {}
        }
    }

    pub(in super::super) fn remember_resolved_node(
        &mut self,
        node_id: &NodeId,
        dep_path: &DepPath,
    ) {
        let retain = match self.traversal.mode {
            PeerWalkMode::Final => true,
            PeerWalkMode::Discovery => {
                self.caches.parent_pkgs_of_node.contains_key(node_id)
                    || self.opts.scope.hoisted_peer_provider_node_ids.contains(node_id)
            }
        };
        if !retain {
            return;
        }
        let previous = self.caches.node_dep_paths.insert(node_id.clone(), dep_path.clone());
        match self.traversal.mode {
            PeerWalkMode::Discovery => {
                if previous.as_ref() != Some(dep_path) {
                    self.traversal.snapshot_budget.mark_dirty_provider(node_id);
                }
                if self.discovery_path_invalidates_cache(previous.as_ref(), dep_path) {
                    self.caches.peers_cache.evict_referencing(node_id);
                }
            }
            PeerWalkMode::Final => {}
        }
        self.traversal.visited_this_call.insert(node_id.clone());
        let has_ancestor = self.traversal.in_progress.len()
            > usize::from(self.traversal.in_progress.contains(node_id));
        if self.traversal.in_canonical_drain || has_ancestor {
            self.traversal.visited_in_tree.insert(node_id.clone());
        }
    }

    fn discovery_path_invalidates_cache(
        &self,
        previous: Option<&DepPath>,
        current: &DepPath,
    ) -> bool {
        match previous {
            Some(prev) => prev != current,
            None => !self.opts.dedupe_peers && has_non_bare_peer_id(current),
        }
    }
}

fn has_non_bare_peer_id(dep_path: &DepPath) -> bool {
    let suffix = pnpm_deps_path::index_of_dep_path_suffix(dep_path.as_str());
    suffix.peers_index.is_some() || suffix.patch_hash_index.is_some()
}
