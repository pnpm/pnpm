use super::{
    PrunedInstallExclusions,
    WriteWorkspaceCatalogsError,
    derive_workspace_dir,
    lockfile_versions::{
        project_lockfile_versions,
        record_config_dependency_versions,
        record_lockfile_packages,
    },
    project_lockfile_dirs,
};
use pnpm_config::Config;
use pnpm_package_manifest::DependencyGroup;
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

#[derive(Debug)]
pub(crate) struct PruneVersions {
    pub(crate) including_workspace: ResolvedPackageVersions,
    trust: Option<ResolvedPackageVersions>,
}

impl PruneVersions {
    pub(crate) fn new(
        config: &Config,
        mut resolved: ResolvedPackageVersions,
        workspace_names: &[String],
    ) -> Self {
        let keep_workspace =
            config.minimum_release_age_exclude_prune || config.prunes_unused_permissions();
        let separate_trust = keep_workspace
            && config.prunes_unused_trust_exclusions()
            && workspace_names
                .iter()
                .any(|name| !resolved.contains_key(name));
        let trust = separate_trust.then(|| resolved.clone());
        if keep_workspace {
            for name in workspace_names {
                resolved.entry(name.clone()).or_default();
            }
        }
        Self { including_workspace: resolved, trust }
    }

    pub(crate) fn trust(&self) -> &ResolvedPackageVersions {
        self.trust.as_ref().unwrap_or(&self.including_workspace)
    }
}

/// Linked packages have no snapshot. Permissions can refer to their alias or manifest name.
pub(super) fn record_linked_names(
    config: &Config,
    lockfile_dir: &Path,
    lockfile: &pnpm_lockfile::Lockfile,
    names: &mut Vec<String>,
) -> Result<(), WriteWorkspaceCatalogsError> {
    if !config.prunes_unused_permissions() {
        return Ok(());
    }
    for (importer_id, importer) in &lockfile.importers {
        let linked = importer.dependencies_by_groups([
            DependencyGroup::Prod,
            DependencyGroup::Dev,
            DependencyGroup::Optional,
        ]);
        for (alias, spec) in linked {
            let Some(target) = spec.version.as_link_target() else { continue };
            names.push(alias.to_string());
            let target_dir = lockfile_dir.join(importer_id).join(target);
            let name = pnpm_package_manifest::safe_read_project_manifest_from_dir(&target_dir)
                .map_err(WriteWorkspaceCatalogsError::ReadLinkedManifest)?
                .and_then(|manifest| {
                    manifest
                        .get("name")?
                        .as_str()
                        .map(ToString::to_string)
                });
            if let Some(name) = name {
                names.push(name);
            }
        }
    }
    Ok(())
}

fn prunes_workspace_entries(config: &Config) -> bool {
    config.minimum_release_age_exclude_prune
        || config.prunes_unused_trust_exclusions()
        || config.prunes_unused_permissions()
}

pub(crate) fn checks_workspace_entries(config: &Config) -> bool {
    prunes_workspace_entries(config) || config.trust_exclusions_to_check_for_warnings().is_some()
}

pub(super) async fn check_after_install<Sink: Reporter>(
    config: &Config,
    check: impl Future<Output = Result<PrunedInstallExclusions, WriteWorkspaceCatalogsError>>,
) -> Result<PrunedInstallExclusions, WriteWorkspaceCatalogsError> {
    if prunes_workspace_entries(config) {
        return check.await;
    }
    if config.trust_exclusions_to_check_for_warnings().is_some()
        && let Err(error) = check.await
    {
        emit_global_warning::<Sink>(&check_unavailable(&error));
    }
    Ok(PrunedInstallExclusions::default())
}

/// What the lockfiles prove about the versions they record.
pub(super) struct LockedVersions {
    pub(super) resolved: ResolvedPackageVersions,
    /// The versions `minimumReleaseAge` accepts without an exclusion.
    pub(super) mature: ResolvedPackageVersions,
}

pub(super) fn prune_unresolved_entries<Sink: Reporter>(
    config: &Config,
    workspace_dir: &Path,
    locked: LockedVersions,
    workspace_package_names: &[String],
) -> Result<(PrunedExclusions, ResolvedPackageVersions), WriteWorkspaceCatalogsError> {
    let LockedVersions { resolved, mature } = locked;
    if let Some(excludes) = config.trust_exclusions_to_check_for_warnings()
        && let Some(message) = unused_trust_warning(excludes, &resolved)
    {
        emit_global_warning::<Sink>(&message);
    }
    if !prunes_workspace_entries(config) {
        return Ok(Default::default());
    }
    let versions = PruneVersions::new(config, resolved, workspace_package_names);
    let still_excluded = without_versions(&versions.including_workspace, &mature);
    let error = match write_pruned_entries(config, workspace_dir, &versions, &still_excluded) {
        Ok(pruned) => return Ok((pruned, mature)),
        Err(error) if mature.is_empty() => return Err(error),
        Err(error) => error,
    };
    // The date alone must not make an install fail.
    let pruned =
        write_pruned_entries(config, workspace_dir, &versions, &versions.including_workspace)?;
    emit_global_warning::<Sink>(&format!(
        "Could not remove the minimumReleaseAge exclusions that are no longer needed. {}",
        pnpm_network::redact_and_sanitize(&error.to_string()),
    ));
    Ok((pruned, ResolvedPackageVersions::new()))
}

fn without_versions(
    resolved: &ResolvedPackageVersions,
    removed: &ResolvedPackageVersions,
) -> ResolvedPackageVersions {
    let mut remaining = resolved.clone();
    for (name, versions) in removed {
        if let Some(kept) = remaining.get_mut(name) {
            kept.retain(|version| !versions.contains(version));
        }
    }
    remaining
}

fn write_pruned_entries(
    config: &Config,
    workspace_dir: &Path,
    versions: &PruneVersions,
    age_excluded: &ResolvedPackageVersions,
) -> Result<PrunedExclusions, WriteWorkspaceCatalogsError> {
    update_workspace_manifest_with_pruned_exclusions(
        workspace_dir,
        &UpdateWorkspaceManifestOptions {
            prune_minimum_release_age_excludes: config
                .minimum_release_age_exclude_prune
                .then_some(age_excluded),
            prune_trust_policy_excludes: config
                .prunes_unused_trust_exclusions()
                .then_some(versions.trust()),
            prune_unused_permissions: config
                .prunes_unused_permissions()
                .then_some(&versions.including_workspace),
            ..Default::default()
        },
    )
    .map_err(WriteWorkspaceCatalogsError::Write)
}

pub(crate) fn dedicated_trust_warning(
    config: &Config,
    workspace_dir: &Path,
    projects: &[pnpm_workspace::Project],
) -> Option<String> {
    if !config.lockfile || projects.is_empty() {
        return None;
    }
    let excludes = config.trust_exclusions_to_check_for_warnings()?;
    let dirs = project_lockfile_dirs(workspace_dir, projects);
    match project_lockfile_versions(config, workspace_dir, dirs, |_, _, _| Ok(())) {
        Ok(resolved) => unused_trust_warning(excludes, &resolved?),
        Err(error) => Some(check_unavailable(&error)),
    }
}

pub(crate) fn repeat_install_trust_warning(
    config: &Config,
    manifest: &pnpm_package_manifest::PackageManifest,
    wanted: pnpm_lockfile::MaybeLazyLockfile<'_>,
) -> Option<String> {
    if !config.lockfile || !config.shares_one_lockfile() {
        return None;
    }
    let excludes = config.trust_exclusions_to_check_for_warnings()?;
    match repeat_install_versions(config, manifest, wanted) {
        Ok(resolved) => unused_trust_warning(excludes, &resolved?),
        Err(error) => Some(check_unavailable(&error)),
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
    record_lockfile_packages(lockfile, &mut resolved);
    record_config_dependency_versions(config, &dir, &mut resolved)?;
    Ok(Some(resolved))
}

fn check_unavailable(error: &WriteWorkspaceCatalogsError) -> String {
    format!(
        "Could not check for unused trustPolicy exclusions. {}",
        pnpm_network::redact_and_sanitize(&error.to_string()),
    )
}

fn unused_trust_warning(excludes: &[String], resolved: &ResolvedPackageVersions) -> Option<String> {
    let unused: Vec<_> =
        pnpm_config::version_policy::unused_package_version_specs(excludes, resolved)
            .map(pnpm_network::redact_and_sanitize)
            .collect();
    if unused.is_empty() {
        return None;
    }
    Some(format!(
        "Some or all versions in these trustPolicy exclusions are unused: {}",
        unused.join(", "),
    ))
}
