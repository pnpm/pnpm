//! Peer-resolution context helpers: the propagating parent-reference
//! map, the shared ancestor chains threaded down the walk, `link:`
//! node-id remapping, peer-suffix parsing, and range matching.

pub(crate) use peer_specifier::{
    ComparablePeerRange,
    satisfies_with_prereleases,
};
pub(super) use peer_specifier::{
    importer_relative_link_dep_path,
    link_node_id_as_dep_path,
    peer_id_pair,
    peer_segment_names,
    remap_link_node_id,
    version_gte,
};
pub(crate) use pnpm_lockfile::split_peer_suffix_segments;

mod peer_specifier;

use crate::{
    node_id::NodeId,
    resolve_peers::walker::Walker,
    resolved_tree::ResolvedPackage,
};
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::sync::Arc;

/// Per-name entry in the propagating [`ParentRefs`] map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ParentRef {
    pub(super) version: Arc<str>,
    /// `None` for top-level deps that were already installed. Pacquet
    /// doesn't surface those yet. `None` only appears on the
    /// importer-level cycle-break fallback, where the `name@version`
    /// form of the peer-id is the only useful representation.
    pub(super) node_id: Option<NodeId>,
    /// Local install name in `node_modules`. May differ from the
    /// package's real name for npm-alias entries.
    pub(super) alias: Option<String>,
    /// Set when the importer has this provider only because it was hoisted
    /// for another subtree's peer. See
    /// [`crate::ImporterPeerInput::hoisted_peer_provider_node_ids`].
    pub(super) hoisted_provider: bool,
}

/// `name → ParentRef` map propagated down the walk. Entries are indexed
/// by both the package's real name and its alias when the two differ,
/// `react-dom@npm:next` resolves a `peerDependencies.react-dom`
/// requirement against the alias and `peerDependencies.next` against
/// the real name.
pub(super) type ParentRefs = HashMap<String, ParentRef>;

/// Per-peer-name snapshot stored on [`crate::resolve_peers::discovery::PeerDiscoveryCaches::parent_pkgs_of_node`].
///
/// `pkg_id` is `None` for parents that came in without a real
/// `NodeId` (the importer-level `topParents` path); those
/// fall back to a pure `version` comparison.
#[derive(Debug, Clone)]
pub(super) struct ParentPkgInfo {
    pub(super) pkg_id: Option<Arc<str>>,
    pub(super) version: Option<Arc<str>>,
    pub(super) node_id: Option<NodeId>,
}

#[derive(Debug, Clone)]
pub(crate) struct SharedChain<Element>(Option<Arc<SharedChainLink<Element>>>);

#[derive(Debug)]
struct SharedChainLink<Element> {
    value: Element,
    parent: Option<Arc<SharedChainLink<Element>>>,
}

impl<Element> Default for SharedChain<Element> {
    fn default() -> Self {
        SharedChain(None)
    }
}

impl<Element> SharedChain<Element> {
    pub(crate) fn pushed(&self, value: Element) -> Self {
        SharedChain(Some(Arc::new(SharedChainLink { value, parent: self.0.clone() })))
    }

    pub(crate) fn iter(&self) -> SharedChainIter<'_, Element> {
        SharedChainIter { next: self.0.as_deref() }
    }
}

impl<Element: PartialEq> SharedChain<Element> {
    /// Takes `&str` rather than `&Element` so a caller holding a
    /// shared package id can test membership without allocating a
    /// `String` to compare against.
    pub(super) fn contains_str(&self, value: &str) -> bool
    where
        Element: AsRef<str>,
    {
        self.iter()
            .any(|item| item.as_ref() == value)
    }
}

/// Memo for [`SharedChain::any_memoized`], keyed by link address: the
/// answer for a link covers that link and everything above it, so it
/// holds for every chain that shares the suffix. One memo is valid for
/// one predicate.
///
/// Each entry keeps the link it is keyed on alive. Addresses are only
/// unique among live allocations, so a dropped link could otherwise
/// hand its address (and its answer) to whatever was allocated there
/// next.
pub(super) struct ChainSuffixMemo<Element> {
    answers: HashMap<usize, (Arc<SharedChainLink<Element>>, bool)>,
}

impl<Element> Default for ChainSuffixMemo<Element> {
    fn default() -> Self {
        ChainSuffixMemo { answers: HashMap::default() }
    }
}

impl<Element> SharedChain<Element> {
    /// Whether any element from here to the root satisfies `predicate`,
    /// answering from `memo` for suffixes already evaluated. Chains built
    /// by pushing onto a common ancestor share those suffixes, so a
    /// repeated query over a family of chains costs each link once
    /// instead of once per chain.
    ///
    /// `predicate` must be pure: it is called on the links this call is
    /// first to reach, in root-to-tip order, and skipped entirely for
    /// suffixes the memo already answers.
    pub(super) fn any_memoized(
        &self,
        memo: &mut ChainSuffixMemo<Element>,
        mut predicate: impl FnMut(&Element) -> bool,
    ) -> bool {
        let mut unmemoized = Vec::new();
        let mut cursor = self.0.as_ref();
        let mut satisfied = false;
        while let Some(link) = cursor {
            if let Some(&(_, answer)) = memo.answers.get(&link_key(link)) {
                satisfied = answer;
                break;
            }
            unmemoized.push(link);
            cursor = link.parent.as_ref();
        }
        for link in unmemoized.into_iter().rev() {
            satisfied = satisfied || predicate(&link.value);
            memo.answers.insert(link_key(link), (Arc::clone(link), satisfied));
        }
        satisfied
    }
}

fn link_key<Element>(link: &Arc<SharedChainLink<Element>>) -> usize {
    Arc::as_ptr(link) as usize
}

impl<Element: Clone> SharedChain<Element> {
    pub(crate) fn to_root_vec(&self) -> Vec<Element> {
        let mut values: Vec<Element> = self.iter().cloned().collect();
        values.reverse();
        values
    }
}

pub(crate) struct SharedChainIter<'a, Element> {
    next: Option<&'a SharedChainLink<Element>>,
}

impl<'a, Element> Iterator for SharedChainIter<'a, Element> {
    type Item = &'a Element;

    fn next(&mut self) -> Option<Self::Item> {
        let link = self.next?;
        self.next = link.parent.as_deref();
        Some(&link.value)
    }
}

/// One importer whose direct dependencies count as "current" peer
/// providers for the must-win guard of locked-peer-provider reuse.
pub(super) struct CurrentProviderSource {
    pub(super) direct_node_ids_by_alias: HashMap<String, NodeId>,
    pub(super) declared_direct_dependencies: HashSet<String>,
    pub(super) explicitly_requested_direct_dependencies: HashSet<String>,
}

impl Walker<'_> {
    /// Build the `(peer_name → ParentPkgInfo)` snapshot that gets
    /// stored on [`crate::resolve_peers::discovery::PeerDiscoveryCaches::parent_pkgs_of_node`] for each child the
    /// caller is about to descend into.
    ///
    /// `link:` parents don't have a real tree entry; pacquet's
    /// [`ParentRef`] keeps the `NodeId` but the tree-lookup falls back
    /// to a pure `version` comparison.
    pub(super) fn parent_dep_paths_from_refs(
        &self,
        parent_refs: &ParentRefs,
    ) -> Arc<HashMap<String, ParentPkgInfo>> {
        let mut out = HashMap::default();
        for (name, parent_ref) in parent_refs {
            if !self.tree.all_peer_dep_names.contains(name) {
                continue;
            }
            let pkg_id = parent_ref.node_id
                .as_ref()
                .and_then(|nid| self.tree.dependencies_tree.get(nid))
                .map(|tn| std::sync::Arc::<str>::clone(&tn.resolved_package_id));
            let version = pkg_id.is_none().then(|| Arc::clone(&parent_ref.version));
            out.insert(
                name.clone(),
                ParentPkgInfo { pkg_id, version, node_id: parent_ref.node_id.clone() },
            );
        }
        // Shared, not cloned: the same snapshot is recorded for every
        // child of a node, and these maps dominated the walker's
        // allocation churn when cloned per child.
        Arc::new(out)
    }
}

/// Record a parent ref under both keys: each parent is recorded by its
/// install alias *and* its real name when the two differ.
///
/// `parent_node_id` is the [`NodeId`] the parent should appear under
/// in the [`ParentRefs`] map. For most parents this is just
/// `direct.node_id`, but `link:` parents may carry the remapped
/// node id produced by [`remap_link_node_id`] when
/// `excludeLinksFromLockfile` is on.
pub(super) fn insert_parent_ref(
    refs: &mut ParentRefs,
    direct_alias: &str,
    parent_node_id: NodeId,
    pkg: &ResolvedPackage,
    hoisted_provider: bool,
) {
    let real_name: &str = pkg.name();
    let parent_ref = ParentRef {
        version: Arc::clone(pkg.version()),
        node_id: Some(parent_node_id),
        alias: (direct_alias != real_name).then(|| direct_alias.to_string()),
        hoisted_provider,
    };
    update_parent_refs(refs, direct_alias, &parent_ref);
    if direct_alias != real_name {
        update_parent_refs(refs, real_name, &parent_ref);
    }
}

fn update_parent_refs(refs: &mut ParentRefs, new_alias: &str, parent_ref: &ParentRef) {
    if let Some(existing) = refs.get(new_alias) {
        let existing_has_alias = existing.alias
            .as_deref()
            .is_some_and(|alias| alias != new_alias);
        if !existing_has_alias {
            return;
        }
        let new_has_alias = parent_ref.alias
            .as_deref()
            .is_some_and(|alias| alias != new_alias);
        if new_has_alias && version_gte(&existing.version, &parent_ref.version) {
            return;
        }
    }
    refs.insert(new_alias.to_string(), parent_ref.clone());
}

#[cfg(test)]
mod tests;
