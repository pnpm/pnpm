use crate::{
    CommandLockfile,
    Install,
    InstallError,
    MatureExclusions,
    ProjectMutation,
    ResolvedPackages,
    SelectedProjects,
    UpdateSeedPolicy,
    catalog_cleanup::{
        WriteWorkspaceCatalogsError,
        write_workspace_catalogs,
        write_workspace_catalogs_selected,
        written_lockfile_catalogs,
    },
    defer_ignored_builds,
    emit_initial_package_manifest,
    included_direct_groups,
    injected_manifests::{
        injected_manifests_before_save,
        refresh_injected_manifests,
    },
    install::prune_and_record_exclusions,
    package_manifest_prefix,
    selected_project_indices,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pipe_trait::Pipe;
use pnpm_catalogs_types::Catalogs;
use pnpm_config::Config;
use pnpm_network::ThrottledClient;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
    PackageManifestError,
};
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PackageManifestLog,
    PackageManifestMessage,
    Reporter,
};
use pnpm_tarball::MemCache;
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::Arc,
};

mod patterns;
mod validation;
use patterns::{
    expand_remove_patterns,
    has_remove_patterns,
    selected_removable_names,
};
use validation::{
    validate_removable,
    validate_selected_remove,
};

#[must_use]
pub struct Remove<'a> {
    pub manifest: &'a mut PackageManifest,
    pub options: RemoveOptions<'a>,
    pub resources: RemoveResources,
}

/// The up-front validation failures of `pnpm remove`, raised before
/// the manifest is mutated or any install runs.
///
/// Kept separate from [`RemoveError`] so the removability guard
/// returns a small `Result`, folding these into [`RemoveError`] (which
/// carries the large [`InstallError`]) trips `clippy::result_large_err`
/// on the non-async validator.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum RemoveValidationError {
    #[display("At least one dependency name should be specified for removal")]
    #[diagnostic(code(ERR_PNPM_MUST_REMOVE_SOMETHING))]
    MustRemoveSomething,

    #[display("{message}")]
    #[diagnostic(code(ERR_PNPM_CANNOT_REMOVE_MISSING_DEPS))]
    CannotRemoveMissingDeps {
        message: String,
        #[help]
        hint: Option<String>,
    },
}

/// Error type of [`Remove`].
#[derive(Debug, Display, Error, Diagnostic)]
pub enum RemoveError {
    #[diagnostic(transparent)]
    Validation(#[error(source)] RemoveValidationError),

    #[display("Failed to save the manifest file: {_0}")]
    SaveManifest(#[error(source)] PackageManifestError),

    /// The `catalog.unused: prune` pass on `pnpm-workspace.yaml` failed.
    #[diagnostic(transparent)]
    WriteWorkspaceManifest(#[error(source)] WriteWorkspaceCatalogsError),

    #[diagnostic(transparent)]
    Install(#[error(source)] InstallError),
}

impl Remove<'_> {
    pub async fn run<Reporter: self::Reporter + 'static>(self) -> Result<(), RemoveError> {
        let Self {
            options: remove,
            resources: owned,
            manifest,
        } = self;
        let has_remove_patterns = has_remove_patterns(remove.package_names);
        let package_names = expand_remove_patterns(
            &manifest.available_dependency_names(remove.save_type),
            remove.package_names,
        );
        if has_remove_patterns && package_names.is_empty() {
            return Ok(());
        }
        validate_removable(manifest, &package_names, remove.save_type)
            .map_err(RemoveError::Validation)?;
        prepare_manifest::<Reporter>(manifest, &package_names, remove.save_type);

        let remove = RemoveOptions { package_names: &package_names, ..remove };
        let ignored_builds = remove_install(remove, owned, manifest)
            .run::<Reporter>()
            .await
            .pipe(defer_ignored_builds)
            .map_err(RemoveError::Install)?;

        save_manifest::<Reporter>(remove, manifest)?;

        clean_workspace_manifest::<Reporter>(remove, manifest).await?;
        finish_ignored_builds(ignored_builds)
    }

    pub async fn run_selected<Reporter: self::Reporter + 'static>(
        self,
        selected: SelectedProjects<'_>,
    ) -> Result<(), RemoveError> {
        let (remove, owned, manifest) = (self.options, self.resources, self.manifest);
        let selected_indices = selected_project_indices(
            selected.projects,
            selected.ordered_dirs,
            selected.selected_dirs,
        );
        if selected_indices.is_empty() {
            return Ok(());
        }

        let edited_dirs = prepare_selected_removal::<Reporter>(
            selected.projects,
            &selected_indices,
            remove.package_names,
            remove.save_type,
        )?;
        if edited_dirs.is_empty() && has_remove_patterns(remove.package_names) {
            return Ok(());
        }
        let workspace_root = removal_workspace_root(remove.config, manifest);

        let ignored_builds = remove_install(remove, owned, manifest)
            .run_selected::<Reporter>(crate::WorkspaceInstallSelection {
                edited_dirs: Some(&edited_dirs),
                ..selected.selection()
            })
            .await
            .pipe(defer_ignored_builds)
            .map_err(RemoveError::Install)?;

        finalize_selected_remove::<Reporter>(
            selected.projects,
            &selected_indices,
            remove,
            &workspace_root,
            manifest,
        )
        .await?;
        finish_ignored_builds(ignored_builds)
    }
}

fn finish_ignored_builds(ignored_builds: Option<InstallError>) -> Result<(), RemoveError> {
    match ignored_builds {
        Some(builds) => Err(RemoveError::Install(builds)),
        None => Ok(()),
    }
}

/// The removal's borrowed and `Copy` inputs, as one value every step reads.
#[derive(Clone, Copy)]
pub struct RemoveOptions<'a> {
    pub resolved_packages: &'a ResolvedPackages,
    pub http_client: &'a ThrottledClient,
    pub config: &'static Config,
    /// The wanted lockfile, as the command reads it and as the
    /// install it runs needs it.
    pub lockfile: CommandLockfile<'a>,
    /// Names to remove.
    pub package_names: &'a [String],
    /// Dependency field to restrict removal to, or `None` to remove from
    /// any field. Derived from the `--save-prod` / `--save-dev` /
    /// `--save-optional` flags via pnpm's `getSaveType`.
    pub save_type: Option<DependencyGroup>,
    /// `--lockfile-only`: rewrite `pnpm-lock.yaml` (and the manifest) but
    /// skip materializing `node_modules`. Forwarded to the follow-up
    /// `Install` run. See [`crate::InstallExecution::lockfile_only`].
    pub lockfile_only: bool,
}

/// The removal's owned inputs, consumed by the install it runs.
pub struct RemoveResources {
    pub tarball_mem_cache: Arc<MemCache>,
    pub http_client_arc: Arc<ThrottledClient>,
    /// CLI-merged `supportedArchitectures` forwarded to the follow-up
    /// `Install` run. See [`crate::InstallProjects::supported_architectures`].
    pub supported_architectures: Option<pnpm_package_is_installable::SupportedArchitectures>,
}

/// `pnpm remove`'s `include` defaults to every dependency
/// group (`production`/`dev`/`optional` !== false), so the
/// re-resolve walks all three.
/// The manifest was just edited, but the drift is exactly the
/// deleted importer edges, which the removal handler of the
/// lockfile fast path absorbs without resolving. When it
/// declines, the freshness check fails and the install
/// re-resolves as it always did.
/// `pnpm remove` is a partial install (an
/// `uninstallSome` mutation), so the root project's install
/// stages must not run; it runs the uninstall stages instead.
/// Removing a dependency must not bump the survivors: keep
/// every remaining lockfile pin in the preferred-versions
/// seed, same as `install` / `add`.
fn remove_install<'i>(
    remove: RemoveOptions<'i>,
    owned: RemoveResources,
    manifest: &'i PackageManifest,
) -> Install<'i, impl Iterator<Item = DependencyGroup>> {
    Install {
        lockfile_policy: crate::InstallLockfilePolicy::plain(remove.config),
        execution: remove.install_execution(),
        resolution: crate::ResolutionInputs {
            update_seed_policy: UpdateSeedPolicy::KeepAll,
            local_filesystem_policy: pnpm_resolving_local_resolver::LocalFilesystemPolicy::default(
            ),
            preferred_versions_override: None,
            auth_override: None,
            observer: None,
            peer_issues_sink: None,
            deps_requiring_build_sink: None,
        },
        context: crate::InstallInvocation {
            http_client: remove.http_client,
            config: remove.config,
            manifest,
            emit_initial_manifest: false,
            lockfile: remove.lockfile.source,
            lockfile_path: remove.lockfile.path,
        },
        fetching: crate::InstallFetching {
            tarball_mem_cache: owned.tarball_mem_cache,
            http_client_arc: owned.http_client_arc,
            resolved_packages: remove.resolved_packages,
        },
        projects: crate::InstallProjects {
            dependency_groups: included_direct_groups(remove.config.optional),
            supported_architectures: owned.supported_architectures,
            catalogs_override: None,
            pnpmfile_hook_override: None,
            workspace_projects_override: None,
            dedicated: None,
            discovered_workspace: None,
        },
    }
}

fn edited_project_dirs(
    projects: &[pnpm_workspace::Project],
    selected_indices: &[usize],
    package_names: &[String],
    save_type: Option<DependencyGroup>,
) -> HashSet<PathBuf> {
    selected_indices
        .iter()
        .map(|&index| &projects[index])
        .filter(|project| {
            let manifest = &project.manifest;
            let peer_dependencies = manifest
                .dependencies([DependencyGroup::Peer])
                .map(|(name, _)| name.to_string());
            let listed: HashSet<String> = manifest
                .available_dependency_names(save_type)
                .into_iter()
                .chain(peer_dependencies)
                .collect();
            let available = selected_removable_names(manifest, save_type);
            expand_remove_patterns(&available, package_names)
                .iter()
                .any(|name| listed.contains(name))
        })
        .map(|project| project.root_dir.clone())
        .collect()
}

/// Returns the projects that listed a removed package, read before the edit.
fn prepare_selected_removal<Reporter: self::Reporter>(
    projects: &mut [pnpm_workspace::Project],
    selected_indices: &[usize],
    package_names: &[String],
    save_type: Option<DependencyGroup>,
) -> Result<HashSet<PathBuf>, RemoveError> {
    validate_selected_remove(projects, selected_indices, package_names, save_type)
        .map_err(RemoveError::Validation)?;
    let edited_dirs = edited_project_dirs(projects, selected_indices, package_names, save_type);
    prepare_selected_manifests::<Reporter>(projects, selected_indices, package_names, save_type);
    Ok(edited_dirs)
}

fn prepare_selected_manifests<Reporter: self::Reporter>(
    projects: &mut [pnpm_workspace::Project],
    selected_indices: &[usize],
    package_names: &[String],
    save_type: Option<DependencyGroup>,
) {
    for &index in selected_indices {
        let available = selected_removable_names(&projects[index].manifest, save_type);
        let package_names = expand_remove_patterns(&available, package_names);
        prepare_manifest::<Reporter>(&mut projects[index].manifest, &package_names, save_type);
    }
}

fn prepare_manifest<Reporter: self::Reporter>(
    manifest: &mut PackageManifest,
    package_names: &[String],
    save_type: Option<DependencyGroup>,
) {
    emit_initial_package_manifest::<Reporter>(manifest);
    manifest.remove_dependencies(package_names, save_type);
}

fn save_manifest<Reporter: self::Reporter>(
    remove: RemoveOptions<'_>,
    manifest: &mut PackageManifest,
) -> Result<(), RemoveError> {
    let injected_manifests =
        injected_manifests_before_save(remove.config, remove.lockfile_only, [&*manifest])
            .map_err(RemoveError::Install)?;
    persist_manifest::<Reporter>(manifest)?;
    refresh_injected_manifests(&injected_manifests).map_err(RemoveError::Install)
}

async fn clean_workspace_manifest<Reporter: self::Reporter>(
    remove: RemoveOptions<'_>,
    manifest: &PackageManifest,
) -> Result<(), RemoveError> {
    let kept_catalogs = written_lockfile_catalogs(remove.config, remove.lockfile.path)
        .map_err(RemoveError::WriteWorkspaceManifest)?;
    write_workspace_catalogs(
        remove.config,
        None,
        &Catalogs::new(),
        kept_catalogs.as_ref(),
        manifest,
    )
    .map_err(RemoveError::WriteWorkspaceManifest)?;

    prune_and_record_exclusions::<Reporter>(remove.config, None, manifest, MatureExclusions::Prune)
        .await
        .map_err(RemoveError::WriteWorkspaceManifest)
}

async fn finalize_selected_remove<Reporter: self::Reporter>(
    projects: &mut [pnpm_workspace::Project],
    selected_indices: &[usize],
    remove: RemoveOptions<'_>,
    workspace_root: &std::path::Path,
    manifest: &PackageManifest,
) -> Result<(), RemoveError> {
    let config = remove.config;
    let saved = selected_indices
        .iter()
        .map(|&index| &projects[index].manifest);
    let injected_manifests =
        injected_manifests_before_save(remove.config, remove.lockfile_only, saved)
            .map_err(RemoveError::Install)?;
    persist_selected_manifests::<Reporter>(projects, selected_indices)?;
    refresh_injected_manifests(&injected_manifests).map_err(RemoveError::Install)?;
    let kept_catalogs = written_lockfile_catalogs(config, remove.lockfile.path)
        .map_err(RemoveError::WriteWorkspaceManifest)?;
    write_workspace_catalogs_selected(
        config,
        workspace_root,
        &Catalogs::new(),
        kept_catalogs.as_ref(),
        projects,
    )
    .map_err(RemoveError::WriteWorkspaceManifest)?;
    prune_and_record_exclusions::<Reporter>(
        config,
        Some(workspace_root),
        manifest,
        MatureExclusions::Prune,
    )
    .await
    .map_err(RemoveError::WriteWorkspaceManifest)?;
    Ok(())
}

fn persist_selected_manifests<Reporter: self::Reporter>(
    projects: &mut [pnpm_workspace::Project],
    selected_indices: &[usize],
) -> Result<(), RemoveError> {
    for &index in selected_indices {
        persist_manifest::<Reporter>(&mut projects[index].manifest)?;
    }
    Ok(())
}

fn persist_manifest<Reporter: self::Reporter>(
    manifest: &mut PackageManifest,
) -> Result<(), RemoveError> {
    let updated = manifest.save_and_get_written_value().map_err(RemoveError::SaveManifest)?;
    let prefix = package_manifest_prefix(manifest);
    Reporter::emit(&LogEvent::PackageManifest(PackageManifestLog {
        level: LogLevel::Debug,
        message: PackageManifestMessage::Updated { prefix, updated },
    }));
    Ok(())
}

fn removal_workspace_root(config: &Config, manifest: &PackageManifest) -> std::path::PathBuf {
    config.workspace_dir
        .clone()
        .unwrap_or_else(|| {
            manifest
                .path()
                .parent()
                .expect("manifest path always has a parent dir")
                .to_path_buf()
        })
}

#[cfg(test)]
mod tests;

impl RemoveOptions<'_> {
    fn install_execution(self) -> crate::InstallExecution {
        crate::InstallExecution {
            skip_runtimes: self.config.skip_runtimes,
            mutation: ProjectMutation::UninstallSome,
            installs_only: false,
            node_linker: self.config.node_linker,
            lockfile_only: self.lockfile_only,
            dry_run: false,
        }
    }
}
