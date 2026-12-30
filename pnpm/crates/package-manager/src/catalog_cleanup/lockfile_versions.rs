//! The package versions the lockfiles on disk record.

use super::{
    WriteWorkspaceCatalogsError,
    checks_workspace_entries,
};
use pnpm_config::Config;
use pnpm_lockfile::{
    EnvLockfile,
    Lockfile,
    PackageKey,
    prune_env_lockfile,
    retain_config_dependencies,
};
use pnpm_workspace_manifest_writer::ResolvedPackageVersions;
use std::path::Path;

pub(super) fn project_lockfile_versions<'a>(
    config: &Config,
    workspace_dir: &Path,
    project_dirs: impl IntoIterator<Item = &'a Path>,
    mut on_lockfile: impl FnMut(&Path, &Lockfile, String) -> Result<(), WriteWorkspaceCatalogsError>,
) -> Result<Option<ResolvedPackageVersions>, WriteWorkspaceCatalogsError> {
    let mut resolved = ResolvedPackageVersions::new();
    for project_dir in project_dirs {
        let root = config.lockfile_dir_for(project_dir);
        // The lockfile the install wrote: the branch lockfile when one is
        // configured and not merged.
        let installed =
            Lockfile::load_wanted_with_digest(&root.join(config.wanted_lockfile_name()));
        let Some((lockfile, digest)) =
            installed.map_err(WriteWorkspaceCatalogsError::LoadLockfile)?
        else {
            return Ok(None);
        };
        on_lockfile(root, &lockfile, digest)?;
        record_lockfile_packages(&lockfile, &mut resolved);
    }
    record_config_dependency_versions(config, workspace_dir, &mut resolved)?;
    Ok(Some(resolved))
}

pub(super) fn record_config_dependency_versions(
    config: &Config,
    workspace_dir: &Path,
    resolved: &mut ResolvedPackageVersions,
) -> Result<(), WriteWorkspaceCatalogsError> {
    if checks_workspace_entries(config)
        && let Some(env) = config_dependency_lockfile(config, workspace_dir)?
    {
        record_resolved_package_versions(env.snapshots.keys(), resolved);
    }
    Ok(())
}

/// The env lockfile, reduced to what the declared config dependencies and the
/// package manager reach.
pub(super) fn config_dependency_lockfile(
    config: &Config,
    workspace_dir: &Path,
) -> Result<Option<EnvLockfile>, WriteWorkspaceCatalogsError> {
    let Some(mut env) = EnvLockfile::read(config.root_project_manifest_dir(workspace_dir))
        .map_err(WriteWorkspaceCatalogsError::LoadLockfile)?
    else {
        return Ok(None);
    };
    retain_config_dependencies(&mut env, |name| {
        config.config_dependencies
            .as_ref()
            .is_some_and(|dependencies| dependencies.contains_key(name))
    });
    prune_env_lockfile(&mut env);
    Ok(Some(env))
}

pub(super) fn record_lockfile_packages(
    lockfile: &Lockfile,
    resolved: &mut ResolvedPackageVersions,
) {
    record_resolved_package_versions(
        lockfile.snapshots.iter().flat_map(|snapshots| snapshots.keys()),
        resolved,
    );
}

/// Adds each snapshot key to `resolved` with its resolved version.
/// A registry-qualified slot (`<name>@<registryName>:<version>`)
/// registers the version after the prefix. `PkgVerPeer::version_semver`
/// treats it as opaque for reuse/preference paths, but here the version
/// within the named registry is exactly what a versioned exclude entry
/// names. Packages resolved from a non-semver source (git, tarball,
/// `file:`) register only their name: their presence can still be
/// confirmed (a bare-name exclude entry survives), but no exact version
/// can (a versioned entry is pruned). A `crate:` tool also registers its
/// version under `crate:<name>`, the name its exclude entries use.
pub(super) fn record_resolved_package_versions<'a>(
    keys: impl IntoIterator<Item = &'a PackageKey>,
    resolved: &mut ResolvedPackageVersions,
) {
    for key in keys {
        if let Some(version) = key.suffix.crate_version() {
            resolved
                .entry(format!("crate:{}", key.name))
                .or_default()
                .insert(version.to_string());
        }
        let versions = resolved.entry(key.name.to_string()).or_default();
        versions.extend(recorded_version(key));
    }
}

pub(super) fn recorded_version(key: &PackageKey) -> Option<String> {
    key.suffix
        .version_semver()
        .or_else(|| key.suffix.registry_qualified().map(|(_, version)| version))
        .map(ToString::to_string)
}
