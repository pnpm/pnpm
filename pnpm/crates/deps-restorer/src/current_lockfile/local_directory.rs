//! The current lockfile after `pnpm fetch` skipped local directories. A
//! skipped directory leaves no snapshot behind, but its dependencies are
//! still installed.

use crate::SkippedSnapshots;
use pnpm_lockfile::{
    Lockfile,
    PackageKey,
    PkgName,
    SnapshotDepRef,
    SnapshotEntry,
};
use std::collections::HashMap;

/// Remove every edge from a kept snapshot to a skipped local directory,
/// which has no snapshot to point at.
pub(super) fn drop_edges_to_skipped(
    snapshots: &mut HashMap<PackageKey, SnapshotEntry>,
    skipped: &SkippedSnapshots,
) {
    if !skipped.has_local_directories() {
        return;
    }
    for snapshot in snapshots.values_mut() {
        drop_edges_from(&mut snapshot.dependencies, skipped);
        drop_edges_from(&mut snapshot.optional_dependencies, skipped);
    }
}

fn drop_edges_from(
    edges: &mut Option<HashMap<PkgName, SnapshotDepRef>>,
    skipped: &SkippedSnapshots,
) {
    let Some(map) = edges.as_mut() else { return };
    map.retain(|alias, dep_ref| {
        dep_ref
            .resolve(alias)
            .is_none_or(|key| !skipped.contains_local_directory(&key))
    });
    if map.is_empty() {
        *edges = None;
    }
}

/// Put back the snapshots the selected closure kept. The full closure of a
/// filtered merge walks from the importers again, and cannot reach the
/// dependencies of a skipped local directory, which no importer points at.
pub(super) fn keep_selected_snapshots(
    lockfile: &mut Lockfile,
    selected: Option<HashMap<PackageKey, SnapshotEntry>>,
) {
    let Some(selected) = selected else { return };
    let snapshots = lockfile.snapshots.get_or_insert_default();
    for (key, snapshot) in selected {
        snapshots.entry(key).or_insert(snapshot);
    }
}
