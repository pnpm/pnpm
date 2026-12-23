use super::{
    super::super::{
        lock_recoverable,
        tree_ctx::TreeCtx,
    },
    alias_mask::{
        AliasMask,
        ShadowableAliasIndex,
    },
    split_cache::{
        CachedNode,
        NodeSplitDesc,
        SplitCache,
        SplitEpochs,
        SubtreeEvalInput,
        SubtreeSummary,
    },
    subgraph::{
        RawSubgraphNode,
        collect_recorded_subgraph,
        populate_packages_and_owners,
    },
    tarjan::compute_subtree_summaries,
};
use crate::{
    parent_pkg_aliases::ParentPkgAliases,
    peer_provider::dependencies_named_as_peers,
    resolved_tree::ChildEdge,
};
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone, Copy)]
struct SubtreeBuildMeta {
    epochs: SplitEpochs,
    all_complete: bool,
    cacheable: bool,
}

pub(super) fn load_subtree_eval_input(
    ctx: &TreeCtx,
    pkg_id: &str,
    children_scope: &ParentPkgAliases,
) -> Option<SubtreeEvalInput> {
    let state = &ctx.workspace.children.split_cache;
    let epochs = state.epochs();
    {
        let cache = state.lock_cache();
        if let Some(root_node) = cache.valid_node(pkg_id, epochs) {
            let root_scope_mask =
                Arc::new(root_scope_mask_for(children_scope, &cache.aliases, &root_node));
            return Some(SubtreeEvalInput {
                root_node,
                root_scope_mask,
                alias_epoch: cache.alias_epoch,
                fallback_nodes: None,
            });
        }
    }
    build_and_cache_subtree(ctx, pkg_id, children_scope)
}

fn root_scope_mask_for(
    children_scope: &ParentPkgAliases,
    aliases: &ShadowableAliasIndex,
    root_node: &CachedNode,
) -> AliasMask {
    let mut pending_bits = Vec::new();
    root_node.summary.union_must_be_present.push_set_bits(
        Some(&root_node.summary.union_must_be_absent),
        &mut pending_bits,
    );
    if pending_bits.is_empty() {
        return AliasMask::default();
    }
    let mut mask = AliasMask::default();
    children_scope.for_each_level(|level_names| {
        pending_bits.retain(|&bit| {
            if level_names.contains(aliases.name(bit)) {
                mask.set(bit);
                return false;
            }
            true
        });
        !pending_bits.is_empty()
    });
    mask
}

fn build_and_cache_subtree(
    ctx: &TreeCtx,
    pkg_id: &str,
    children_scope: &ParentPkgAliases,
) -> Option<SubtreeEvalInput> {
    let state = &ctx.workspace.children.split_cache;
    let (mut before, mut nodes) = collect_stable_subgraph(ctx, pkg_id)?;
    populate_packages_and_owners(ctx, &mut nodes);
    let mut after = state.epochs();
    if before.mutation != after.mutation {
        (before, nodes) = collect_stable_subgraph(ctx, pkg_id)?;
        populate_packages_and_owners(ctx, &mut nodes);
        after = state.epochs();
    }
    let all_complete = nodes.iter().all(|node| node.is_complete);
    let cacheable =
        before.mutation == after.mutation && (all_complete || before.insertion == after.insertion);
    Some(materialize_cached_subtree(
        ctx,
        pkg_id,
        children_scope,
        &nodes,
        SubtreeBuildMeta { epochs: after, all_complete, cacheable },
    ))
}

fn collect_stable_subgraph(
    ctx: &TreeCtx,
    pkg_id: &str,
) -> Option<(SplitEpochs, Vec<RawSubgraphNode>)> {
    let before = ctx.workspace.children.split_cache.epochs();
    let nodes = collect_recorded_subgraph(ctx, pkg_id)?;
    Some((before, nodes))
}

struct InternedSubtree {
    descs: Vec<NodeSplitDesc>,
    own_aliases: Vec<AliasMask>,
    alias_epoch: u64,
}

fn materialize_cached_subtree(
    ctx: &TreeCtx,
    pkg_id: &str,
    children_scope: &ParentPkgAliases,
    nodes: &[RawSubgraphNode],
    meta: SubtreeBuildMeta,
) -> SubtreeEvalInput {
    let auto_install_peers = ctx.workspace.policy.auto_install_peers;
    let interned = match intern_or_reuse_cached(
        ctx,
        pkg_id,
        children_scope,
        nodes,
        auto_install_peers,
        meta,
    ) {
        Ok(hit) => return hit,
        Err(interned) => interned,
    };
    let built = assemble_cached_nodes(
        nodes,
        interned.descs,
        interned.own_aliases,
        meta,
        interned.alias_epoch,
    );
    let root_node = Arc::clone(&built[0]);
    let mut cache = ctx.workspace.children.split_cache.lock_cache();
    let root_scope_mask = Arc::new(root_scope_mask_for(children_scope, &cache.aliases, &root_node));
    let can_store = meta.cacheable && cache.alias_epoch == interned.alias_epoch;
    let eval_epoch = if can_store { cache.alias_epoch } else { interned.alias_epoch };
    let fallback_nodes = store_or_fallback(&mut cache, nodes, built, can_store);
    SubtreeEvalInput { root_node, root_scope_mask, alias_epoch: eval_epoch, fallback_nodes }
}

fn intern_or_reuse_cached(
    ctx: &TreeCtx,
    pkg_id: &str,
    children_scope: &ParentPkgAliases,
    nodes: &[RawSubgraphNode],
    auto_install_peers: bool,
    meta: SubtreeBuildMeta,
) -> Result<SubtreeEvalInput, InternedSubtree> {
    let mut cache = ctx.workspace.children.split_cache.lock_cache();
    if meta.cacheable
        && let Some(root_node) = cache.valid_node(pkg_id, meta.epochs)
    {
        let root_scope_mask =
            Arc::new(root_scope_mask_for(children_scope, &cache.aliases, &root_node));
        return Ok(SubtreeEvalInput {
            root_node,
            root_scope_mask,
            alias_epoch: cache.alias_epoch,
            fallback_nodes: None,
        });
    }
    Err(intern_subtree_masks(&mut cache, nodes, auto_install_peers))
}

fn intern_subtree_masks(
    cache: &mut SplitCache,
    nodes: &[RawSubgraphNode],
    auto_install_peers: bool,
) -> InternedSubtree {
    let mut descs = Vec::with_capacity(nodes.len());
    let mut grew_aliases = false;
    for node in nodes {
        let standing = node.owner_shadowed.as_deref().or(node.recorded_shadowed.as_deref());
        let (desc, grew) = node_split_desc(
            node.manifest.as_deref(),
            standing,
            &mut cache.aliases,
            auto_install_peers,
        );
        grew_aliases |= grew;
        descs.push(desc);
    }
    if grew_aliases {
        cache.alias_epoch += 1;
    }
    let own_aliases = nodes
        .iter()
        .map(|node| edge_alias_mask(node.edges.as_deref().map(Vec::as_slice), &cache.aliases))
        .collect();
    InternedSubtree { descs, own_aliases, alias_epoch: cache.alias_epoch }
}

fn store_or_fallback(
    cache: &mut SplitCache,
    raw_nodes: &[RawSubgraphNode],
    built: Vec<Arc<CachedNode>>,
    cacheable: bool,
) -> Option<HashMap<Arc<str>, Arc<CachedNode>>> {
    if cacheable {
        for (raw, cached) in raw_nodes.iter().zip(built) {
            cache.nodes.insert(Arc::clone(&raw.pkg_id), cached);
        }
        return None;
    }
    Some(
        raw_nodes
            .iter()
            .zip(built)
            .map(|(raw, cached)| (Arc::clone(&raw.pkg_id), cached))
            .collect(),
    )
}

fn assemble_cached_nodes(
    nodes: &[RawSubgraphNode],
    descs: Vec<NodeSplitDesc>,
    own_aliases: Vec<AliasMask>,
    meta: SubtreeBuildMeta,
    alias_epoch: u64,
) -> Vec<Arc<CachedNode>> {
    let mut summaries = compute_subtree_summaries(nodes, &descs, &own_aliases);
    for summary in &mut summaries {
        summary.epochs = meta.epochs;
        summary.is_complete = meta.all_complete;
        summary.alias_epoch = alias_epoch;
    }
    nodes
        .iter()
        .zip(descs)
        .zip(own_aliases)
        .zip(summaries)
        .map(|(((node, desc), own_edge_aliases), summary)| {
            Arc::new(CachedNode {
                desc,
                own_edge_aliases,
                summary,
                edges: node.edges.as_ref().map(Arc::clone),
            })
        })
        .collect()
}

pub(super) fn node_split_desc(
    manifest: Option<&Value>,
    standing: Option<&HashSet<String>>,
    aliases: &mut ShadowableAliasIndex,
    auto_install_peers: bool,
) -> (NodeSplitDesc, bool) {
    let Some(standing) = standing else {
        return (NodeSplitDesc::default(), false);
    };
    let mut desc = NodeSplitDesc::default();
    let mut grew_aliases = false;
    let mut dep_peer_count = 0usize;
    let mut matched_standing = 0usize;
    for (name, is_optional_peer) in dependencies_named_as_peers(manifest) {
        dep_peer_count += 1;
        let in_standing = standing.contains(name.as_str());
        matched_standing += usize::from(in_standing);
        if auto_install_peers && !is_optional_peer {
            desc.always_mismatch |= !in_standing;
            continue;
        }
        let (bit, grew) = aliases.intern(name);
        grew_aliases |= grew;
        let mask = if in_standing { &mut desc.must_be_present } else { &mut desc.must_be_absent };
        mask.set(bit);
    }
    desc.always_mismatch |=
        matched_standing != standing.len() || (dep_peer_count == 0 && !standing.is_empty());
    (desc, grew_aliases)
}

fn edge_alias_mask(edges: Option<&[ChildEdge]>, aliases: &ShadowableAliasIndex) -> AliasMask {
    let mut mask = AliasMask::default();
    let Some(edges) = edges else {
        return mask;
    };
    for edge in edges {
        if let Some(bit) = aliases.bit_of(&edge.alias) {
            mask.set(bit);
        }
    }
    mask
}

/// Load a standalone node not present in `children.by_id` (e.g. a leaf). Returns
/// `None` if interning its peers advances `alias_epoch`, requiring a BFS restart.
pub(super) fn load_leaf_cached_node(
    ctx: &TreeCtx,
    pkg_id: &Arc<str>,
    expected_alias_epoch: u64,
) -> Option<Arc<CachedNode>> {
    let manifest = lock_recoverable(&ctx.workspace.tree.packages)
        .get(pkg_id)
        .and_then(|pkg| {
            pkg.result().package.manifest
                .as_ref()
                .map(Arc::clone)
        });
    let standing = lock_recoverable(&ctx.workspace.children.owner_by_id)
        .get(pkg_id)
        .map(|entry| Arc::clone(&entry.peer_shadowed));
    let mut cache = ctx.workspace.children.split_cache.lock_cache();
    if cache.alias_epoch != expected_alias_epoch {
        return None;
    }
    let Some(standing) = standing else {
        return Some(Arc::new(empty_leaf_cached_node()));
    };
    let auto_install_peers = ctx.workspace.policy.auto_install_peers;
    let (desc, grew) = node_split_desc(
        manifest.as_deref(),
        Some(&*standing),
        &mut cache.aliases,
        auto_install_peers,
    );
    if grew {
        cache.alias_epoch += 1;
        return None;
    }
    Some(Arc::new(CachedNode {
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
