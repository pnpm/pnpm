pub(in crate::resolve_dependency_tree) use split_cache::SplitCacheState;

mod alias_mask;
mod path_chain;
mod split_cache;
mod split_check;
mod split_summary;
mod subgraph;
mod tarjan;
#[cfg(test)]
mod tests;

use super::{
    super::{
        lock_recoverable,
        tree_ctx::TreeCtx,
        walk::{
            closes_cycle,
            node_id_for,
        },
    },
    ChildrenOwner,
    RecordedChildrenContext,
    children_ownership::{
        insert_tree_node,
        make_non_owner_nodes_lazy,
        record_first_importer,
    },
};
use crate::{
    node_id::NodeId,
    resolved_tree::{
        AncestorPkgIds,
        TreeChildren,
    },
};
use pnpm_lockfile::PkgNameVerPeer;
use rustc_hash::FxHashMap as HashMap;
use split_check::subtree_changes_owner_split;
use std::{
    collections::BTreeMap,
    sync::Arc,
};

/// Whether this package's recorded children were resolved under
/// `context`, and can therefore be expanded from instead of walked
/// again. The walk that recorded them need not be the one owning the
/// children now, which is why the comparison is against the recorded
/// context rather than against the standing claim.
pub(in super::super) fn recorded_children_match(
    ctx: &TreeCtx,
    pkg_id: &str,
    owner: &ChildrenOwner,
    context: &RecordedChildrenContext,
) -> bool {
    let base_matches = lock_recoverable(&ctx.workspace.children.by_id)
        .get(pkg_id)
        .is_some_and(|recorded| {
            recorded.context.peer_shadowed == context.peer_shadowed
                && ((recorded.context.prior_key == context.prior_key
                    && recorded.context.update_active == context.update_active)
                    || recorded.context.pins_children_over(context))
        });
    base_matches && !subtree_changes_owner_split(ctx, pkg_id, owner, &context.children_scope)
}

/// The prior-lockfile key this package's recorded children were pinned
/// under, when a later fresh owner re-walks them so its own children
/// keep their pins where their peer-provider split still matches.
pub(in super::super) fn recorded_prior_key(ctx: &TreeCtx, pkg_id: &str) -> Option<PkgNameVerPeer> {
    lock_recoverable(&ctx.workspace.children.by_id)
        .get(pkg_id)
        .and_then(|recorded| recorded.context.prior_key.clone())
}

struct OwnedParent {
    pkg_id: Arc<str>,
    node_id: NodeId,
    depth: i32,
    parent_path: AncestorPkgIds,
}

struct ChildCandidate {
    pkg_id: Arc<str>,
    node_id: NodeId,
    depth: i32,
    parent_path: AncestorPkgIds,
    is_link: bool,
}

fn recorded_parent_edges(
    ctx: &TreeCtx,
    pkg_id: &str,
) -> Option<Arc<Vec<crate::resolved_tree::ChildEdge>>> {
    lock_recoverable(&ctx.workspace.children.by_id)
        .get(pkg_id)
        .filter(|recorded| !recorded.edges.is_empty())
        .map(|recorded| Arc::clone(&recorded.edges))
}

fn realize_parent(ctx: &TreeCtx, parent: OwnedParent, candidates: &mut Vec<ChildCandidate>) {
    let mut realized = BTreeMap::new();
    if let Some(edges) = recorded_parent_edges(ctx, &parent.pkg_id) {
        push_parent_children(ctx, &parent, &edges, &mut realized, candidates);
    }
    make_non_owner_nodes_lazy(ctx, &parent.pkg_id, &parent.node_id);
    insert_tree_node(
        ctx,
        parent.node_id,
        &parent.pkg_id,
        TreeChildren::Realized(Arc::new(realized)),
        parent.depth,
    );
}

fn push_parent_children(
    ctx: &TreeCtx,
    parent: &OwnedParent,
    edges: &[crate::resolved_tree::ChildEdge],
    realized: &mut BTreeMap<String, NodeId>,
    candidates: &mut Vec<ChildCandidate>,
) {
    let next_path: AncestorPkgIds = Arc::new(
        parent.parent_path
            .iter()
            .cloned()
            .chain(std::iter::once(Arc::clone(&parent.pkg_id)))
            .collect(),
    );
    let packages = lock_recoverable(&ctx.workspace.tree.packages);
    for edge in edges {
        if closes_cycle(&next_path, &edge.pkg_id) {
            continue;
        }
        let is_link = edge.pkg_id.starts_with("link:");
        let is_leaf = is_link || packages.get(&edge.pkg_id).is_some_and(|pkg| pkg.is_leaf);
        let child_node_id = node_id_for(is_leaf, &edge.pkg_id);
        realized.insert(edge.alias.clone(), child_node_id.clone());
        candidates.push(ChildCandidate {
            pkg_id: Arc::clone(&edge.pkg_id),
            node_id: child_node_id,
            depth: parent.depth + 1,
            parent_path: Arc::clone(&next_path),
            is_link,
        });
    }
}

/// Advance children ownership and realize
/// [`DependenciesTreeNode`](crate::resolved_tree::DependenciesTreeNode)s
/// through `pkg_id`'s recorded subtree when a winning owner reuses
/// `pkg_id`'s recorded children instead of walking the subtree again.
pub(in super::super) fn claim_recorded_subtree_owners(
    ctx: &TreeCtx,
    pkg_id: &Arc<str>,
    node_id: &NodeId,
    owner: &ChildrenOwner,
) {
    let mut current_parents = vec![OwnedParent {
        pkg_id: Arc::clone(pkg_id),
        node_id: node_id.clone(),
        depth: owner.depth,
        parent_path: Arc::clone(&owner.parent_path),
    }];
    while !current_parents.is_empty() {
        let mut candidates = Vec::new();
        for parent in current_parents {
            realize_parent(ctx, parent, &mut candidates);
        }
        let best_by_id = candidate_level_winners(&candidates);
        current_parents = candidates
            .into_iter()
            .enumerate()
            .filter_map(|(idx, cand)| settle_child_candidate(ctx, owner, idx, cand, &best_by_id))
            .collect();
    }
}

fn candidate_level_winners(candidates: &[ChildCandidate]) -> HashMap<Arc<str>, usize> {
    let mut best_by_id: HashMap<Arc<str>, usize> = HashMap::default();
    for (idx, cand) in candidates.iter().enumerate() {
        if cand.is_link {
            continue;
        }
        let best = *best_by_id
            .entry(Arc::clone(&cand.pkg_id))
            .or_insert(idx);
        if (&candidates[best].depth, &candidates[best].parent_path)
            > (&cand.depth, &cand.parent_path)
        {
            best_by_id.insert(Arc::clone(&cand.pkg_id), idx);
        }
    }
    best_by_id
}

fn settle_child_candidate(
    ctx: &TreeCtx,
    owner: &ChildrenOwner,
    idx: usize,
    cand: ChildCandidate,
    best_by_id: &HashMap<Arc<str>, usize>,
) -> Option<OwnedParent> {
    if cand.is_link {
        insert_tree_node(
            ctx,
            cand.node_id,
            &cand.pkg_id,
            TreeChildren::Realized(Arc::new(BTreeMap::new())),
            -1,
        );
        return None;
    }
    let won =
        best_by_id.get(&cand.pkg_id) == Some(&idx) && try_claim_candidate_owner(ctx, owner, &cand);
    if won {
        Some(OwnedParent {
            pkg_id: cand.pkg_id,
            node_id: cand.node_id,
            depth: cand.depth,
            parent_path: cand.parent_path,
        })
    } else {
        insert_tree_node(ctx, cand.node_id, &cand.pkg_id, TreeChildren::Lazy, cand.depth);
        None
    }
}

fn try_claim_candidate_owner(ctx: &TreeCtx, owner: &ChildrenOwner, cand: &ChildCandidate) -> bool {
    let cand_owner = ChildrenOwner {
        update_active: owner.update_active,
        depth: cand.depth,
        importer_order: owner.importer_order,
        parent_path: Arc::clone(&cand.parent_path),
        importer_id: owner.importer_id.clone(),
    };
    let won = {
        let mut owners = lock_recoverable(&ctx.workspace.children.owner_by_id);
        match owners.get_mut(&cand.pkg_id) {
            Some(existing) if cand_owner.wins_over(&existing.owner) => {
                existing.owner = cand_owner.clone();
                true
            }
            _ => false,
        }
    };
    if won {
        record_first_importer(ctx, &cand.pkg_id, &cand_owner);
    }
    won
}
