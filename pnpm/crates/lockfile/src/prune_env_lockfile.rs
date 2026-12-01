//! Drop `packages:` / `snapshots:` entries the env lockfile's
//! importers no longer reference.
//!
//! The env document is smaller than a normal project lockfile, so this
//! walks the snapshot graph directly rather than running a general
//! lockfile pruner over it.

use crate::{
    EnvLockfile,
    PackageKey,
    SnapshotEntry,
};
use std::collections::HashSet;

/// Retain only the `packages:` / `snapshots:` entries reachable from
/// `importers["."]`.
pub fn prune_env_lockfile(env: &mut EnvLockfile) {
    let reachable = reachable_keys(env, direct_keys(env, true));
    env.packages.retain(|key, _| reachable.contains(key));
    env.snapshots.retain(|key, _| reachable.contains(key));
}

/// The packages `packageManagerDependencies` reaches.
#[must_use]
pub fn package_manager_closure(env: &EnvLockfile) -> HashSet<PackageKey> {
    reachable_keys(env, direct_keys(env, false))
}

fn reachable_keys(env: &EnvLockfile, mut pending: Vec<PackageKey>) -> HashSet<PackageKey> {
    let mut reachable: HashSet<PackageKey> = HashSet::new();
    while let Some(key) = pending.pop() {
        if !reachable.insert(key.clone()) {
            continue;
        }
        let Some(snapshot) = env.snapshots.get(&key) else {
            continue;
        };
        pending.extend(snapshot_keys(snapshot));
    }
    reachable
}

/// Retain declared config roots, preserving package-manager dependencies.
/// Returns whether a config root was removed.
pub fn retain_config_dependencies(
    env: &mut EnvLockfile,
    mut is_declared: impl FnMut(&str) -> bool,
) -> bool {
    let importer = env.root_importer_mut();
    let before = importer.config_dependencies.len();
    importer.config_dependencies.retain(|name, _| is_declared(name));
    importer.config_dependencies.len() != before
}

/// The package keys the root importer depends on directly, without its
/// config dependencies unless `with_config_dependencies`. A specifier that
/// does not parse as a key names nothing in `snapshots:`, so it is dropped.
fn direct_keys(env: &EnvLockfile, with_config_dependencies: bool) -> Vec<PackageKey> {
    let Some(importer) = env.importers.get(EnvLockfile::ROOT_IMPORTER_KEY) else {
        return Vec::new();
    };
    importer.config_dependencies
        .iter()
        .filter(|_| with_config_dependencies)
        .chain(importer.package_manager_dependencies.iter().flatten())
        .filter_map(|(name, spec)| format!("{name}@{}", spec.version).parse::<PackageKey>().ok())
        .collect()
}

fn snapshot_keys(snapshot: &SnapshotEntry) -> Vec<PackageKey> {
    [&snapshot.dependencies, &snapshot.optional_dependencies]
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|(subdep_name, dep_ref)| dep_ref.resolve(subdep_name))
        .collect()
}
