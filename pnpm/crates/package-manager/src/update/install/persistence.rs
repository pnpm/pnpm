use super::super::{
    UpdateError,
    UpdateOptions,
    UpdateSite,
    catalogs::merge_catalogs,
    prepare::{
        SelectedUpdatePreparation,
        UpdatePreparation,
    },
};
use crate::{
    AppliedSpecBumps,
    InstallError,
    catalog_cleanup::{
        post_install_prune,
        write_workspace_catalogs,
        write_workspace_catalogs_selected,
    },
    emit_initial_package_manifest,
    manifest_spec_bumps::ManifestSpecBumps,
    package_manifest_prefix,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_config::Config;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PackageManifestLog,
    PackageManifestMessage,
    Reporter,
};
use std::path::Path;

fn settled_bumps(bumps: Option<ManifestSpecBumps>, mut planned: Catalogs) -> AppliedSpecBumps {
    let mut applied = bumps
        .map(|bumps| bumps.applied.into_inner().expect("never poisoned"))
        .unwrap_or_default();
    merge_catalogs(&mut planned, &applied.catalogs);
    applied.catalogs = planned;
    applied
}

pub(in super::super) fn finish_single_update<Reporter: self::Reporter>(
    update: UpdateOptions<'_>,
    site: &UpdateSite,
    manifest: &mut PackageManifest,
    prepared: UpdatePreparation,
    importer_id: &str,
    bumps: Option<ManifestSpecBumps>,
    ignored_builds: Option<InstallError>,
) -> Result<(), UpdateError> {
    let applied = settled_bumps(bumps, prepared.catalogs.updated_catalogs);
    settle_update_manifest::<Reporter>(
        manifest,
        update.config,
        SettleUpdate {
            save: update.version.save,
            should_persist_manifest: prepared.persist_manifest,
            importer_id,
            applied: &applied,
            workspace_dir_for_catalogs: prepared.catalogs
                .workspace_dir_for_catalogs
                .as_deref(),
        },
    )?;
    set_moved_overrides(update, site, &prepared.updated_overrides)?;

    if let Some(ignored_builds) = ignored_builds {
        return Err(UpdateError::Install(ignored_builds));
    }
    Ok(())
}
/// Write back the manifests the update rewrote and the catalogs the install
/// settled on, then prune the workspace manifest.
pub(in super::super) fn settle_selected_update<Reporter: self::Reporter>(
    update: UpdateOptions<'_>,
    site: &UpdateSite,
    projects: &mut [pnpm_workspace::Project],
    manifest: &PackageManifest,
    prepared: SelectedUpdatePreparation,
    bumps: Option<ManifestSpecBumps>,
) -> Result<(), UpdateError> {
    let applied = settled_bumps(bumps, prepared.catalogs.updated_catalogs);
    let persist_indices = bumped_persist_indices::<Reporter>(
        projects,
        &site.workspace_root,
        &applied,
        prepared.persist_indices,
    );
    persist_selected_manifests::<Reporter>(projects, &persist_indices)?;
    let workspace_dir = site.catalogs_dir(prepared.catalogs.workspace_dir_for_catalogs.as_deref());
    if update.version.save {
        write_workspace_catalogs_selected(
            update.config,
            workspace_dir,
            &applied.catalogs,
            None,
            projects,
        )
        .map_err(UpdateError::WriteWorkspaceManifest)?;
    }
    set_moved_overrides(update, site, &prepared.updated_overrides)?;
    if update.version.save {
        post_install_prune(update.config, Some(workspace_dir), manifest)
            .map_err(UpdateError::WriteWorkspaceManifest)?;
    }
    Ok(())
}
/// Persist the override entries an update moved into the workspace
/// manifest they were read from. Runs after the install succeeded under
/// them, so a failed install leaves the manifest as it was.
fn set_moved_overrides(
    update: UpdateOptions<'_>,
    site: &UpdateSite,
    updated_overrides: &[(String, String)],
) -> Result<(), UpdateError> {
    if updated_overrides.is_empty() {
        return Ok(());
    }
    let workspace_dir = update.config.workspace_dir.as_deref().unwrap_or(&site.workspace_root);
    pnpm_workspace_manifest_writer::set_overrides(
        workspace_dir,
        updated_overrides
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    )
    .map_err(UpdateError::WriteOverrides)
}
/// What deciding the post-install manifest writes depends on.
#[derive(Clone, Copy)]
pub(in super::super) struct SettleUpdate<'a> {
    save: bool,
    should_persist_manifest: bool,
    importer_id: &'a str,
    applied: &'a AppliedSpecBumps,
    workspace_dir_for_catalogs: Option<&'a Path>,
}
/// Write back what the install settled on: the bumped manifest ranges, the
/// catalogs the bumps moved, and the workspace-manifest prune.
pub(in super::super) fn settle_update_manifest<Reporter: self::Reporter>(
    manifest: &mut PackageManifest,
    config: &Config,
    settle: SettleUpdate<'_>,
) -> Result<(), UpdateError> {
    let bumped_manifest = settle.applied.manifests
        .get(settle.importer_id)
        .is_some_and(|bumped| {
            apply_bumped_manifest_specs::<Reporter>(
                manifest,
                bumped,
                !settle.should_persist_manifest,
            )
        });
    if settle.should_persist_manifest || bumped_manifest {
        persist_manifest::<Reporter>(manifest)?;
    }
    if settle.save {
        write_workspace_catalogs(
            config,
            settle.workspace_dir_for_catalogs,
            &settle.applied.catalogs,
            None,
            manifest,
        )
        .map_err(UpdateError::WriteWorkspaceManifest)?;
        post_install_prune(config, settle.workspace_dir_for_catalogs, manifest)
            .map_err(UpdateError::WriteWorkspaceManifest)?;
    }
    Ok(())
}
/// Write the install's bumped ranges into every project that got one, and
/// report which projects now need persisting.
pub(in super::super) fn bumped_persist_indices<Reporter: self::Reporter>(
    projects: &mut [pnpm_workspace::Project],
    workspace_root: &Path,
    applied: &AppliedSpecBumps,
    mut persist_indices: Vec<usize>,
) -> Vec<usize> {
    for (index, project) in projects.iter_mut().enumerate() {
        let importer_id =
            pnpm_workspace::importer_id_from_root_dir(workspace_root, &project.root_dir);
        let Some(bumped) = applied.manifests.get(&importer_id) else { continue };
        let already_persisting = persist_indices.contains(&index);
        if apply_bumped_manifest_specs::<Reporter>(
            &mut project.manifest,
            bumped,
            !already_persisting,
        ) && !already_persisting
        {
            persist_indices.push(index);
        }
    }
    persist_indices
}
/// Write the ranges the install settled on into `manifest`, reporting
/// whether anything changed. The alias keeps the group it is declared under:
/// an update moves a range, it never moves a dependency between groups.
///
/// `announce_initial` emits the manifest's pre-rewrite shape, which the
/// reporter pairs with the one [`persist_manifest`] emits. Manifest
/// preparation already announced a manifest it rewrote before resolving, so
/// only a manifest this is the first to touch needs it.
pub(in super::super) fn apply_bumped_manifest_specs<Reporter: self::Reporter>(
    manifest: &mut PackageManifest,
    bumped: &[(String, DependencyGroup, String)],
    announce_initial: bool,
) -> bool {
    let declared = bumped
        .iter()
        .filter(|(alias, group, _)| {
            manifest
                .dependencies([*group])
                .any(|(name, _)| name == alias)
        })
        .collect::<Vec<_>>();
    if declared.is_empty() {
        return false;
    }
    if announce_initial {
        emit_initial_package_manifest::<Reporter>(manifest);
    }
    for (alias, group, specifier) in declared {
        // Written in place rather than through `add_dependency`, which
        // moves the alias into the target group by deleting it from the
        // others. An update moves a range, never a dependency.
        manifest.value_mut()[<&str>::from(*group)][alias] =
            serde_json::Value::String(specifier.clone());
    }
    true
}

/// Write back the manifests the install settled on, rolling back every
/// earlier save if a later one fails. The shared plan saves selected
/// manifests one at a time; without this rollback, a failed sibling save
/// leaves an earlier manifest already rewritten on disk, so a retry reads
/// the new state and a changeset-captured diff no longer matches.
pub(in super::super) fn persist_selected_manifests<Reporter: self::Reporter>(
    projects: &mut [pnpm_workspace::Project],
    selected_indices: &[usize],
) -> Result<(), UpdateError> {
    let originals: Vec<Vec<u8>> = selected_indices
        .iter()
        .map(|&index| {
            let path = projects[index].manifest.path().to_path_buf();
            std::fs::read(&path)
                .map_err(|source| {
                    UpdateError::SaveManifest(pnpm_package_manifest::PackageManifestError::Read {
                        path,
                        source,
                    })
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut written: Vec<(usize, usize, serde_json::Value)> = Vec::new();
    for (i, &index) in selected_indices.iter().enumerate() {
        match projects[index].manifest.save_if_changed().map_err(UpdateError::SaveManifest) {
            Ok(Some(updated)) => written.push((i, index, updated)),
            Ok(None) => {}
            Err(save_error) => {
                let rollback_errors = rollback_saved_manifests(projects, &originals, &written);
                return Err(match (save_error, rollback_errors.is_empty()) {
                    (UpdateError::SaveManifest(inner), false) => {
                        UpdateError::SaveManifestWithRollbackErrors {
                            save_error: inner,
                            rollback_failures: rollback_errors.join("; "),
                        }
                    }
                    (other, _) => other,
                });
            }
        }
    }
    for (_, index, updated) in written {
        let prefix = package_manifest_prefix(&projects[index].manifest);
        Reporter::emit(&LogEvent::PackageManifest(PackageManifestLog {
            level: LogLevel::Debug,
            message: PackageManifestMessage::Updated { prefix, updated },
        }));
    }
    Ok(())
}

/// Restore every manifest that was actually written, so a failed save
/// leaves the on-disk state and `PackageManifest` baseline as they were.
fn rollback_saved_manifests(
    projects: &mut [pnpm_workspace::Project],
    originals: &[Vec<u8>],
    written: &[(usize, usize, serde_json::Value)],
) -> Vec<String> {
    let mut errors = Vec::new();
    for &(orig_idx, proj_idx, _) in written {
        let manifest = &mut projects[proj_idx].manifest;
        let path = manifest.path().to_path_buf();
        if let Err(error) = manifest.restore_saved_bytes(&originals[orig_idx]) {
            errors.push(format!("{}: {error}", path.display()));
        }
    }
    errors
}
pub(in super::super) fn persist_manifest<Reporter: self::Reporter>(
    manifest: &mut PackageManifest,
) -> Result<(), UpdateError> {
    let updated = manifest.save_and_get_written_value().map_err(UpdateError::SaveManifest)?;
    let prefix = package_manifest_prefix(manifest);
    Reporter::emit(&LogEvent::PackageManifest(PackageManifestLog {
        level: LogLevel::Debug,
        message: PackageManifestMessage::Updated { prefix, updated },
    }));
    Ok(())
}
