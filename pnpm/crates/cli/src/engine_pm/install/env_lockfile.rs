//! Where the env lockfile that records an engine lives.

use super::package_manager_home;
use crate::engine_pm::{
    channel::PackageManager,
    error::EngineError,
};
use miette::{
    Context,
    IntoDiagnostic,
};
use node_semver::Version;
use pnpm_config::Config;
use pnpm_lockfile::Lockfile;
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};

/// Where an engine's env lockfile lives, the file that pins the bytes of
/// every package the engine is installed from.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum EngineEnvRoot {
    /// Under the pnpm home directory, with a directory for each version, so
    /// that projects with different pins neither wait for each other nor
    /// replace each other's records. It is outside the global packages
    /// directory, whose cleanup removes directories that nothing links to.
    Global,
    /// The directory of the project's `pnpm-lock.yaml`.
    Project(PathBuf),
}

/// The directory [`EngineEnvRoot::Global`] stands for.
pub(super) fn global_engine_env_root(
    config: &Config,
    pm: PackageManager,
    version: &str,
) -> miette::Result<PathBuf> {
    let global_pkg_dir = config.global_pkg_dir.as_ref().ok_or(EngineError::NoGlobalDir)?;
    // A registry chose the version, and a parsed one holds no path separator.
    let version = Version::parse(version)
        .into_diagnostic()
        .wrap_err_with(|| format!("parse the {} version {version:?}", pm.name()))?;
    Ok(package_manager_home(global_pkg_dir)
        .join("package-manager-envs")
        .join(pm.name())
        .join(version.to_string()))
}

/// Remove the record of an engine that could not be installed from it, so
/// that the next run resolves the engine again. No other version replaces the
/// record, so one that a registry served wrong would otherwise fail every run.
/// Best-effort: the caller reports why the install failed.
pub(super) fn forget_global_record(env_root: &Path) {
    let _ = fs::remove_file(env_root.join(Lockfile::FILE_NAME));
}
