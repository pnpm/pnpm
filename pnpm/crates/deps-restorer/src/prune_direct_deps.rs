//! Targeted cleanup for an `included` (dependency-group selection)
//! drift: remove the direct-dependency links a previous install created
//! for groups the current install excludes, leaving everything else in
//! the importer's `node_modules` (the user's own files above all) in
//! place. The non-destructive counterpart of the purge in
//! the package manager's `Install`, mirroring pnpm's `removeDirectDependency` prune.

use crate::{
    SkippedSnapshots,
    safe_join_modules_dir::{
        InvalidDependencyAliasError,
        safe_join_modules_dir,
    },
    symlink_direct_dependencies::{
        direct_dep_names_for_importer,
        validate_importer_id,
    },
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_cmd_shim::{
    Host,
    LinkBinsError,
    get_bins_from_package_manifest,
    read_package_manifest,
    remove_bin,
};
use pnpm_config::Config;
use pnpm_fs::{
    read_symlink_dir,
    remove_dirent,
    remove_symlink_dir,
};
use pnpm_lockfile::Lockfile;
use pnpm_modules_yaml::IncludedDependencies;
use pnpm_package_manifest::DependencyGroup;
use std::{
    collections::HashSet,
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// Error type of [`prune_direct_deps_excluded_by_groups`].
#[derive(Debug, Display, Error, Diagnostic)]
pub enum PruneDirectDepsError {
    /// A direct-dep alias recorded in the current lockfile is not a
    /// valid npm package name. Joining it under `node_modules` could
    /// escape the directory, so the removal is refused, same boundary
    /// `safe_join_modules_dir` enforces on the hoisted restore path.
    #[diagnostic(transparent)]
    InvalidAlias(#[error(source)] InvalidDependencyAliasError),

    #[display(
        "Failed to read {path:?} while removing the bins of an excluded direct dependency: {error}"
    )]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_PRUNE_DIRECT_DEPS_READ_MANIFEST))]
    ReadManifest {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display(
        "Failed to remove the bin shim at {path:?} of an excluded direct dependency: {error}"
    )]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_PRUNE_DIRECT_DEPS_REMOVE_BIN))]
    RemoveBin {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to read {path:?} while pruning direct dependencies: {error}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_PRUNE_DIRECT_DEPS_READ_MODULES_DIR))]
    ReadModulesDir {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to remove the excluded direct dependency at {path:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_PRUNE_DIRECT_DEPS_REMOVE_LINK))]
    RemoveLink {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },
}

/// Remove the direct-dependency links that `old_included` selected but
/// `new_included` does not, for every importer recorded in the current
/// lockfile (`<install_state_dir>/lock.yaml`, what the previous install
/// actually materialized). When `prunable_importer_ids` is set, only links
/// belonging to those importers are eligible for removal; a filtered
/// install leaves every other importer's links untouched because it never
/// re-materialized them.
///
/// Unrelated to [`crate::DirectLinkPolicy::trusted_importer_ids`],
/// which names importers allowed to *skip* ID validation. This set never
/// widens what may be deleted; every removal still passes the same
/// validation and containment checks.
///
/// Runs when `.modules.yaml` records a different `included` set than the
/// current install wants while the layout itself is unchanged: that
/// drift skips the destructive purge, so the links the previous install
/// created for now-excluded groups have to be removed individually,
/// pnpm does the same through its prune's `removeDirectDependency`.
/// Removal is conservative on three axes:
///
/// - Each importer's modules dir must canonicalize to a path inside the
///   workspace root ([`confined_modules_dir`], the purge's containment
///   check), and removals never reach through an intermediate
///   `@scope/` or `.bin/` component that isn't a real directory, a
///   symlinked or junctioned one could redirect the deletions outside
///   the confined dir.
/// - Only symlinks (junctions on Windows) are removed. The isolated
///   linker only ever writes links for direct deps, so a real file or
///   directory under the same name belongs to the user, or to the
///   hoisted linker, whose own orphan diff handles removal.
/// - A dep's bin shims are removed first, resolved from the same
///   sanitized [`get_bins_from_package_manifest`] name set the shim
///   writer uses, so removal touches exactly the files the writer could
///   have created. The relink that follows this cleanup re-creates any
///   shim a still-included dep owns.
///
/// Over-removal is self-healing: anything in the new `included` set is
/// re-linked right after by [`crate::SymlinkDirectDependencies`], so the
/// diff only has to be correct for entries the new install won't touch.
pub fn prune_direct_deps_excluded_by_groups(
    current_lockfile: &Lockfile,
    old_included: IncludedDependencies,
    new_included: IncludedDependencies,
    workspace_root: &Path,
    config: &Config,
    prunable_importer_ids: Option<&HashSet<String>>,
) -> Result<(), PruneDirectDepsError> {
    let old_groups = selected_groups(old_included);
    let new_groups = selected_groups(new_included);
    // The skip filter only narrows what the linker materializes. For
    // removal, a name that was skipped last install has no on-disk
    // entry, so removing it is a no-op, no skip set needed.
    let skipped = SkippedSnapshots::new();
    let modules_dirs = crate::ImporterModulesDirs::from_config(config, workspace_root);

    for (importer_id, snapshot) in &current_lockfile.importers {
        // A malformed importer key is rejected with a typed error by
        // the symlink pass; never *delete* based on one.
        if prunable_importer_ids.is_some_and(|importer_ids| !importer_ids.contains(importer_id))
            || validate_importer_id(importer_id).is_err()
        {
            continue;
        }
        // Operate on the canonicalized path so a symlink swap can't
        // redirect the removals after the check.
        let modules_dir = modules_dirs.of_importer_id(importer_id);
        let Some(modules_dir) = modules_dirs.confined(&modules_dir) else {
            continue;
        };
        prune_importer_links(&modules_dir, snapshot, &old_groups, &new_groups, &skipped)?;
    }
    Ok(())
}

/// Remove the links of every name the old groups declared that the new
/// groups no longer do.
fn prune_importer_links(
    modules_dir: &Path,
    snapshot: &pnpm_lockfile::ProjectSnapshot,
    old_groups: &[DependencyGroup],
    new_groups: &[DependencyGroup],
    skipped: &SkippedSnapshots,
) -> Result<(), PruneDirectDepsError> {
    let new_names: HashSet<String> =
        direct_dep_names_for_importer(snapshot, new_groups.iter().copied(), skipped, false)
            .into_iter()
            .collect();
    for name in direct_dep_names_for_importer(snapshot, old_groups.iter().copied(), skipped, false)
    {
        if new_names.contains(&name) {
            continue;
        }
        remove_direct_dep_link(modules_dir, &name)?;
    }
    Ok(())
}

/// Canonicalize `modules_dir` and require it to stay within
/// `workspace_root`, the same containment check the purge applies
/// before its destructive sweep. Returns the canonical path the
/// removals should operate on, or `None` when there is nothing to
/// prune (the directory doesn't exist) or when the resolution escapes
/// the workspace, never delete through an escape.
pub fn confined_modules_dir(modules_dir: &Path, workspace_root: &Path) -> Option<PathBuf> {
    let modules_canon = std::fs::canonicalize(modules_dir).ok()?;
    let root_canon = std::fs::canonicalize(workspace_root).ok()?;
    if modules_canon.starts_with(&root_canon) {
        Some(modules_canon)
    } else {
        tracing::warn!(
            ?modules_dir,
            "refusing to prune direct dependencies outside the workspace root",
        );
        None
    }
}

/// `true` when `path` is a real directory, not a symlink (nor a
/// junction on Windows, which `FileType::is_dir` reports as a
/// directory). Removals must not reach *through* a redirected
/// intermediate component (`@scope/`, `.bin/`); the containment check
/// above only vouches for the modules dir itself.
/// Whether every directory between `root` and `path` is a real directory,
/// so that an operation on `path` stays under `root`.
pub(crate) fn is_confined(root: &Path, path: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .take_while(|dir| *dir != root)
        .all(is_real_dir)
}

pub(crate) fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type())
        .is_ok_and(|file_type| file_type.is_dir())
        && read_symlink_dir(path).is_err()
}

#[must_use]
pub fn selected_groups(included: IncludedDependencies) -> Vec<DependencyGroup> {
    let mut groups = Vec::with_capacity(3);
    if included.dependencies {
        groups.push(DependencyGroup::Prod);
    }
    if included.dev_dependencies {
        groups.push(DependencyGroup::Dev);
    }
    if included.includes_project_optional_dependencies() {
        groups.push(DependencyGroup::Optional);
    }
    groups
}

/// A direct-dependency link [`remove_direct_dep_link`] removed.
#[derive(Debug)]
pub struct UnlinkedDependency {
    /// The linked package's manifest version, when it has a readable one.
    pub version: Option<String>,
}

/// Removes the `<modules_dir>/<name>` link and the bin shims of its
/// package. `name` is an alias, or a link name as
/// [`crate::direct_dep_link_name`] gives it. Returns `None` when there was
/// no link to remove.
pub fn remove_direct_dep_link(
    modules_dir: &Path,
    name: &str,
) -> Result<Option<UnlinkedDependency>, PruneDirectDepsError> {
    let link = crate::safe_join_direct_dep_link(modules_dir, name)
        .map_err(PruneDirectDepsError::InvalidAlias)?;
    // A scoped alias or a tool's link name joins through `@scope/` or the
    // tools directory; refuse to unlink through one that is not a real
    // directory.
    if !is_confined(modules_dir, &link) {
        return Ok(None);
    }
    // Only a symlink (junction on Windows) can be a direct-dep entry the
    // isolated linker wrote; anything else stays untouched. The probe
    // also covers "not there at all"; nothing to remove.
    if read_symlink_dir(&link).is_err() {
        return Ok(None);
    }
    let version = remove_dep_bins_with_version(modules_dir, &link)?;
    match remove_symlink_dir(&link) {
        Ok(()) => Ok(Some(UnlinkedDependency { version })),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(PruneDirectDepsError::RemoveLink { path: link, error }),
    }
}

/// Remove an extraneous entry (symlink, directory, or file) at
/// `<modules_dir>/<name>` during `pnpm prune`, returning the entry it
/// removed, if any.
pub(crate) fn remove_extraneous_direct_dep(
    modules_dir: &Path,
    name: &str,
) -> Result<Option<UnlinkedDependency>, PruneDirectDepsError> {
    let Ok(pkg_dir) = safe_join_modules_dir(modules_dir, name) else {
        return Ok(None);
    };
    if !is_confined(modules_dir, &pkg_dir) {
        return Ok(None);
    }
    match fs::symlink_metadata(&pkg_dir) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(PruneDirectDepsError::RemoveLink { path: pkg_dir, error }),
    }
    let version = remove_dep_bins_with_version(modules_dir, &pkg_dir)?;
    match remove_dirent(&pkg_dir) {
        Ok(()) => Ok(Some(UnlinkedDependency { version })),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(PruneDirectDepsError::RemoveLink { path: pkg_dir, error }),
    }
}

/// Remove the shims the package at `pkg_dir` declares from
/// `<modules_dir>/.bin`. A missing or unparsable manifest (a dangling
/// link, a broken package) yields no bins to remove.
pub(crate) fn remove_dep_bins(
    modules_dir: &Path,
    pkg_dir: &Path,
) -> Result<(), PruneDirectDepsError> {
    remove_dep_bins_with_version(modules_dir, pkg_dir).map(|_| ())
}

fn remove_dep_bins_with_version(
    modules_dir: &Path,
    pkg_dir: &Path,
) -> Result<Option<String>, PruneDirectDepsError> {
    let manifest = match read_package_manifest::<Host>(pkg_dir) {
        Ok(Some(manifest)) => manifest,
        Err(LinkBinsError::ReadManifest { path, error }) => {
            return Err(PruneDirectDepsError::ReadManifest { path, error });
        }
        Ok(None) | Err(_) => return Ok(None),
    };
    let version = manifest
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    // Shims are deleted with plain `remove_file`, so a `.bin` that is
    // itself a symlink or junction would redirect the deletions
    // outside the confined modules dir, skip shim removal unless
    // `.bin` is a real directory. (Absent `.bin` means no shims.)
    let bins_dir = modules_dir.join(".bin");
    if !is_real_dir(&bins_dir) {
        return Ok(version);
    }
    for command in get_bins_from_package_manifest::<Host>(&manifest, pkg_dir) {
        let shim_path = bins_dir.join(&command.name);
        remove_bin(&shim_path)
            .map_err(|error| PruneDirectDepsError::RemoveBin { path: shim_path, error })?;
    }
    Ok(version)
}

#[cfg(test)]
mod tests;
