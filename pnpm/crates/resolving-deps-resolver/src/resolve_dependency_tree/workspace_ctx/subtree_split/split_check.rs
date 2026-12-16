use super::{
    super::{
        Arc,
        ChildrenOwner,
        HashMap,
        HashSet,
        ParentPkgAliases,
        TreeCtx,
        lock_recoverable,
    },
    alias_mask::AliasMask,
    path_chain::{
        AncestorGuard,
        PathNode,
        cmp_same_depth_paths,
        owner_wins_or_ties,
    },
    split_summary::{
        CachedNode,
        NodeSplitDesc,
        SplitCache,
        SplitEpochs,
        SubtreeEvalInput,
        SubtreeSummary,
        load_subtree_eval_input,
        node_split_desc,
    },
};
use std::cmp::Ordering;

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
    scope_mask: AliasMask,
    children_scope_mask: AliasMask,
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
    let mut work = BfsWorkspace {
        ctx,
        owner,
        alias_epoch: eval.alias_epoch,
        fallback_nodes: eval.fallback_nodes,
        scratch_suffix: Vec::new(),
        surviving_buf: Vec::new(),
        winners_buf: Vec::new(),
    };
    let mut current_level = Vec::new();
    let mut next_level = Vec::new();
    let root_input = PushChildrenInput {
        parent_depth: owner.depth,
        parent_path_idx: 0,
        parent_scope: &eval.root_scope_mask,
        node: &eval.root_node,
    };
    let outcome = {
        let state = &ctx.workspace.children.split_cache;
        let epochs = state.epochs();
        let cache = state.lock_cache();
        push_children_with_cache(&work, &cache, epochs, &guard, &root_input, &mut current_level)
    };
    if matches!(outcome, BfsOutcome::Restart) {
        return BfsOutcome::Restart;
    }
    run_bfs_levels(&mut work, &mut guard, &mut current_level, &mut next_level)
}

fn run_bfs_levels(
    work: &mut BfsWorkspace<'_>,
    guard: &mut AncestorGuard<'_>,
    current_level: &mut Vec<SplitCandidate>,
    next_level: &mut Vec<SplitCandidate>,
) -> BfsOutcome {
    while !current_level.is_empty() {
        next_level.clear();
        level_winner_indices(&guard.arena, current_level, &mut work.winners_buf);
        let outcome = advance_split_level(work, guard, current_level, next_level);
        if !matches!(outcome, BfsOutcome::Unchanged) {
            return outcome;
        }
        std::mem::swap(current_level, next_level);
    }
    BfsOutcome::Unchanged
}

fn advance_split_level(
    work: &mut BfsWorkspace<'_>,
    guard: &mut AncestorGuard<'_>,
    current_level: &[SplitCandidate],
    next_level: &mut Vec<SplitCandidate>,
) -> BfsOutcome {
    filter_owned_winners(work, &guard.arena, current_level);
    if work.surviving_buf.is_empty() {
        return BfsOutcome::Unchanged;
    }
    loop {
        match try_advance_level_cached(work, guard, current_level, next_level) {
            Ok(outcome) => return outcome,
            Err(LevelCacheMiss::Restart) => return BfsOutcome::Restart,
            Err(LevelCacheMiss::Missing(pkg_id)) => {
                if let Err(outcome) = warm_missing_node(work, &pkg_id) {
                    return outcome;
                }
                next_level.clear();
            }
        }
    }
}

fn try_advance_level_cached(
    work: &BfsWorkspace<'_>,
    guard: &mut AncestorGuard<'_>,
    current_level: &[SplitCandidate],
    next_level: &mut Vec<SplitCandidate>,
) -> Result<BfsOutcome, LevelCacheMiss> {
    let state = &work.ctx.workspace.children.split_cache;
    let epochs = state.epochs();
    let cache = state.lock_cache();
    if cache.alias_epoch != work.alias_epoch {
        return Err(LevelCacheMiss::Restart);
    }
    for &cand_idx in &work.surviving_buf {
        let cand = &current_level[cand_idx];
        let Some(cached) =
            lookup_cached_node(&cache, work.fallback_nodes.as_ref(), &cand.pkg_id, epochs)
        else {
            return Err(LevelCacheMiss::Missing(Arc::clone(&cand.pkg_id)));
        };
        if cached.desc.changes_split(&cand.scope_mask) {
            return Ok(BfsOutcome::Changed);
        }
        if !cached.summary.may_change() || cached.edges.as_deref().is_none_or(Vec::is_empty) {
            continue;
        }
        let path_idx = guard.push(cand.parent_path_idx, Arc::clone(&cand.pkg_id));
        let input = PushChildrenInput {
            parent_depth: cand.depth,
            parent_path_idx: path_idx,
            parent_scope: &cand.children_scope_mask,
            node: cached,
        };
        if matches!(
            push_children_with_cache(work, &cache, epochs, guard, &input, next_level),
            BfsOutcome::Restart,
        ) {
            return Err(LevelCacheMiss::Restart);
        }
    }
    Ok(BfsOutcome::Unchanged)
}

fn lookup_cached_node<'cache>(
    cache: &'cache SplitCache,
    fallback_nodes: Option<&'cache HashMap<Arc<str>, Arc<CachedNode>>>,
    pkg_id: &str,
    epochs: SplitEpochs,
) -> Option<&'cache CachedNode> {
    fallback_nodes
        .and_then(|nodes| nodes.get(pkg_id))
        .map(Arc::as_ref)
        .or_else(|| {
            cache.nodes
                .get(pkg_id)
                .filter(|node| node.summary.is_valid(epochs, cache.alias_epoch))
                .map(Arc::as_ref)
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
    load_leaf_node_for_bfs(work, pkg_id)
}

fn load_leaf_node_for_bfs(
    work: &BfsWorkspace<'_>,
    pkg_id: &Arc<str>,
) -> Result<Arc<CachedNode>, BfsOutcome> {
    let manifest = lock_recoverable(&work.ctx.workspace.tree.packages)
        .get(pkg_id)
        .and_then(|pkg| {
            pkg.result().package.manifest
                .as_ref()
                .map(Arc::clone)
        });
    let standing = lock_recoverable(&work.ctx.workspace.children.owner_by_id)
        .get(pkg_id)
        .map(|entry| Arc::clone(&entry.peer_shadowed));
    let mut cache = work.ctx.workspace.children.split_cache.lock_cache();
    if cache.alias_epoch != work.alias_epoch {
        return Err(BfsOutcome::Restart);
    }
    let Some(standing) = standing else {
        return Ok(Arc::new(empty_leaf_cached_node()));
    };
    let auto_install_peers = work.ctx.workspace.policy.auto_install_peers;
    let (desc, grew) = node_split_desc(
        manifest.as_deref(),
        Some(&*standing),
        &mut cache.aliases,
        auto_install_peers,
    );
    if grew {
        cache.alias_epoch += 1;
        return Err(BfsOutcome::Restart);
    }
    Ok(Arc::new(CachedNode {
        desc,
        own_edge_aliases: AliasMask::default(),
        summary: SubtreeSummary::default(),
        edges: None,
    }))
}

fn empty_leaf_cached_node() -> CachedNode {
    CachedNode {
        desc: NodeSplitDesc::default(),
        own_edge_aliases: AliasMask::default(),
        summary: SubtreeSummary::default(),
        edges: None,
    }
}

struct PushChildrenInput<'node> {
    parent_depth: i32,
    parent_path_idx: usize,
    parent_scope: &'node AliasMask,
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
    let mut children_scope = input.parent_scope.clone();
    children_scope.or_assign(&input.node.own_edge_aliases);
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
            scope_mask: input.parent_scope.clone(),
            children_scope_mask: children_scope.clone(),
        });
    }
    BfsOutcome::Unchanged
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
