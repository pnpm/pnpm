use crate::{
    lockfile::{
        Lockfile,
        Scope,
    },
    manifest::Manifest,
    store::Store,
    template::{
        Segment,
        segments,
    },
};
use pnpz_nix_store::StorePath;
use std::{
    borrow::Cow,
    collections::BTreeMap,
    env,
    ffi::OsString,
};

/// The `PATH` a command runs with: the `bin` directory of every package in
/// `system`'s environment, ahead of the caller's own `PATH`.
///
/// The entries are `/nix/store` paths, valid where the store is mounted, and
/// only those `store` actually holds a `bin` directory for.
pub fn search_path(lockfile: &Lockfile, system: &str, store: &Store) -> OsString {
    let package_directories = lockfile
        .environment_paths(system, Scope::Everything)
        .into_iter()
        .filter(|path| {
            store
                .location_of(path)
                .join("bin")
                .is_dir()
        })
        .map(|path| format!("{path}/bin").into());
    let inherited = env::var_os("PATH").unwrap_or_default();
    let directories: Vec<OsString> = package_directories
        .chain(env::split_paths(&inherited).map(Into::into))
        .collect();
    env::join_paths(directories).expect("store paths and inherited PATH entries hold no separator")
}

/// The variables `manifest` sets where the packages of `scope` are installed
/// for `system`, with each placeholder replaced by its package's store path.
///
/// A variable that names a package outside that set is left out: it applies
/// only where every package it names is installed.
#[must_use]
pub fn variables(
    manifest: &Manifest,
    lockfile: &Lockfile,
    system: &str,
    scope: Scope,
) -> Vec<(String, String)> {
    let installed: BTreeMap<&str, &StorePath> = lockfile
        .packages_for(system, scope)
        .filter_map(|(name, _, locked)| Some((name, locked.primary_output()?)))
        .collect();
    manifest
        .env()
        .iter()
        .filter_map(|(variable, template)| {
            Some((variable.clone(), rendered(template, &installed)?))
        })
        .collect()
}

/// `template` with its placeholders replaced, or `None` when it names a
/// package that `installed` lacks.
fn rendered(template: &str, installed: &BTreeMap<&str, &StorePath>) -> Option<String> {
    segments(template)
        .expect("values are validated when the manifest loads")
        .into_iter()
        .map(|segment| match segment {
            Segment::Text(text) => Some(Cow::Borrowed(text)),
            Segment::Package(name) => installed
                .get(name)
                .map(ToString::to_string)
                .map(Cow::Owned),
        })
        .collect()
}

/// The packages of `system` and `scope` with their versions, for display.
#[must_use]
pub fn describe(lockfile: &Lockfile, system: &str, scope: Scope) -> Vec<String> {
    lockfile
        .packages_for(system, scope)
        .map(|(name, package, _)| format!("{name} {}", package.version))
        .collect()
}

#[cfg(test)]
mod tests;
