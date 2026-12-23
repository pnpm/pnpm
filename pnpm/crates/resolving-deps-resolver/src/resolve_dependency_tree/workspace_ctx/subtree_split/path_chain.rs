use super::super::ChildrenOwner;
use crate::resolved_tree::AncestorPkgIds;
use rustc_hash::FxHashSet as HashSet;
use std::{
    cmp::Ordering,
    sync::Arc,
};

pub(super) struct PathNode {
    pub(super) parent: Option<usize>,
    pub(super) pkg_id: Arc<str>,
}

pub(super) struct AncestorGuard<'path> {
    prefix: &'path AncestorPkgIds,
    prefix_set: Option<HashSet<&'path str>>,
    pub(super) arena: Vec<PathNode>,
}

impl<'path> AncestorGuard<'path> {
    pub(super) fn new(prefix: &'path AncestorPkgIds, root_id: Arc<str>) -> Self {
        let prefix_set = (prefix.len() > 8).then(|| prefix.iter().map(|id| &**id).collect());
        Self { prefix, prefix_set, arena: vec![PathNode { parent: None, pkg_id: root_id }] }
    }

    pub(super) fn contains(&self, path_idx: usize, target: &str) -> bool {
        let in_prefix = match &self.prefix_set {
            Some(set) => set.contains(target),
            None => self.prefix
                .iter()
                .any(|id| &**id == target),
        };
        if in_prefix {
            return true;
        }
        let mut cursor = Some(path_idx);
        while let Some(idx) = cursor {
            let node = &self.arena[idx];
            if &*node.pkg_id == target {
                return true;
            }
            cursor = node.parent;
        }
        false
    }

    pub(super) fn push(&mut self, parent_idx: usize, pkg_id: Arc<str>) -> usize {
        let idx = self.arena.len();
        self.arena.push(PathNode { parent: Some(parent_idx), pkg_id });
        idx
    }
}

pub(super) fn cmp_same_depth_paths(
    arena: &[PathNode],
    mut left_idx: usize,
    mut right_idx: usize,
) -> Ordering {
    let mut diff = Ordering::Equal;
    while left_idx != right_idx {
        let left = &arena[left_idx];
        let right = &arena[right_idx];
        let ord = left.pkg_id.cmp(&right.pkg_id);
        if ord != Ordering::Equal {
            diff = ord;
        }
        match (left.parent, right.parent) {
            (Some(next_left), Some(next_right)) => {
                left_idx = next_left;
                right_idx = next_right;
            }
            _ => break,
        }
    }
    diff
}

pub(super) fn owner_wins_or_ties(
    owner: &ChildrenOwner,
    cand_depth: i32,
    arena: &[PathNode],
    cand_path_idx: usize,
    existing: &ChildrenOwner,
    scratch_suffix: &mut Vec<usize>,
) -> bool {
    if owner.update_active != existing.update_active {
        return owner.update_active;
    }
    match (cand_depth, owner.importer_order).cmp(&(existing.depth, existing.importer_order)) {
        Ordering::Less => return true,
        Ordering::Greater => return false,
        Ordering::Equal => {}
    }
    match cmp_full_path(
        arena,
        &owner.parent_path,
        cand_path_idx,
        &existing.parent_path,
        scratch_suffix,
    ) {
        Ordering::Less => true,
        Ordering::Greater => false,
        Ordering::Equal => owner.importer_id == existing.importer_id,
    }
}

fn cmp_full_path(
    arena: &[PathNode],
    prefix: &AncestorPkgIds,
    cand_path_idx: usize,
    existing_path: &AncestorPkgIds,
    scratch_suffix: &mut Vec<usize>,
) -> Ordering {
    scratch_suffix.clear();
    let mut cursor = Some(cand_path_idx);
    while let Some(idx) = cursor {
        scratch_suffix.push(idx);
        cursor = arena[idx].parent;
    }
    prefix
        .iter()
        .chain(
            scratch_suffix
                .iter()
                .rev()
                .map(|&idx| &arena[idx].pkg_id),
        )
        .cmp(existing_path.iter())
}
