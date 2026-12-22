use super::{
    super::{
        super::{
            lock_recoverable,
            tree_ctx::TreeCtx,
        },
        ChildrenOwner,
    },
    alias_mask::AliasMask,
    path_chain::{
        AncestorGuard,
        PathNode,
        cmp_same_depth_paths,
        owner_wins_or_ties,
    },
    split_cache::{
        CachedNode,
        SplitCache,
        SplitEpochs,
        SubtreeEvalInput,
    },
    split_summary::{
        load_leaf_cached_node,
        load_subtree_eval_input,
    },
};
use crate::parent_pkg_aliases::ParentPkgAliases;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    cmp::Ordering,
    sync::Arc,
};

/// Whether any descendant in `pkg_id`'s recorded subtree that this walk's
/// `owner` would own (or tie for ownership of) has a peer-shadowed
/// dependency split under `children_scope` that differs from its standing
/// recording.
pub(in super::super) fn subtree_changes_owner_split(
    ctx: &TreeCtx,
    pkg_id: &str,
    owner: &ChildrenOwner,
    children_scope: &Arc<ParentPkgAliases>,
) -> bool {
    if lock_recoverable(&ctx.workspace.children.shadowable_dep_names).is_empty() {
        return false;
    }
    loop {
        let Some(eval) = load_subtree_eval_input(ctx, pkg_id, children_scope) else {
            return false;
        };
        if !eval.root_node.summary.may_change()
            || eval.root_node.summary.definitely_safe(&eval.root_scope_mask)
        {
            return false;
        }
        match run_fast_bfs(ctx, pkg_id, owner, eval) {
            BfsOutcome::Changed => return true,
            BfsOutcome::Unchanged => return false,
            BfsOutcome::Restart => {}
        }
    }
}

enum BfsOutcome {
    Changed,
    Unchanged,
    Restart,
}

enum LevelCacheMiss {
    Restart,
    Missing(Arc<str>),
}

struct SplitCandidate {
    pkg_id: Arc<str>,
    depth: i32,
    parent_path_idx: usize,
    scope_mask: Arc<AliasMask>,
    children_scope_mask: Arc<AliasMask>,
}

struct PendingParent {
    parent_depth: i32,
    parent_path_idx: usize,
    parent_scope: Arc<AliasMask>,
    node: Arc<CachedNode>,
}

#[derive(Default)]
struct LevelBuffers {
    current: Vec<SplitCandidate>,
    next: Vec<SplitCandidate>,
    nodes: Vec<(usize, Arc<CachedNode>)>,
    parents: Vec<PendingParent>,
}

struct BfsWorkspace<'ctx> {
    ctx: &'ctx TreeCtx,
    owner: &'ctx ChildrenOwner,
    alias_epoch: u64,
    fallback_nodes: Option<HashMap<Arc<str>, Arc<CachedNode>>>,
    scratch_suffix: Vec<usize>,
    surviving_buf: Vec<usize>,
    winners_buf: Vec<usize>,
}

fn run_fast_bfs(
    ctx: &TreeCtx,
    pkg_id: &str,
    owner: &ChildrenOwner,
    eval: SubtreeEvalInput,
) -> BfsOutcome {
    let mut guard = AncestorGuard::new(&owner.parent_path, Arc::from(pkg_id));
    let root_node = eval.root_node;
    let root_scope_mask = eval.root_scope_mask;
    let mut work = BfsWorkspace {
        ctx,
        owner,
        alias_epoch: eval.alias_epoch,
        fallback_nodes: eval.fallback_nodes,
        scratch_suffix: Vec::new(),
        surviving_buf: Vec::new(),
        winners_buf: Vec::new(),
    };
    let mut bufs = LevelBuffers::default();
    let root_parent = PushChildrenInput {
        parent_depth: owner.depth,
        parent_path_idx: 0,
        parent_scope: &root_scope_mask,
        node: &root_node,
    };
    let outcome = {
        let state = &ctx.workspace.children.split_cache;
        let epochs = state.epochs();
        let cache = state.lock_cache();
        push_children_with_cache(&work, &cache, epochs, &guard, &root_parent, &mut bufs.current)
    };
    if matches!(outcome, BfsOutcome::Restart) {
        return BfsOutcome::Restart;
    }
    run_bfs_levels(&mut work, &mut guard, &mut bufs)
}

fn run_bfs_levels(
    work: &mut BfsWorkspace<'_>,
    guard: &mut AncestorGuard<'_>,
    bufs: &mut LevelBuffers,
) -> BfsOutcome {
    while !bufs.current.is_empty() {
        bufs.next.clear();
        level_winner_indices(&guard.arena, &bufs.current, &mut work.winners_buf);
        let outcome = advance_split_level(work, guard, bufs);
        if !matches!(outcome, BfsOutcome::Unchanged) {
            return outcome;
        }
        std::mem::swap(&mut bufs.current, &mut bufs.next);
    }
    BfsOutcome::Unchanged
}

fn advance_split_level(
    work: &mut BfsWorkspace<'_>,
    guard: &mut AncestorGuard<'_>,
    bufs: &mut LevelBuffers,
) -> BfsOutcome {
    filter_owned_winners(work, &guard.arena, &bufs.current);
    if work.surviving_buf.is_empty() {
        return BfsOutcome::Unchanged;
    }
    loop {
        match try_advance_level_cached(work, guard, bufs) {
            Ok(outcome) => return outcome,
            Err(LevelCacheMiss::Restart) => return BfsOutcome::Restart,
            Err(LevelCacheMiss::Missing(pkg_id)) => {
                if let Err(outcome) = warm_missing_node(work, &pkg_id) {
                    return outcome;
                }
                bufs.next.clear();
            }
        }
    }
}

fn try_advance_level_cached(
    work: &BfsWorkspace<'_>,
    guard: &mut AncestorGuard<'_>,
    bufs: &mut LevelBuffers,
) -> Result<BfsOutcome, LevelCacheMiss> {
    collect_level_nodes(work, bufs)?;
    bufs.parents.clear();
    for (cand_idx, cached) in bufs.nodes.drain(..) {
        let cand = &bufs.current[cand_idx];
        if cached.desc.changes_split(&cand.scope_mask) {
            return Ok(BfsOutcome::Changed);
        }
        if !cached.summary.may_change() || cached.edges.as_deref().is_none_or(Vec::is_empty) {
            continue;
        }
        let path_idx = guard.push(cand.parent_path_idx, Arc::clone(&cand.pkg_id));
        bufs.parents.push(PendingParent {
            parent_depth: cand.depth,
            parent_path_idx: path_idx,
            parent_scope: Arc::clone(&cand.children_scope_mask),
            node: cached,
        });
    }
    push_pending_parents(work, guard, bufs)?;
    Ok(BfsOutcome::Unchanged)
}

fn collect_level_nodes(
    work: &BfsWorkspace<'_>,
    bufs: &mut LevelBuffers,
) -> Result<(), LevelCacheMiss> {
    bufs.nodes.clear();
    let state = &work.ctx.workspace.children.split_cache;
    let epochs = state.epochs();
    let cache = state.lock_cache();
    if cache.alias_epoch != work.alias_epoch {
        return Err(LevelCacheMiss::Restart);
    }
    for &cand_idx in &work.surviving_buf {
        let pkg_id = &bufs.current[cand_idx].pkg_id;
        let Some(cached) = lookup_cached_node(&cache, work.fallback_nodes.as_ref(), pkg_id, epochs)
        else {
            return Err(LevelCacheMiss::Missing(Arc::clone(pkg_id)));
        };
        bufs.nodes.push((cand_idx, Arc::clone(cached)));
    }
    Ok(())
}

fn push_pending_parents(
    work: &BfsWorkspace<'_>,
    guard: &AncestorGuard<'_>,
    bufs: &mut LevelBuffers,
) -> Result<(), LevelCacheMiss> {
    if bufs.parents.is_empty() {
        return Ok(());
    }
    let state = &work.ctx.workspace.children.split_cache;
    let epochs = state.epochs();
    let cache = state.lock_cache();
    if cache.alias_epoch != work.alias_epoch {
        return Err(LevelCacheMiss::Restart);
    }
    for parent in bufs.parents.drain(..) {
        let input = PushChildrenInput {
            parent_depth: parent.parent_depth,
            parent_path_idx: parent.parent_path_idx,
            parent_scope: &parent.parent_scope,
            node: &parent.node,
        };
        if matches!(
            push_children_with_cache(work, &cache, epochs, guard, &input, &mut bufs.next),
            BfsOutcome::Restart,
        ) {
            return Err(LevelCacheMiss::Restart);
        }
    }
    Ok(())
}

fn lookup_cached_node<'cache>(
    cache: &'cache SplitCache,
    fallback_nodes: Option<&'cache HashMap<Arc<str>, Arc<CachedNode>>>,
    pkg_id: &str,
    epochs: SplitEpochs,
) -> Option<&'cache Arc<CachedNode>> {
    fallback_nodes
        .and_then(|nodes| nodes.get(pkg_id))
        .or_else(|| {
            cache.nodes
                .get(pkg_id)
                .filter(|node| node.summary.is_valid(epochs, cache.alias_epoch))
        })
}

fn warm_missing_node(work: &mut BfsWorkspace<'_>, pkg_id: &Arc<str>) -> Result<(), BfsOutcome> {
    let loaded = load_single_node_for_bfs(work, pkg_id)?;
    let state = &work.ctx.workspace.children.split_cache;
    let epochs = state.epochs();
    let cache = state.lock_cache();
    if cache.alias_epoch != work.alias_epoch {
        return Err(BfsOutcome::Restart);
    }
    if cache.valid_node(pkg_id, epochs).is_none() {
        work.fallback_nodes
            .get_or_insert_with(HashMap::default)
            .insert(Arc::clone(pkg_id), loaded);
    }
    Ok(())
}

fn filter_owned_winners(
    work: &mut BfsWorkspace<'_>,
    arena: &[PathNode],
    current_level: &[SplitCandidate],
) {
    work.surviving_buf.clear();
    let owners = lock_recoverable(&work.ctx.workspace.children.owner_by_id);
    for &idx in &work.winners_buf {
        let cand = &current_level[idx];
        let wins_or_ties = owners
            .get(&cand.pkg_id)
            .is_none_or(|existing| {
                owner_wins_or_ties(
                    work.owner,
                    cand.depth,
                    arena,
                    cand.parent_path_idx,
                    &existing.owner,
                    &mut work.scratch_suffix,
                )
            });
        if wins_or_ties {
            work.surviving_buf.push(idx);
        }
    }
}

fn load_single_node_for_bfs(
    work: &mut BfsWorkspace<'_>,
    pkg_id: &Arc<str>,
) -> Result<Arc<CachedNode>, BfsOutcome> {
    let empty_scope = ParentPkgAliases::root(HashSet::default());
    if let Some(eval) = load_subtree_eval_input(work.ctx, pkg_id, &empty_scope) {
        if eval.alias_epoch != work.alias_epoch {
            return Err(BfsOutcome::Restart);
        }
        if let Some(nodes) = eval.fallback_nodes {
            let map = work.fallback_nodes.get_or_insert_with(HashMap::default);
            map.extend(nodes);
        }
        return Ok(eval.root_node);
    }
    load_leaf_cached_node(work.ctx, pkg_id, work.alias_epoch).ok_or(BfsOutcome::Restart)
}

struct PushChildrenInput<'node> {
    parent_depth: i32,
    parent_path_idx: usize,
    parent_scope: &'node Arc<AliasMask>,
    node: &'node CachedNode,
}

fn push_children_with_cache(
    work: &BfsWorkspace<'_>,
    cache: &SplitCache,
    epochs: SplitEpochs,
    guard: &AncestorGuard<'_>,
    input: &PushChildrenInput<'_>,
    out: &mut Vec<SplitCandidate>,
) -> BfsOutcome {
    let Some(edges) = input.node.edges.as_deref() else {
        return BfsOutcome::Unchanged;
    };
    if edges.is_empty() {
        return BfsOutcome::Unchanged;
    }
    if cache.alias_epoch != work.alias_epoch {
        return BfsOutcome::Restart;
    }
    let children_scope = children_scope_for(input.parent_scope, &input.node.own_edge_aliases);
    for edge in edges {
        if guard.contains(input.parent_path_idx, &edge.pkg_id) {
            continue;
        }
        let may_change =
            lookup_cached_node(cache, work.fallback_nodes.as_ref(), &edge.pkg_id, epochs)
                .is_none_or(|node| node.desc.may_change() || node.summary.may_change());
        if !may_change {
            continue;
        }
        out.push(SplitCandidate {
            pkg_id: Arc::clone(&edge.pkg_id),
            depth: input.parent_depth + 1,
            parent_path_idx: input.parent_path_idx,
            scope_mask: Arc::clone(input.parent_scope),
            children_scope_mask: Arc::clone(&children_scope),
        });
    }
    BfsOutcome::Unchanged
}

fn children_scope_for(
    parent_scope: &Arc<AliasMask>,
    own_edge_aliases: &AliasMask,
) -> Arc<AliasMask> {
    if own_edge_aliases.is_empty() {
        return Arc::clone(parent_scope);
    }
    let mut extended = (**parent_scope).clone();
    extended.or_assign(own_edge_aliases);
    Arc::new(extended)
}

fn level_winner_indices(
    arena: &[PathNode],
    current_level: &[SplitCandidate],
    winners: &mut Vec<usize>,
) {
    winners.clear();
    if current_level.len() <= 1 {
        if !current_level.is_empty() {
            winners.push(0);
        }
        return;
    }
    let mut best_by_id: HashMap<&str, usize> = HashMap::default();
    for (idx, cand) in current_level.iter().enumerate() {
        let best = *best_by_id.entry(&cand.pkg_id).or_insert(idx);
        let ord = current_level[best].depth
            .cmp(&cand.depth)
            .then_with(|| {
                cmp_same_depth_paths(
                    arena,
                    current_level[best].parent_path_idx,
                    cand.parent_path_idx,
                )
            });
        if ord == Ordering::Greater {
            best_by_id.insert(&cand.pkg_id, idx);
        }
    }
    winners.extend(best_by_id.into_values());
    winners.sort_unstable();
}
