use super::{
    super::{
        Arc,
        HashMap,
        HashSet,
        ParentPkgAliases,
        TreeCtx,
        lock_recoverable,
    },
    alias_mask::{
        AliasMask,
        ShadowableAliasIndex,
    },
    subgraph::{
        RawSubgraphNode,
        collect_recorded_subgraph,
        populate_packages_and_owners,
    },
    tarjan::compute_subtree_summaries,
};
use crate::{
    peer_provider::dependencies_named_as_peers,
    resolved_tree::ChildEdge,
};
use serde_json::Value;
use std::sync::{
    Mutex,
    atomic::{
        AtomicU64,
        Ordering as AtomicOrdering,
    },
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct SplitEpochs {
    pub(super) mutation: u64,
    pub(super) insertion: u64,
}

#[derive(Default)]
pub(in crate::resolve_dependency_tree) struct SplitCacheState {
    mutation_epoch: AtomicU64,
    insertion_epoch: AtomicU64,
    cache: Mutex<SplitCache>,
}

impl SplitCacheState {
    pub(in crate::resolve_dependency_tree) fn bump_mutation(&self) {
        self.mutation_epoch.fetch_add(1, AtomicOrdering::Release);
    }

    pub(in crate::resolve_dependency_tree) fn bump_insertion(&self) {
        self.insertion_epoch.fetch_add(1, AtomicOrdering::Release);
    }

    pub(in crate::resolve_dependency_tree) fn note_manifest_update(
        &self,
        previous: Option<&Arc<Value>>,
        next: Option<&Arc<Value>>,
    ) {
        let changed = match (previous, next) {
            (Some(old_manifest), Some(new_manifest)) => !Arc::ptr_eq(old_manifest, new_manifest),
            (None, None) => false,
            _ => true,
        };
        if changed {
            self.bump_mutation();
        }
    }

    pub(super) fn epochs(&self) -> SplitEpochs {
        SplitEpochs {
            mutation: self.mutation_epoch.load(AtomicOrdering::Acquire),
            insertion: self.insertion_epoch.load(AtomicOrdering::Acquire),
        }
    }

    pub(super) fn lock_cache(&self) -> std::sync::MutexGuard<'_, SplitCache> {
        lock_recoverable(&self.cache)
    }
}

#[derive(Default)]
pub(super) struct SplitCache {
    pub(super) alias_epoch: u64,
    pub(super) aliases: ShadowableAliasIndex,
    pub(super) nodes: HashMap<Arc<str>, Arc<CachedNode>>,
}

impl SplitCache {
    pub(super) fn valid_node(&self, pkg_id: &str, epochs: SplitEpochs) -> Option<Arc<CachedNode>> {
        self.nodes
            .get(pkg_id)
            .filter(|node| node.summary.is_valid(epochs, self.alias_epoch))
            .map(Arc::clone)
    }
}

#[derive(Debug, Default, Clone)]
pub(super) struct NodeSplitDesc {
    pub(super) always_mismatch: bool,
    pub(super) must_be_present: AliasMask,
    pub(super) must_be_absent: AliasMask,
}

impl NodeSplitDesc {
    pub(super) fn may_change(&self) -> bool {
        self.always_mismatch
            || !self.must_be_present.is_empty()
            || !self.must_be_absent.is_empty()
    }

    pub(super) fn changes_split(&self, scope_mask: &AliasMask) -> bool {
        self.always_mismatch
            || self.must_be_present.has_bits_not_in(scope_mask)
            || self.must_be_absent.intersects(scope_mask)
    }
}

#[derive(Debug, Default, Clone)]
pub(super) struct SubtreeSummary {
    pub(super) any_always_mismatch: bool,
    pub(super) union_must_be_present: AliasMask,
    pub(super) union_must_be_absent: AliasMask,
    pub(super) internal_aliases: AliasMask,
    pub(super) epochs: SplitEpochs,
    pub(super) is_complete: bool,
    pub(super) alias_epoch: u64,
}

impl SubtreeSummary {
    pub(super) fn may_change(&self) -> bool {
        self.any_always_mismatch
            || !self.union_must_be_present.is_empty()
            || !self.union_must_be_absent.is_empty()
    }

    pub(super) fn is_valid(&self, cur: SplitEpochs, alias_epoch: u64) -> bool {
        self.alias_epoch == alias_epoch
            && self.epochs.mutation == cur.mutation
            && (self.is_complete || self.epochs.insertion == cur.insertion)
    }

    pub(super) fn definitely_safe(&self, root_scope_mask: &AliasMask) -> bool {
        !self.any_always_mismatch
            && !self.union_must_be_present.has_bits_not_in(root_scope_mask)
            && !self.union_must_be_absent.intersects(root_scope_mask)
            && !self.union_must_be_absent.intersects(&self.internal_aliases)
    }

    pub(super) fn fold_node_desc(&mut self, desc: &NodeSplitDesc) {
        self.any_always_mismatch |= desc.always_mismatch;
        self.union_must_be_present.or_assign(&desc.must_be_present);
        self.union_must_be_absent.or_assign(&desc.must_be_absent);
    }

    pub(super) fn fold_summary(&mut self, child: &Self) {
        self.any_always_mismatch |= child.any_always_mismatch;
        self.union_must_be_present.or_assign(&child.union_must_be_present);
        self.union_must_be_absent.or_assign(&child.union_must_be_absent);
        self.internal_aliases.or_assign(&child.internal_aliases);
    }
}

pub(super) struct CachedNode {
    pub(super) desc: NodeSplitDesc,
    pub(super) own_edge_aliases: AliasMask,
    pub(super) summary: SubtreeSummary,
    pub(super) edges: Option<Arc<Vec<ChildEdge>>>,
}

pub(super) struct SubtreeEvalInput {
    pub(super) root_node: Arc<CachedNode>,
    pub(super) root_scope_mask: AliasMask,
    pub(super) alias_epoch: u64,
    pub(super) fallback_nodes: Option<HashMap<Arc<str>, Arc<CachedNode>>>,
}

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
            let root_scope_mask = root_scope_mask_for(children_scope, &cache.aliases, &root_node);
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

fn materialize_cached_subtree(
    ctx: &TreeCtx,
    pkg_id: &str,
    children_scope: &ParentPkgAliases,
    nodes: &[RawSubgraphNode],
    meta: SubtreeBuildMeta,
) -> SubtreeEvalInput {
    let auto_install_peers = ctx.workspace.policy.auto_install_peers;
    let mut cache = ctx.workspace.children.split_cache.lock_cache();
    if meta.cacheable
        && let Some(root_node) = cache.valid_node(pkg_id, meta.epochs)
    {
        let root_scope_mask = root_scope_mask_for(children_scope, &cache.aliases, &root_node);
        return SubtreeEvalInput {
            root_node,
            root_scope_mask,
            alias_epoch: cache.alias_epoch,
            fallback_nodes: None,
        };
    }
    let built = build_cached_nodes(&mut cache, nodes, auto_install_peers, meta);
    let root_node = Arc::clone(&built[0]);
    let root_scope_mask = root_scope_mask_for(children_scope, &cache.aliases, &root_node);
    let alias_epoch = cache.alias_epoch;
    let fallback_nodes = store_or_fallback(&mut cache, nodes, built, meta.cacheable);
    SubtreeEvalInput { root_node, root_scope_mask, alias_epoch, fallback_nodes }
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

fn build_cached_nodes(
    cache: &mut SplitCache,
    nodes: &[RawSubgraphNode],
    auto_install_peers: bool,
    meta: SubtreeBuildMeta,
) -> Vec<Arc<CachedNode>> {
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
    let own_aliases: Vec<AliasMask> = nodes
        .iter()
        .map(|node| edge_alias_mask(node.edges.as_deref().map(Vec::as_slice), &cache.aliases))
        .collect();
    let mut summaries = compute_subtree_summaries(nodes, &descs, &own_aliases);
    for summary in &mut summaries {
        summary.epochs = meta.epochs;
        summary.is_complete = meta.all_complete;
        summary.alias_epoch = cache.alias_epoch;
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
