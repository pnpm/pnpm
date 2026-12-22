use super::{
    super::super::lock_recoverable,
    alias_mask::{
        AliasMask,
        ShadowableAliasIndex,
    },
};
use crate::resolved_tree::ChildEdge;
use rustc_hash::FxHashMap as HashMap;
use serde_json::Value;
use std::sync::{
    Arc,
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
    pub(super) root_scope_mask: Arc<AliasMask>,
    pub(super) alias_epoch: u64,
    pub(super) fallback_nodes: Option<HashMap<Arc<str>, Arc<CachedNode>>>,
}
