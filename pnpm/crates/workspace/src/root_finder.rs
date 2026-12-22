//! Locate the workspace root directory (the dir containing
//! `pnpm-workspace.yaml`).
//!
//! Pacquet does not yet realpath the start dir (used for
//! case-insensitive filesystems on Windows / macOS). Tracked as a known
//! divergence, typical workspace installs on those platforms still
//! resolve correctly because the upward walk operates on canonical path
//! components. Revisit if a regression turns up.

use crate::{
    FindWorkspaceProjectsError,
    ReadWorkspaceManifestError,
    api::EnvVarOs,
    manifest::{
        WORKSPACE_MANIFEST_FILENAME,
        read_workspace_manifest,
    },
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_env_replace::pick_spelling;
use std::{
    ffi::OsString,
    path::{
        Path,
        PathBuf,
    },
};

/// Misnamed `pnpm-workspace.yaml` variants that are rejected rather
/// than silently treated as "no workspace manifest".
pub(crate) const INVALID_WORKSPACE_MANIFEST_FILENAMES: &[&str] = &[
    "pnpm-workspaces.yaml",
    "pnpm-workspaces.yml",
    "pnpm-workspace.yml",
    ".pnpm-workspace.yaml",
    ".pnpm-workspace.yml",
    ".pnpm-workspaces.yaml",
    ".pnpm-workspaces.yml",
];

/// Env vars that override the upward walk: the `pnpm_config_` spellings,
/// then the `npm_config_` ones, which stay accepted as a fallback.
pub const WORKSPACE_DIR_ENV_VARS: [[&str; 2]; 2] = [
    ["pnpm_config_workspace_dir", "PNPM_CONFIG_WORKSPACE_DIR"],
    ["npm_config_workspace_dir", "NPM_CONFIG_WORKSPACE_DIR"],
];

/// Raised when an ancestor contains a misnamed workspace manifest
/// before any `pnpm-workspace.yaml`. Carries pnpm's
/// `BAD_WORKSPACE_MANIFEST_NAME` error code.
#[derive(Debug, Display, Error, Diagnostic)]
#[display(
    "The workspace manifest file should be named \"pnpm-workspace.yaml\". File found: {}",
    path.display()
)]
#[diagnostic(code(ERR_PNPM_BAD_WORKSPACE_MANIFEST_NAME))]
pub struct BadWorkspaceManifestNameError {
    pub path: PathBuf,
}

/// Error type of [`find_workspace_dir`].
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum FindWorkspaceDirError {
    #[diagnostic(transparent)]
    BadName(#[error(source)] BadWorkspaceManifestNameError),

    #[diagnostic(transparent)]
    ReadManifest(#[error(source)] ReadWorkspaceManifestError),

    #[diagnostic(transparent)]
    FindProjects(#[error(source)] FindWorkspaceProjectsError),
}

/// Resolve the workspace directory for the given `cwd`.
///
/// The env-var override is read through [`find_workspace_dir_from_env`]
/// so tests can opt out of process-global state.
pub fn find_workspace_dir(cwd: &Path) -> Result<Option<PathBuf>, FindWorkspaceDirError> {
    if let Some(dir) = find_workspace_dir_from_env() {
        return Ok(Some(dir));
    }
    let Some(workspace_dir) = find_workspace_dir_by_walk(cwd)? else {
        return Ok(None);
    };
    Ok(belongs_to_workspace(&workspace_dir, cwd)?.then_some(workspace_dir))
}

/// [`crate::projects::belongs_to_workspace`], with `packages:` read from the
/// workspace manifest the walk just found, and only when the answer turns on
/// it, since every command run inside a workspace passes through here.
fn belongs_to_workspace(workspace_dir: &Path, dir: &Path) -> Result<bool, FindWorkspaceDirError> {
    if !crate::projects::needs_package_patterns(workspace_dir, dir) {
        return Ok(true);
    }
    let manifest =
        read_workspace_manifest(workspace_dir).map_err(FindWorkspaceDirError::ReadManifest)?;
    crate::projects::belongs_to_workspace(
        workspace_dir,
        dir,
        manifest.as_ref().and_then(|manifest| manifest.packages.as_deref()),
    )
    .map_err(FindWorkspaceDirError::FindProjects)
}

/// The workspace dir the environment names, if any. Exposed separately
/// so callers can record where the workspace dir came from for
/// debugging and so tests can avoid the upward walk.
///
#[must_use]
pub fn find_workspace_dir_from_env() -> Option<PathBuf> {
    find_workspace_dir_from_env_with::<crate::api::Host>()
}

/// Variant of [`find_workspace_dir_from_env`] generic over an
/// [`EnvVarOs`] capability seam instead of the process [`Host`].
///
/// Exposed for tests: `std::env::set_var` has documented undefined
/// behavior when other threads access the process environment
/// concurrently, and Rust's default test runner is multi-threaded.
/// Routing the env lookup through this trait lets a test exercise
/// the "empty value falls through" branch without touching the
/// process-wide env at all. Production turbofishes [`Host`].
///
/// [`Host`]: crate::api::Host
pub(crate) fn find_workspace_dir_from_env_with<Sys>() -> Option<PathBuf>
where
    Sys: EnvVarOs,
{
    workspace_dir_from_env(Sys::var_os, || Sys::vars_os().into_iter().map(|(name, _)| name))
}

/// The workspace dir that [`WORKSPACE_DIR_ENV_VARS`] name, if any.
///
/// `var_os` reads one variable, and `env_names` lists the variable names in
/// environment order. [`pick_spelling`] chooses between the two spellings
/// of a pair. An empty value is treated as unset, so the next pair is tried
/// and, failing all, the upward walk takes over.
pub fn workspace_dir_from_env<EnvNames>(
    var_os: impl Fn(&str) -> Option<OsString>,
    env_names: impl Fn() -> EnvNames,
) -> Option<PathBuf>
where
    EnvNames: IntoIterator<Item = OsString>,
{
    WORKSPACE_DIR_ENV_VARS
        .into_iter()
        .find_map(|spellings| {
            let values = spellings.map(|name| var_os(name).filter(|value| !value.is_empty()));
            pick_spelling(spellings, values, &env_names).map(|(_, value)| PathBuf::from(value))
        })
}

fn find_workspace_dir_by_walk(cwd: &Path) -> Result<Option<PathBuf>, FindWorkspaceDirError> {
    for dir in cwd.ancestors() {
        let correct = dir.join(WORKSPACE_MANIFEST_FILENAME);
        if correct.is_file() {
            return Ok(Some(dir.to_path_buf()));
        }

        // At every ancestor, the correct filename and each misnamed
        // variant are inspected in one shot (the same approach as
        // [`findUp`]). The first hit at a given level wins, but a
        // misnamed hit raises rather than being silently treated as
        // "no workspace". Check the variants only after confirming the
        // correct file isn't here; otherwise a project with
        // `pnpm-workspace.yaml` alongside an accidental `.yml` copy
        // would error instead of working.
        //
        // [`findUp`]: <https://github.com/sindresorhus/find-up>
        for bad in INVALID_WORKSPACE_MANIFEST_FILENAMES {
            let candidate = dir.join(bad);
            if candidate.is_file() {
                return Err(FindWorkspaceDirError::BadName(BadWorkspaceManifestNameError {
                    path: candidate,
                }));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
