use super::{
    super::{
        UpdateReuseScope,
        lock_recoverable,
    },
    TreeCtx,
};
use crate::{
    node_id::NodeId,
    parent_pkg_aliases::ParentPkgAliases,
    resolved_tree::{
        AncestorPkgIds,
        DependenciesTreeNode,
        PeerDep,
        TreeChildren,
    },
};
use pnpm_lockfile::PkgNameVerPeer;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    collections::BTreeMap,
    sync::Arc,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) struct ChildrenOwner {
    pub(super) update_active: bool,
    pub(super) depth: i32,
    pub(in super::super) importer_order: usize,
    pub(super) parent_path: AncestorPkgIds,
    pub(in super::super) importer_id: String,
}

impl ChildrenOwner {
    pub(super) fn wins_over(&self, other: &Self) -> bool {
        if self.update_active != other.update_active {
            return self.update_active;
        }
        (&self.depth, &self.importer_order, &self.parent_path)
            < (&other.depth, &other.importer_order, &other.parent_path)
    }
}

/// What the current children owner of a `pkgIdWithPatchHash` decided
/// for it. Both halves are per-occurrence inputs the walk has to settle
/// on one answer for, so they are claimed together, under one lock.
#[derive(Debug, Clone)]
pub(super) struct ChildrenOwnerEntry {
    pub(in super::super) owner: ChildrenOwner,
    /// The owner occurrence's peer-shadowed `dependencies` (see
    /// [`peer_shadowed_dependencies`]). Which names are shadowed
    /// depends on the parent scope, which differs per occurrence;
    /// pnpm lets the first occurrence to resolve decide, which is
    /// arrival-ordered. The deterministic children owner decides here
    /// instead, so the same graph always yields the same lockfile.
    ///
    /// [`peer_shadowed_dependencies`]: crate::peer_provider::peer_shadowed_dependencies
    pub(in super::super) peer_shadowed: Arc<HashSet<String>>,
}

/// A package's recorded children together with what they were resolved
/// under. The two travel in one entry so a reader that accepts the
/// context cannot then expand edges another walk recorded.
#[derive(Debug, Clone)]
pub(in super::super) struct RecordedChildren {
    pub(in super::super) edges: Arc<Vec<crate::resolved_tree::ChildEdge>>,
    pub(super) context: RecordedChildrenContext,
}

/// What a recorded `children_by_id` entry was resolved under. A later
/// occurrence may expand from that entry instead of walking the
/// package's manifest again only when its own context equals this one:
/// each field can change which children the walk produces.
#[derive(Debug, Clone)]
pub(in super::super) struct RecordedChildrenContext {
    /// Dependencies the package's own `peerDependencies` shadow, which
    /// the walk drops from its children.
    pub(in super::super) peer_shadowed: Arc<HashSet<String>>,
    /// The prior-lockfile key whose snapshot pinned the children, if the
    /// walk reused one. `None` under an update that unpins every edge,
    /// where the key pins nothing and an occurrence reached without one
    /// produces the same children.
    pub(in super::super) prior_key: Option<PkgNameVerPeer>,
    /// Whether the children were recorded from the prior lockfile's
    /// snapshot (`true`) rather than resolved from the package's manifest.
    pub(in super::super) reused: bool,
    /// Whether the resolving importer had an active update policy, which
    /// re-resolves what a keep-all importer reuses.
    pub(in super::super) update_active: bool,
    /// The scope the children resolved in. It decides which of each
    /// descendant's dependencies that descendant's own peers shadow.
    pub(in super::super) children_scope: Arc<ParentPkgAliases>,
}

impl RecordedChildrenContext {
    /// Whether a walk under `other` would re-resolve what the prior
    /// lockfile pinned for this recording, the churn reuse exists to
    /// avoid, and which leaves the occurrences that realized the
    /// pinned subtree pointing at children the record no longer holds.
    ///
    /// An update policy re-resolves a pin on purpose, so a walk under one
    /// is never held to the pins.
    pub(in super::super) fn pins_children_over(&self, other: &Self) -> bool {
        self.peer_shadowed == other.peer_shadowed
            && self.prior_key.is_some()
            && other.prior_key.is_none()
            && !other.update_active
    }
}

pub(in super::super) struct ChildrenOwnerClaim {
    pub(in super::super) owner: ChildrenOwner,
    pub(in super::super) owns_children: bool,
    /// The shadowed-dependency set in force for the package id; this
    /// occurrence's when it won the claim, the standing owner's when it
    /// lost. See [`ChildrenOwnerEntry::peer_shadowed`].
    pub(in super::super) peer_shadowed: Arc<HashSet<String>>,
}

/// `peer_shadowed` is this occurrence's own set; it is installed as the
/// package id's set only when the occurrence wins the claim, so the
/// losing occurrences of a concurrent claim all read back the winner's.
pub(in super::super) fn claim_children_owner(
    ctx: &TreeCtx,
    pkg_id: &Arc<str>,
    depth: i32,
    ancestor_ids: &AncestorPkgIds,
    peer_shadowed: HashSet<String>,
) -> ChildrenOwnerClaim {
    let owner = ChildrenOwner {
        update_active: !matches!(ctx.update_reuse_scope(), UpdateReuseScope::All),
        depth,
        importer_order: ctx.importer.order,
        parent_path: Arc::clone(ancestor_ids),
        importer_id: ctx.importer.id.clone(),
    };
    let (owns_children, peer_shadowed) = {
        let mut owners = lock_recoverable(&ctx.workspace.children.owner_by_id);
        match owners.get(pkg_id) {
            Some(existing) if !owner.wins_over(&existing.owner) => {
                (false, Arc::clone(&existing.peer_shadowed))
            }
            existing => {
                let mutated_shadowed = match existing {
                    Some(prev) => *prev.peer_shadowed != peer_shadowed,
                    None => !peer_shadowed.is_empty(),
                };
                let is_insert = existing.is_none();
                let peer_shadowed = Arc::new(peer_shadowed);
                owners.insert(
                    Arc::clone(pkg_id),
                    ChildrenOwnerEntry {
                        owner: owner.clone(),
                        peer_shadowed: Arc::clone(&peer_shadowed),
                    },
                );
                if mutated_shadowed {
                    ctx.workspace.children.split_cache.bump_mutation();
                } else if is_insert {
                    ctx.workspace.children.split_cache.bump_insertion();
                }
                (true, peer_shadowed)
            }
        }
    };
    if owns_children {
        record_first_importer(ctx, pkg_id, &owner);
    }
    ChildrenOwnerClaim { owner, owns_children, peer_shadowed }
}

pub(super) fn record_first_importer(ctx: &TreeCtx, pkg_id: &str, owner: &ChildrenOwner) {
    let mut first_importer = lock_recoverable(&ctx.workspace.children.first_importer_by_pkg);
    if first_importer.map().get(pkg_id) != Some(&owner.importer_id) {
        first_importer.map_mut().insert(pkg_id.to_string(), owner.importer_id.clone());
    }
}

/// Whether a warm-up already took this package's children. See
/// [`claim_children_warmup`].
pub(in super::super) fn children_warmup_claimed(ctx: &TreeCtx, pkg_id: &str) -> bool {
    lock_recoverable(&ctx.workspace.children.warmed_by_id).contains(pkg_id)
}

/// Whether this occurrence is the first to offer to warm its package's
/// children, so the speculative resolutions run once per package
/// rather than once per occurrence of it.
pub(in super::super) fn claim_children_warmup(ctx: &TreeCtx, pkg_id: &str) -> bool {
    let mut warmed = lock_recoverable(&ctx.workspace.children.warmed_by_id);
    // Every occurrence of a package offers, and all but the first are
    // turned away, so the owned key is built only for the one that
    // takes the warmup.
    !warmed.contains(pkg_id) && warmed.insert(Arc::from(pkg_id.to_string()))
}

/// What [`fn@record_children`] did with a walk's child edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum ChildrenRecording {
    /// This walk's ownership lapsed before it could publish, so the
    /// standing owner's children stand. Its node stays lazy and expands
    /// from whatever that owner recorded.
    Declined,
    /// Published, and the realized children every other occurrence node
    /// holds still stand.
    Published,
    /// Published over edges the other occurrence nodes realized, whose
    /// children are now stale.
    PublishedOverStale,
}

impl ChildrenRecording {
    /// The children to hang on the recording walk's own node.
    pub(in super::super) fn children(self, realized: BTreeMap<String, NodeId>) -> TreeChildren {
        match self {
            ChildrenRecording::Declined => TreeChildren::Lazy,
            ChildrenRecording::Published | ChildrenRecording::PublishedOverStale => {
                TreeChildren::Realized(Arc::new(realized))
            }
        }
    }
}

/// Publish a package's children together with the context that
/// produced them, and report what that did.
///
/// The ownership check and the comparison against the standing
/// recording happen under the same lock as the write: a claim that
/// landed while this walk ran has its own children to publish, and an
/// older walk finishing afterwards would otherwise overwrite them.
pub(in super::super) fn record_children(
    ctx: &TreeCtx,
    pkg_id: &Arc<str>,
    owner: &ChildrenOwner,
    edges: Vec<crate::resolved_tree::ChildEdge>,
    context: RecordedChildrenContext,
) -> ChildrenRecording {
    let recording = {
        let owners = lock_recoverable(&ctx.workspace.children.owner_by_id);
        if owners
            .get(pkg_id)
            .is_none_or(|entry| entry.owner != *owner)
        {
            return ChildrenRecording::Declined;
        }
        let mut children = lock_recoverable(&ctx.workspace.children.by_id);
        let recording = match children.get(pkg_id) {
            // Nothing recorded yet, so no occurrence node can hold
            // realized children of this package to stale.
            None => ChildrenRecording::Published,
            // A fresh walk that resolved against a prior key outlives a
            // later fresh walk without one unless the new walk was sent
            // through by `recorded_children_match` because a descendant's
            // peer-shadowed dependency split changed.
            Some(recorded)
                if !recorded.context.reused && recorded.context.pins_children_over(&context) =>
            {
                return ChildrenRecording::Declined;
            }
            Some(recorded) if *recorded.edges == edges => ChildrenRecording::Published,
            Some(_) => ChildrenRecording::PublishedOverStale,
        };
        let edges = Arc::new(edges);
        if ctx.workspace.hooks.finalized_package.is_some() {
            update_parent_index(
                &mut lock_recoverable(&ctx.workspace.finalization.parents_by_id),
                pkg_id,
                children.get(pkg_id).map(|recorded| recorded.edges.as_slice()),
                &edges,
            );
        }
        note_recorded_children_epoch(ctx, children.get(pkg_id), &edges, &context);
        children.insert(Arc::clone(pkg_id), RecordedChildren { edges, context });
        recording
    };
    ctx.workspace.tree.record_children_by_id_write(pkg_id.to_string());
    ctx.workspace.note_finalization_candidate(pkg_id);
    recording
}

fn note_recorded_children_epoch(
    ctx: &TreeCtx,
    previous: Option<&RecordedChildren>,
    edges: &[crate::resolved_tree::ChildEdge],
    context: &RecordedChildrenContext,
) {
    match previous {
        None => ctx.workspace.children.split_cache.bump_insertion(),
        Some(prev)
            if *prev.edges != *edges || prev.context.peer_shadowed != context.peer_shadowed =>
        {
            ctx.workspace.children.split_cache.bump_mutation();
        }
        Some(_) => {}
    }
}

/// Move `pkg_id` in the reverse parent index from the children it
/// recorded before (`previous`) to the ones it records now (`next`).
/// Recording the same edges again is a no-op, and a child dropped
/// from the record no longer lists `pkg_id` as a parent.
pub(super) fn update_parent_index(
    parents_by_id: &mut HashMap<Arc<str>, HashSet<Arc<str>>>,
    pkg_id: &Arc<str>,
    previous: Option<&[crate::resolved_tree::ChildEdge]>,
    next: &[crate::resolved_tree::ChildEdge],
) {
    if previous.is_some_and(|previous| previous == next) {
        return;
    }
    let kept: HashSet<&str> = next
        .iter()
        .map(|edge| edge.pkg_id.as_ref())
        .collect();
    for edge in previous.into_iter().flatten() {
        if kept.contains(edge.pkg_id.as_ref()) {
            continue;
        }
        if let Some(parents) = parents_by_id.get_mut(&edge.pkg_id) {
            parents.remove(pkg_id);
            if parents.is_empty() {
                parents_by_id.remove(&edge.pkg_id);
            }
        }
    }
    for edge in next {
        parents_by_id
            .entry(Arc::clone(&edge.pkg_id))
            .or_default()
            .insert(Arc::clone(pkg_id));
    }
}

/// Seed the peer-walker's `parentPkgs` filter with the names a
/// resolved package declares as peers.
pub(in super::super) fn register_peer_dep_names(
    ctx: &TreeCtx,
    peer_dependencies: &BTreeMap<String, PeerDep>,
) {
    let mut all_peers = lock_recoverable(&ctx.workspace.tree.all_peer_dep_names);
    for name in peer_dependencies.keys() {
        if all_peers.insert(name.clone()) {
            ctx.workspace.tree.record_peer_dep_name(name.clone());
        }
    }
}

pub(in super::super) fn register_shadowable_dep_names<'name>(
    ctx: &TreeCtx,
    names: impl IntoIterator<Item = &'name String>,
) {
    let mut names = names.into_iter().peekable();
    if names.peek().is_none() {
        return;
    }
    let mut shadowable = lock_recoverable(&ctx.workspace.children.shadowable_dep_names);
    for name in names {
        if !shadowable.contains(name) {
            shadowable.insert(name.clone());
        }
    }
}

pub(in super::super) fn is_current_children_owner(
    ctx: &TreeCtx,
    pkg_id: &str,
    owner: &ChildrenOwner,
) -> bool {
    lock_recoverable(&ctx.workspace.children.owner_by_id)
        .get(pkg_id)
        .is_some_and(|current| current.owner == *owner)
}

/// Record an occurrence node in the shared tree (lowering the depth of
/// a revisited leaf) and, on first insertion, in the per-package
/// reverse index [`fn@make_non_owner_nodes_lazy`] flips through.
pub(in super::super) fn insert_tree_node(
    ctx: &TreeCtx,
    node_id: NodeId,
    pkg_id: &Arc<str>,
    children: TreeChildren,
    depth: i32,
) {
    let mut written = true;
    let inserted =
        match lock_recoverable(&ctx.workspace.tree.dependencies_tree).entry(node_id.clone()) {
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                written = entry.get().depth > depth;
                if written {
                    entry.get_mut().depth = depth;
                }
                false
            }
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(DependenciesTreeNode::new(Arc::clone(pkg_id), children, depth));
                true
            }
        };
    if written {
        ctx.workspace.tree.record_tree_node_write(&node_id);
    }
    if inserted {
        lock_recoverable(&ctx.workspace.tree.nodes_by_pkg_id)
            .entry(Arc::clone(pkg_id))
            .or_default()
            .push(node_id);
    }
}

pub(in super::super) fn make_non_owner_nodes_lazy(
    ctx: &TreeCtx,
    pkg_id: &str,
    owner_node_id: &NodeId,
) {
    let pkg_nodes = match lock_recoverable(&ctx.workspace.tree.nodes_by_pkg_id).get(pkg_id) {
        Some(nodes) => nodes.clone(),
        None => return,
    };
    let mut tree = lock_recoverable(&ctx.workspace.tree.dependencies_tree);
    let mut rewritten = Vec::new();
    for node_id in pkg_nodes {
        if &node_id == owner_node_id {
            continue;
        }
        // An occurrence already reading the owner's children needs no
        // rewrite, and must not report one, since the signal makes the
        // discovery engine rebuild from scratch. In a peer-heavy graph
        // most occurrences of a package are already lazy.
        if let Some(node) = tree.get_mut(&node_id)
            && !matches!(node.children, TreeChildren::Lazy)
        {
            node.children = TreeChildren::Lazy;
            rewritten.push(node_id);
        }
    }
    drop(tree);
    let rewrote_any = !rewritten.is_empty();
    for node_id in &rewritten {
        ctx.workspace.tree.record_tree_node_write(node_id);
    }
    if rewrote_any {
        ctx.workspace.tree.record_children_rewrite();
    }
}

impl super::WorkspaceTreeCtx {
    pub(in super::super) fn record_locked_resolution(
        &self,
        node_id: &NodeId,
        locked: Option<Box<crate::resolved_tree::LockedResolution>>,
    ) {
        let mut nodes = lock_recoverable(&self.tree.dependencies_tree);
        let node = nodes.get_mut(node_id).expect("locked resolution belongs to an inserted node");
        // A shared leaf records artifact provenance; update precedence belongs to its importer.
        if locked.is_none() && matches!(node_id, NodeId::Leaf(_)) {
            return;
        }
        node.locked = locked;
        drop(nodes);
        self.tree.record_tree_node_write(node_id);
    }
}

#[cfg(test)]
mod test_support;
