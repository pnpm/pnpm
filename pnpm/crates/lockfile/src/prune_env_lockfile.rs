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
    SpecifierAndResolution,
};
use std::collections::HashSet;

/// Retain only the `packages:` / `snapshots:` entries reachable from
/// `importers["."]`.
pub fn prune_env_lockfile(env: &mut EnvLockfile) {
    let roots = env.importers
        .get(EnvLockfile::ROOT_IMPORTER_KEY)
        .into_iter()
        .flat_map(|importer| {
            importer.config_dependencies
                .iter()
                .chain(importer.package_manager_dependencies.iter().flatten())
        });
    let reachable = reachable_keys(env, root_keys(roots));
    env.packages.retain(|key, _| reachable.contains(key));
    env.snapshots.retain(|key, _| reachable.contains(key));
}

/// The packages `packageManagerDependencies` reaches.
#[must_use]
pub fn package_manager_closure(env: &EnvLockfile) -> HashSet<PackageKey> {
    let roots = env.importers
        .get(EnvLockfile::ROOT_IMPORTER_KEY)
        .and_then(|importer| importer.package_manager_dependencies.as_ref())
        .into_iter()
        .flatten();
    reachable_keys(env, root_keys(roots))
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

/// The package keys of `roots`. A specifier that does not parse as a key
/// names nothing in `snapshots:`, so it is dropped.
fn root_keys<'a>(
    roots: impl Iterator<Item = (&'a String, &'a SpecifierAndResolution)>,
) -> Vec<PackageKey> {
    roots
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
