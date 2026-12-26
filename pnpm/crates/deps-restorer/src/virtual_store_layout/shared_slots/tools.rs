//! The global virtual store slots of a project-local install's tools.

use super::{
    HashInputs,
    runtime_in_global_virtual_store,
    with_dependencies,
};
use crate::{
    AllowBuildPolicy,
    SideEffectsCacheKey,
    virtual_store_layout::{
        BuildGating,
        graph_hash::GvsHasher,
    },
};
use pnpm_config::Config;
use pnpm_lockfile::{
    PackageKey,
    SnapshotEntry,
};
use std::collections::HashMap;

/// The slot of each of the [`tool_snapshots`] of [`HashInputs::importers`].
///
/// A slot is hashed as a global virtual store install hashes it. The engine
/// is the one [`crate::materialization_plan::lockfile_engine_name`] reads
/// from the lockfile and the host, so every caller that builds the layout
/// finds the same slot. It is read only when `allowBuilds` lets a package
/// of the tools build.
pub(super) fn hash_tool_slots(
    config: &Config,
    inputs: &HashInputs<'_>,
) -> HashMap<PackageKey, String> {
    let Some(importers) = inputs.importers else { return HashMap::new() };
    let closure = tool_snapshots(config, inputs.snapshots, importers);
    if closure.is_empty() {
        return HashMap::new();
    }
    // An invalid `allowBuilds` fails the install before it links anything.
    let policy = AllowBuildPolicy::from_config(config).unwrap_or_default();
    let engine = closure
        .keys()
        .any(|key| {
            policy
                .check(&key.to_string())
                .unwrap_or(false)
        })
        .then(|| crate::materialization_plan::lockfile_engine_name(config, importers))
        .flatten();
    let cache_key = SideEffectsCacheKey::from_config(config);
    GvsHasher::new(
        &closure,
        inputs.packages,
        engine.as_deref(),
        BuildGating::of(config, Some(&policy), &cache_key),
        inputs.lockfile_dir,
        inputs.platform,
    )
    .suffixes(&closure)
}

/// Every snapshot a tool of `importers` depends on, the tool's own
/// included, that a project-local install under `config` places in the
/// global virtual store. None when the store is frozen, which an install
/// must not write, or under `symlink: false`, whose slots hold no links to
/// their dependencies while a shared slot has to. A tool whose tree holds a
/// runtime that [`runtime_in_global_virtual_store`] keeps in the project
/// stays there too, since a shared slot cannot link into one project.
pub(super) fn tool_snapshots(
    config: &Config,
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
    importers: &HashMap<String, pnpm_lockfile::ProjectSnapshot>,
) -> HashMap<PackageKey, SnapshotEntry> {
    if config.enable_global_virtual_store || config.frozen_store || !config.symlink {
        return HashMap::new();
    }
    let roots = tool_roots(snapshots, importers);
    let stays_local = |key: &PackageKey| {
        key.suffix.prefix() == pnpm_lockfile::Prefix::Runtime
            && !runtime_in_global_virtual_store(config, key)
    };
    // Usually no runtime stays in the project, and one walk covers every tool.
    if !snapshots.keys().any(stays_local) {
        return with_dependencies(&roots, snapshots);
    }
    let shared_roots = roots
        .into_iter()
        .filter(|(key, _)| !reaches(key, snapshots, stays_local))
        .collect();
    with_dependencies(&shared_roots, snapshots)
}

/// Whether `root`, or a snapshot it depends on, is one `matches` selects.
fn reaches(
    root: &PackageKey,
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
    matches: impl Fn(&PackageKey) -> bool,
) -> bool {
    let mut pending = vec![root.clone()];
    let mut visited = std::collections::HashSet::new();
    while let Some(key) = pending.pop() {
        if matches(&key) {
            return true;
        }
        let Some(snapshot) = snapshots
            .get(&key)
            .filter(|_| visited.insert(key.clone()))
        else {
            continue;
        };
        pending.extend(
            snapshot.dependencies
                .iter()
                .chain(snapshot.optional_dependencies.iter())
                .flatten()
                .filter_map(|(alias, dep_ref)| dep_ref.resolve(alias)),
        );
    }
    false
}

/// Every snapshot a tool of `importers` depends on, the tool's own
/// included, wherever an install places them.
pub(super) fn tool_closure(
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
    importers: &HashMap<String, pnpm_lockfile::ProjectSnapshot>,
) -> HashMap<PackageKey, SnapshotEntry> {
    with_dependencies(&tool_roots(snapshots, importers), snapshots)
}

/// The snapshot of every tool of `importers` but runtimes, which
/// [`runtime_in_global_virtual_store`] places on its own.
fn tool_roots(
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
    importers: &HashMap<String, pnpm_lockfile::ProjectSnapshot>,
) -> HashMap<PackageKey, SnapshotEntry> {
    importers
        .values()
        .flat_map(pnpm_lockfile::ProjectSnapshot::tools)
        .filter_map(|(alias, spec)| spec.version.resolved_key(alias))
        .filter(|key| key.suffix.prefix() != pnpm_lockfile::Prefix::Runtime)
        .filter_map(|key| {
            snapshots
                .get(&key)
                .map(|snapshot| (key, snapshot.clone()))
        })
        .collect()
}
