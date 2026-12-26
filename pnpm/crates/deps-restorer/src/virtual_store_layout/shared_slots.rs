//! Global virtual store slots of the runtimes and tools a project-local
//! install links.
//!
//! A runtime is the same archive in every project that pins it, and a
//! tool only runs its own dependencies, so a project-local install still
//! places them under the global virtual store and every project shares one
//! copy.

use super::{
    BuildGating,
    graph_hash::GvsHasher,
};
use crate::{
    AllowBuildPolicy,
    SideEffectsCacheKey,
};
use pnpm_config::Config;
use pnpm_deps_path::is_runtime_dep_path;
use pnpm_graph_hasher::join_global_virtual_store_path;
use pnpm_lockfile::{
    PackageKey,
    PackageMetadata,
    PlatformSelector,
    ProjectSnapshot,
    SnapshotEntry,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// Whether a project-local install under `config` places the snapshot in
/// the global virtual store: a runtime, unless the store is frozen, which
/// an install must not write, or a patch makes the runtime the project's
/// own.
#[must_use]
pub fn runtime_in_global_virtual_store(config: &Config, key: &PackageKey) -> bool {
    !config.enable_global_virtual_store
        && !config.frozen_store
        && is_runtime_dep_path(&key.to_string())
        && !crate::snapshot_has_patch(key)
}

/// The snapshots of `graph` that a project-local install under `config`
/// places in the global virtual store: the runtimes
/// [`runtime_in_global_virtual_store`] selects, and every snapshot a tool
/// depends on. [`crate::VirtualStoreLayout::is_global_slot`] gives the
/// same answer from a built layout.
#[must_use]
pub fn snapshots_in_global_virtual_store(
    config: &Config,
    graph: crate::LockfileGraph<'_>,
) -> HashSet<PackageKey> {
    let Some(snapshots) = graph.snapshots else { return HashSet::new() };
    let tools = graph.importers
        .map(|importers| tools::tool_snapshots(config, snapshots, importers))
        .unwrap_or_default();
    snapshots
        .keys()
        .filter(|key| runtime_in_global_virtual_store(config, key))
        .chain(tools.keys())
        .cloned()
        .collect()
}

/// The global virtual store slot of each runtime snapshot and each snapshot
/// of a tool of a project-local install.
pub(super) struct SharedSlots {
    global_virtual_store_dir: PathBuf,
    suffixes: HashMap<PackageKey, String>,
    /// Every snapshot a tool depends on, including those `frozenStore` or
    /// `symlink: false` keeps in the project, so an earlier install may
    /// have placed them elsewhere.
    tool_snapshots: HashSet<PackageKey>,
}

/// The lockfile inputs [`SharedSlots::of`] hashes.
pub(super) struct HashInputs<'h> {
    pub(super) snapshots: &'h HashMap<PackageKey, SnapshotEntry>,
    pub(super) packages: Option<&'h HashMap<PackageKey, PackageMetadata>>,
    /// The importers whose [tools](ProjectSnapshot::tools) are shared.
    /// `None` shares the runtimes alone.
    pub(super) importers: Option<&'h HashMap<String, ProjectSnapshot>>,
    pub(super) lockfile_dir: Option<&'h Path>,
    pub(super) platform: &'h PlatformSelector,
}

impl SharedSlots {
    /// The slots of the runtimes [`runtime_in_global_virtual_store`]
    /// selects, and of every snapshot a tool depends on.
    ///
    /// A runtime is never built, so its slot is hashed as a global virtual
    /// store install hashes a package no build reaches: without the engine,
    /// whichever caller builds the layout. The slots of a tool are hashed
    /// by [`tools::hash_tool_slots`], which works out the engine itself for
    /// the same reason.
    pub(super) fn of(config: &Config, inputs: Option<&HashInputs<'_>>) -> Self {
        let suffixes = inputs
            .map(|inputs| {
                let mut suffixes = tools::hash_tool_slots(config, inputs);
                suffixes.extend(hash_runtime_slots(config, inputs));
                suffixes
            })
            .unwrap_or_default();
        let tool_snapshots = inputs
            .and_then(|inputs| Some(tools::tool_closure(inputs.snapshots, inputs.importers?)))
            .map(HashMap::into_keys)
            .map(Iterator::collect)
            .unwrap_or_default();
        SharedSlots {
            global_virtual_store_dir: config.global_virtual_store_dir.clone(),
            suffixes,
            tool_snapshots,
        }
    }

    /// Whether the snapshot is a runtime's or a tool's, whose slot an
    /// install may have placed in the global virtual store or in the
    /// project.
    pub(super) fn may_move(&self, key: &PackageKey) -> bool {
        self.contains(key)
            || self.tool_snapshots.contains(key)
            || pnpm_deps_path::is_runtime_dep_path(&key.to_string())
    }

    /// The snapshot's slot, `None` for a snapshot the project keeps.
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

fn hash_runtime_slots(config: &Config, inputs: &HashInputs<'_>) -> HashMap<PackageKey, String> {
    let runtimes: HashMap<PackageKey, SnapshotEntry> = inputs.snapshots
        .iter()
        .filter(|(key, _)| runtime_in_global_virtual_store(config, key))
        .map(|(key, snapshot)| (key.clone(), snapshot.clone()))
        .collect();
    if runtimes.is_empty() {
        return HashMap::new();
    }
    let closure = with_dependencies(&runtimes, inputs.snapshots);
    let no_builds = AllowBuildPolicy::default();
    let cache_key = SideEffectsCacheKey::from_config(config);
    GvsHasher::new(
        &closure,
        inputs.packages,
        None,
        BuildGating { policy: Some(&no_builds), runs_builds: false, cache_key: &cache_key },
        inputs.lockfile_dir,
        inputs.platform,
    )
    .suffixes(&runtimes)
}

/// `roots` and every snapshot they depend on, which is all a slot's hash
/// reads.
pub(super) fn with_dependencies(
    roots: &HashMap<PackageKey, SnapshotEntry>,
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
) -> HashMap<PackageKey, SnapshotEntry> {
    let mut closure = roots.clone();
    let mut pending: Vec<PackageKey> = roots.keys().cloned().collect();
    while let Some(key) = pending.pop() {
        let Some(snapshot) = snapshots.get(&key) else { continue };
        let children = snapshot.dependencies
            .iter()
            .chain(snapshot.optional_dependencies.iter())
            .flatten()
            .filter_map(|(alias, dep_ref)| dep_ref.resolve(alias));
        for child in children {
            if let Some(child_snapshot) = snapshots.get(&child)
                && !closure.contains_key(&child)
            {
                closure.insert(child.clone(), child_snapshot.clone());
                pending.push(child);
            }
        }
    }
    closure
}

mod tools;

#[cfg(test)]
mod tests;
