use super::{
    PrunedInstallExclusions,
    WriteWorkspaceCatalogsError,
    derive_workspace_dir,
    record_config_dependency_versions,
    record_lockfile_packages,
};
use pnpm_config::Config;
use pnpm_reporter::{
    Reporter,
    emit_global_warning,
};
use pnpm_workspace_manifest_writer::{
    PrunedExclusions,
    ResolvedPackageVersions,
    UpdateWorkspaceManifestOptions,
    update_workspace_manifest_with_pruned_exclusions,
};
use std::path::Path;

fn prunes_workspace_entries(config: &Config) -> bool {
    config.minimum_release_age_exclude_prune
        || config.prunes_unused_trust_exclusions()
        || config.prunes_unused_permissions()
}

pub(crate) fn checks_workspace_entries(config: &Config) -> bool {
    prunes_workspace_entries(config) || config.trust_exclusions_to_check_for_warnings().is_some()
}

pub(super) fn check_after_install<Sink: Reporter>(
    config: &Config,
    check: impl FnOnce() -> Result<PrunedInstallExclusions, WriteWorkspaceCatalogsError>,
) -> Result<PrunedInstallExclusions, WriteWorkspaceCatalogsError> {
    if prunes_workspace_entries(config) {
        return check();
    }
    if config.trust_exclusions_to_check_for_warnings().is_some()
        && let Err(error) = check()
    {
        warn_check_unavailable::<Sink>(&error);
    }
    Ok(PrunedInstallExclusions::default())
}

pub(super) fn prune_unresolved_entries<Sink: Reporter>(
    config: &Config,
    workspace_dir: &Path,
    mut resolved: ResolvedPackageVersions,
) -> Result<PrunedExclusions, WriteWorkspaceCatalogsError> {
    record_config_dependency_versions(config, workspace_dir, &mut resolved)?;
    if let Some(excludes) = config.trust_exclusions_to_check_for_warnings() {
        warn_unused_trust_exclusions::<Sink>(excludes, &resolved);
    }
    if !prunes_workspace_entries(config) {
        return Ok(PrunedExclusions::default());
    }
    update_workspace_manifest_with_pruned_exclusions(
        workspace_dir,
        &UpdateWorkspaceManifestOptions {
            prune_minimum_release_age_excludes: config.minimum_release_age_exclude_prune,
            prune_trust_policy_excludes: config.prunes_unused_trust_exclusions(),
            prune_unused_permissions: config.prunes_unused_permissions(),
            resolved_package_versions: Some(&resolved),
            ..Default::default()
        },
    )
    .map_err(WriteWorkspaceCatalogsError::Write)
}

pub(crate) fn warn_on_repeat_install<Sink: Reporter>(
    config: &Config,
    manifest: &pnpm_package_manifest::PackageManifest,
    wanted: pnpm_lockfile::MaybeLazyLockfile<'_>,
) {
    if config.shares_one_lockfile()
        && let Some(excludes) = config.trust_exclusions_to_check_for_warnings()
    {
        match repeat_install_versions(config, manifest, wanted) {
            Ok(Some(resolved)) => warn_unused_trust_exclusions::<Sink>(excludes, &resolved),
            Ok(None) => {}
            Err(error) => warn_check_unavailable::<Sink>(&error),
        }
    }
}

fn repeat_install_versions(
    config: &Config,
    manifest: &pnpm_package_manifest::PackageManifest,
    wanted: pnpm_lockfile::MaybeLazyLockfile<'_>,
) -> Result<Option<ResolvedPackageVersions>, WriteWorkspaceCatalogsError> {
    let Some(lockfile) = wanted.get().map_err(WriteWorkspaceCatalogsError::LoadLockfile)? else {
        return Ok(None);
    };
    let dir = derive_workspace_dir(config, manifest)?;
    let mut resolved = ResolvedPackageVersions::new();
    record_lockfile_packages(config, config.lockfile_dir_for(&dir), lockfile, &mut resolved)
        .map_err(WriteWorkspaceCatalogsError::ReadLinkedManifest)?;
    record_config_dependency_versions(config, &dir, &mut resolved)?;
    Ok(Some(resolved))
}

fn warn_check_unavailable<Sink: Reporter>(error: &WriteWorkspaceCatalogsError) {
    emit_global_warning::<Sink>(&format!(
        "Could not check for unused trustPolicy exclusions. {}",
        pnpm_network::redact_and_sanitize(&error.to_string()),
    ));
}

fn warn_unused_trust_exclusions<Sink: Reporter>(
    excludes: &[String],
    resolved: &ResolvedPackageVersions,
) {
    let unused: Vec<_> =
        pnpm_config::version_policy::unused_package_version_specs(excludes, resolved)
            .map(pnpm_network::redact_and_sanitize)
            .collect();
    if !unused.is_empty() {
        emit_global_warning::<Sink>(&format!(
            "Some or all versions in these trustPolicy exclusions are unused: {}",
            unused.join(", "),
        ));
    }
}
