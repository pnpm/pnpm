//! The walk's short-circuits: the `purePkgs` fast path, `peersCache`
//! matching against the current parent context, deferred realization of
//! lazy children, and the retention decisions that keep a materialized
//! node alive after its subtree is reused.

mod realize_children;

mod fast_match;
mod provider_match;
mod restricted_providers;

use crate::{
    dependencies_graph::MissingPeer,
    node_id::NodeId,
    resolve_peers::{
        context::{
            ParentRef,
            ParentRefs,
            SharedChain,
        },
        walker::{
            BadPeerSummary,
            MissingPeerInfo,
            NodeOutput,
            NodeWalkContext,
            PeerWalkMode,
            SubtreeMissingByPkg,
            Walker,
        },
    },
    resolved_tree::ChildEdge,
};
use pnpm_deps_path::DepPath;
use pnpm_resolving_resolver_base::get_peer_version_range;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    collections::BTreeMap,
    sync::Arc,
};

#[derive(Debug, Clone)]
pub(super) struct CachedSubtree {
    pub(super) dep_path: DepPath,
    pub(super) bad_peers: Option<Arc<BadPeerSummary>>,
}

/// One cached resolution of a non-pure subtree: the part of a walk's
/// verdict that holds in any compatible parent context, so a revisit
/// (by the same walk or another importer's) can reuse it.
///
/// `dep_path` is the value [`Walker::resolve_node`] would otherwise
/// recompute. `resolved_peers` is the external peer set (excluding
/// peers satisfied by this node's own children). [`Walker::find_hit`]
/// uses it as the cache-match key against the current parent context.
/// `missing_peers` is the set of unmet peer requirements the original
/// walk surfaced, when a cache item carries a missing peer that the
/// current parent context *does* provide, the contexts are
/// incompatible and the item must be rejected. `missing_peers_of_children`
/// is the subset exposed as the package's children report.
///
/// The peer *providers* the walk resolved to are deliberately not part
/// of the verdict: they belong to the resolving walk's own context,
/// pnpm's resolver gives a not-new package `resolvedPeers: {}`
/// (`resolveDependencies.ts`), so only the walk that first resolved a
/// subtree promotes its providers to importer level.
#[derive(Debug)]
pub(super) struct PeersCacheItem {
    /// The fully walked occurrence that produced this verdict. Cache
    /// hits are semantically equivalent to this node and must reuse its
    /// final depPath instead of being finalized as independent nodes.
    pub(super) owner_node_id: NodeId,
    pub(super) subtree: CachedSubtree,
    pub(super) resolved_peers: Arc<HashMap<String, NodeId>>,
    /// The peers in `resolved_peers` and `missing_peers` this verdict saw
    /// through a restricted provider, with the provider's version. See
    /// [`Walker::restricted_version`].
    pub(super) restricted_providers: HashMap<String, Arc<str>>,
    pub(super) missing_peers: Arc<HashMap<String, MissingPeerInfo>>,
    pub(super) missing_peers_of_children: Arc<HashMap<String, MissingPeerInfo>>,
    /// See [`NodeOutput::subtree_missing_by_pkg`]. Replayed on a cache
    /// hit so a discovery pass that never descends into the cached
    /// subtree still reports the same per-package missing breakdown a
    /// full walk of it would.
    pub(super) subtree_missing_by_pkg: SubtreeMissingByPkg,
}

impl PeersCacheItem {
    /// The [`NodeOutput`] a cache hit hands the reusing walk; output
    /// fields the verdict doesn't carry come back empty.
    fn to_node_output(&self) -> NodeOutput {
        NodeOutput {
            dep_path: self.subtree.dep_path.clone(),
            bad_peers: self.subtree.bad_peers.clone(),
            external_resolved_peers: Arc::clone(&self.resolved_peers),
            auto_install_resolved_peers: HashMap::default(),
            missing_peers: Arc::clone(&self.missing_peers),
            subtree_missing_by_pkg: self.subtree_missing_by_pkg.clone(),
            subtree_dep_paths: None,
        }
    }

    pub(super) fn to_cached_node_output(&self) -> CachedNodeOutput {
        CachedNodeOutput {
            owner_node_id: self.owner_node_id.clone(),
            output: self.to_node_output(),
            missing_peers_of_children: Arc::clone(&self.missing_peers_of_children),
        }
    }
}

pub(super) struct CachedNodeOutput {
    owner_node_id: NodeId,
    output: NodeOutput,
    missing_peers_of_children: Arc<HashMap<String, MissingPeerInfo>>,
}

enum DeferredChildResolution {
    Pure(DepPath),
    Cached(CachedNodeOutput),
    Materialize(Arc<str>),
}

/// The per-node context every child edge of one `realize_children_with` call
/// is realized against.
struct EdgeRealization<'a> {
    canonical_scc: &'a HashMap<Arc<str>, usize>,
    pkg_id: &'a Arc<str>,
    child_depth: i32,
    previewed: Option<&'a BTreeMap<String, NodeId>>,
}

pub(super) struct CacheHitContext<'a> {
    pub(super) node_id: &'a NodeId,
    pub(super) tree_node_depth: i32,
    pub(super) parent_refs: &'a ParentRefs,
    pub(super) parent_chain_names: &'a SharedChain<Arc<str>>,
    pub(super) parent_pkg_ids_chain: &'a SharedChain<Arc<str>>,
    pub(super) preview_undo: Option<UndoRealize>,
}

pub(super) struct DeferredChildContext<'a> {
    pub(super) edge: &'a ChildEdge,
    pub(super) node_id: NodeId,
    pub(super) walk: &'a NodeWalkContext<'a>,
    pub(super) depth: i32,
}

/// The context a peer-provider lookup resolves against: everything except the
/// peer name being looked up.
#[derive(Clone, Copy)]
struct FastProviderQuery<'a> {
    canonical_scc: &'a HashMap<Arc<str>, usize>,
    parent_refs: &'a ParentRefs,
    pkg_id: &'a str,
}

enum FastProvider<'a> {
    Missing,
    Inherited(&'a ParentRef),
    Child(&'a str),
    Ambiguous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CacheMatch {
    Match,
    NoMatch,
    Ambiguous,
}

#[derive(Debug, Default)]
pub(super) struct PeerProviderChildren {
    pub(super) relevant_edge_indices: Vec<usize>,
    pub(super) edge_indices_by_name: HashMap<String, Vec<usize>>,
}

/// A lazy node whose provider children are previewed.
struct LazyProviders {
    pkg_id: std::sync::Arc<str>,
    depth: i32,
}

pub(super) struct UndoRealize {
    newly_inserted: Vec<NodeId>,
}

pub(super) fn reuse_peer_subtrees(opts: &super::ResolvePeersOptions) -> bool {
    #[cfg(test)]
    {
        matches!(opts.cache_mode, super::test_support::PeerCacheMode::Enabled)
    }
    #[cfg(not(test))]
    {
        let _ = opts;
        true
    }
}

impl Walker<'_> {
    /// Reuse a cached subtree only when provider identities match and every
    /// missing peer remains missing.
    pub(super) fn find_hit(
        &self,
        parent_refs: &ParentRefs,
        pkg_id: &str,
    ) -> Option<&PeersCacheItem> {
        if !reuse_peer_subtrees(&self.opts) {
            return None;
        }
        let mut cache_items = self.caches.peers_cache.get(pkg_id)?;
        cache_items.find(|item| self.item_matches(item, parent_refs))
    }

    fn item_matches(&self, item: &PeersCacheItem, parent_refs: &ParentRefs) -> bool {
        let resolved_still_match = item.resolved_peers
            .iter()
            .all(|(name, cached_node_id)| {
                parent_refs
                    .get(name)
                    .is_some_and(|current_ref| {
                        self.has_restriction_of(item, name, current_ref)
                            && self.parent_ref_matches_cached(current_ref, cached_node_id)
                    })
            });
        resolved_still_match
            && item.missing_peers
                .keys()
                .all(|missing| self.missing_peer_still_missing(item, missing, parent_refs))
    }

    pub(super) fn finish_cache_hit(
        &mut self,
        cached: CachedNodeOutput,
        context: CacheHitContext<'_>,
    ) -> NodeOutput {
        let CacheHitContext {
            node_id,
            tree_node_depth,
            parent_refs,
            parent_chain_names,
            parent_pkg_ids_chain,
            preview_undo,
        } = context;
        let CachedNodeOutput {
            owner_node_id,
            mut output,
            missing_peers_of_children,
        } = cached;
        self.undo_realize(node_id, preview_undo);
        self.remap_discovery_cached_peers(&mut output.external_resolved_peers, parent_refs);

        self.record_cache_hit_missing_issues(
            node_id,
            &output,
            &missing_peers_of_children,
            parent_chain_names,
            parent_pkg_ids_chain,
        );
        self.remember_resolved_node(node_id, &output.dep_path);
        self.remember_cache_hit_node(node_id, owner_node_id, &output, missing_peers_of_children);
        output.subtree_dep_paths = self.traversal.snapshot_budget.replay_cached_subtree_for_mode(
            self.traversal.mode,
            &output.dep_path,
        );
        if let Some(node) = self.output.graph.get_mut(&output.dep_path)
            && node.depth > tree_node_depth
        {
            node.depth = tree_node_depth;
        }
        self.traversal.in_progress.remove(node_id);
        output
    }

    fn record_cache_hit_missing_issues(
        &mut self,
        node_id: &NodeId,
        output: &NodeOutput,
        missing_peers_of_children: &HashMap<String, MissingPeerInfo>,
        parent_chain_names: &SharedChain<Arc<str>>,
        parent_pkg_ids_chain: &SharedChain<Arc<str>>,
    ) {
        if output.missing_peers.is_empty() {
            return;
        }
        let pkg_id = Arc::<str>::clone(&self.tree.dependencies_tree[node_id].resolved_package_id);
        let pkg = self.owned_package(&pkg_id);
        let own_peers = pkg.peer_set.taken();
        let chain_with_self = parent_pkg_ids_chain.pushed(Arc::clone(&pkg_id));
        match self.traversal.mode {
            PeerWalkMode::Discovery => {
                self.record_discovery_cache_hit_issues(
                    &pkg,
                    output,
                    missing_peers_of_children,
                    parent_chain_names,
                    parent_pkg_ids_chain,
                    &chain_with_self,
                );
                return;
            }
            PeerWalkMode::Final => {}
        }
        for (peer_name, info) in
            output.missing_peers.iter().filter(|(_, info)| !info.is_behind_cut_edge)
        {
            let declaring_chain = if own_peers.contains_key(peer_name) {
                parent_pkg_ids_chain
            } else {
                &chain_with_self
            };
            self.record_cache_hit_issue_if_needed(
                peer_name,
                info,
                parent_chain_names,
                declaring_chain,
            );
        }
    }

    fn record_discovery_cache_hit_issues(
        &mut self,
        pkg: &crate::ResolvedPackage,
        output: &NodeOutput,
        missing_peers_of_children: &HashMap<String, MissingPeerInfo>,
        parent_chain_names: &SharedChain<Arc<str>>,
        parent_pkg_ids_chain: &SharedChain<Arc<str>>,
        chain_with_self: &SharedChain<Arc<str>>,
    ) {
        for (peer_name, peer_dep) in pkg.peer_set.taken() {
            if output.missing_peers.contains_key(peer_name) {
                self.record_cache_hit_issue_if_needed(
                    peer_name,
                    &MissingPeerInfo {
                        range: peer_dep.version.clone(),
                        declaring_pkg_id: Arc::clone(&pkg.id),
                        optional: peer_dep.optional,
                        is_behind_cut_edge: false,
                    },
                    parent_chain_names,
                    parent_pkg_ids_chain,
                );
            }
        }
        for (peer_name, info) in missing_peers_of_children {
            self.record_cache_hit_issue_if_needed(
                peer_name,
                info,
                parent_chain_names,
                chain_with_self,
            );
        }
    }

    fn record_cache_hit_issue_if_needed(
        &mut self,
        peer_name: &str,
        info: &MissingPeerInfo,
        parent_chain_names: &SharedChain<Arc<str>>,
        declaring_chain: &SharedChain<Arc<str>>,
    ) {
        if self.missing_issue_suppressed(declaring_chain, peer_name) {
            return;
        }
        self.record_missing_issue(
            peer_name,
            MissingPeer {
                wanted_range: get_peer_version_range(&info.range),
                raw_range: self.hoist_peer_specifier(info),
                optional: info.optional,
                parents: self.issue_parents(parent_chain_names),
            },
            declaring_chain,
        );
    }

    /// Discovery keeps provider bindings for retained paths. Final walks also
    /// record cache ownership and missing-peer bookkeeping.
    fn remember_cache_hit_node(
        &mut self,
        node_id: &NodeId,
        owner_node_id: NodeId,
        output: &NodeOutput,
        missing_peers_of_children: Arc<HashMap<String, MissingPeerInfo>>,
    ) {
        self.remember_provider_bindings(node_id, &output.external_resolved_peers);
        match self.traversal.mode {
            PeerWalkMode::Discovery => return,
            PeerWalkMode::Final => {}
        }
        if &owner_node_id != node_id {
            let owner_is_fully_walked = !self.nodes.cache_owners.contains_key(&owner_node_id);
            debug_assert!(
                owner_is_fully_walked,
                "cache owner {owner_node_id:?} of {node_id:?} is itself a cache hit",
            );
            self.nodes.cache_owners.insert(node_id.clone(), owner_node_id);
        }
        self.nodes.missing_peers.insert(node_id.clone(), Arc::clone(&output.missing_peers));
        self.nodes.children_missing_peers.insert(node_id.clone(), missing_peers_of_children);
    }

    pub(super) fn remap_discovery_cached_peers(
        &self,
        peers: &mut Arc<HashMap<String, NodeId>>,
        parent_refs: &ParentRefs,
    ) {
        match self.traversal.mode {
            PeerWalkMode::Discovery => {}
            PeerWalkMode::Final => return,
        }
        let needs_remap = peers
            .iter()
            .any(|(name, cached_id)| {
                self.scoped_peer_remap_target(parent_refs, name)
                    .is_some_and(|scoped_id| scoped_id != cached_id)
            });
        if !needs_remap {
            return;
        }
        let remapped = peers
            .iter()
            .map(|(name, cached_id)| {
                let scoped_id =
                    self.scoped_peer_remap_target(parent_refs, name).unwrap_or(cached_id);
                (name.clone(), scoped_id.clone())
            })
            .collect();
        *peers = Arc::new(remapped);
    }

    fn scoped_peer_remap_target<'a>(
        &self,
        parent_refs: &'a ParentRefs,
        name: &str,
    ) -> Option<&'a NodeId> {
        let scoped_id = parent_refs.get(name)?.node_id.as_ref()?;
        let is_live = match scoped_id {
            NodeId::Leaf(_) => true,
            NodeId::Counter(_) => self.tree.dependencies_tree.contains_key(scoped_id),
        };
        is_live.then_some(scoped_id)
    }
}

/// Combines preview and final-materialization undo logs for the same node.
pub(super) fn merge_realize_undo(
    first: Option<UndoRealize>,
    second: Option<UndoRealize>,
) -> Option<UndoRealize> {
    match (first, second) {
        (None, undo) | (undo, None) => undo,
        (Some(mut first), Some(second)) => {
            first.newly_inserted.extend(second.newly_inserted);
            Some(first)
        }
    }
}

fn should_retain_materialized_node(
    retained_peer_node_ids: &HashSet<NodeId>,
    output: &NodeOutput,
    node_id: &NodeId,
) -> bool {
    retained_peer_node_ids.contains(node_id)
        || output.external_resolved_peers
            .values()
            .any(|resolved_id| resolved_id == node_id)
        || output.auto_install_resolved_peers
            .values()
            .any(|resolved_id| resolved_id == node_id)
}

#[cfg(test)]
mod tests;
