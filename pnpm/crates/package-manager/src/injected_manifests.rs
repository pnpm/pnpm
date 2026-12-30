use crate::InstallError;
use pnpm_config::Config;
use pnpm_injected_deps_syncer::InjectedManifests;
use pnpm_package_manifest::PackageManifest;

/// The injected copies of `manifests` to refresh once a command has saved
/// them. The install ran first, so it made the copies from the files before
/// the edit.
///
/// Empty with `lockfile_only`, which leaves `node_modules` alone. Also empty
/// without a shared lockfile: the install then left the copies in other
/// projects with their old dependencies, which the old manifest describes.
pub(crate) fn injected_manifests_before_save<'a>(
    config: &Config,
    lockfile_only: bool,
    manifests: impl IntoIterator<Item = &'a PackageManifest>,
) -> Result<InjectedManifests, InstallError> {
    let Some(lockfile_dir) = config.lockfile_dir
        .as_deref()
        .or(config.workspace_dir.as_deref())
        .filter(|_| !lockfile_only && config.shares_one_lockfile())
    else {
        return Ok(InjectedManifests::default());
    };
    InjectedManifests::before_save(
        lockfile_dir,
        &config.modules_dir,
        manifests.into_iter().map(PackageManifest::path),
    )
    .map_err(InstallError::SyncInjectedDeps)
}

pub(crate) fn refresh_injected_manifests(
    injected_manifests: &InjectedManifests,
) -> Result<(), InstallError> {
    injected_manifests.refresh().map_err(InstallError::SyncInjectedDeps)
}
