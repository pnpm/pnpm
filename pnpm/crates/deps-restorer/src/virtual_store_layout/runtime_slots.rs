//! Global virtual store slots of the runtimes a project-local install
//! links.
//!
//! A runtime is the same archive in every project that pins it, so a
//! project-local install still places it under the global virtual store
//! and every project shares one copy.

use super::{
    BuildGating,
    GvsHasher,
};
use pnpm_deps_path::is_runtime_dep_path;
use pnpm_graph_hasher::join_global_virtual_store_path;
use pnpm_lockfile::{
    PackageKey,
    PackageMetadata,
    PlatformSelector,
    SnapshotEntry,
};
use std::{
    collections::HashMap,
    path::{
        Path,
        PathBuf,
    },
};

/// The global virtual store slot of each runtime snapshot of a
/// project-local install.
pub(super) struct RuntimeSlots {
    global_virtual_store_dir: PathBuf,
    suffixes: HashMap<PackageKey, String>,
}

/// The lockfile inputs [`RuntimeSlots::of`] hashes.
pub(super) struct HashInputs<'h> {
    pub(super) snapshots: &'h HashMap<PackageKey, SnapshotEntry>,
    pub(super) packages: Option<&'h HashMap<PackageKey, PackageMetadata>>,
    pub(super) engine: Option<&'h str>,
    pub(super) gating: BuildGating<'h>,
    pub(super) lockfile_dir: Option<&'h Path>,
    pub(super) platform: &'h PlatformSelector,
}

impl RuntimeSlots {
    /// The slots hash over the whole lockfile graph, as a global virtual
    /// store install hashes them.
    pub(super) fn of(global_virtual_store_dir: &Path, inputs: Option<HashInputs<'_>>) -> Self {
        let suffixes = inputs.map(hash_runtime_slots).unwrap_or_default();
        RuntimeSlots { global_virtual_store_dir: global_virtual_store_dir.to_path_buf(), suffixes }
    }

    /// The runtime's slot, `None` for a snapshot that is not a runtime.
    pub(super) fn slot_dir(&self, key: &PackageKey) -> Option<PathBuf> {
        let suffix = self.suffixes.get(key)?;
        Some(join_global_virtual_store_path(self.global_virtual_store_dir.clone(), suffix))
    }

    pub(super) fn contains(&self, key: &PackageKey) -> bool {
        self.suffixes.contains_key(key)
    }

    pub(super) fn global_virtual_store_dir(&self) -> &Path {
        &self.global_virtual_store_dir
    }
}

fn hash_runtime_slots(inputs: HashInputs<'_>) -> HashMap<PackageKey, String> {
    let runtimes: HashMap<PackageKey, SnapshotEntry> = inputs.snapshots
        .iter()
        .filter(|(key, _)| is_runtime_dep_path(&key.to_string()))
        .map(|(key, snapshot)| (key.clone(), snapshot.clone()))
        .collect();
    if runtimes.is_empty() {
        return HashMap::new();
    }
    GvsHasher::new(
        inputs.snapshots,
        inputs.packages,
        inputs.engine,
        inputs.gating,
        inputs.lockfile_dir,
        inputs.platform,
    )
    .suffixes(&runtimes)
}
