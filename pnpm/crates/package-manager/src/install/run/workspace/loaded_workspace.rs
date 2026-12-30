//! The workspace projects an install reads: walked from disk, supplied by an
//! embedder, or shared by the command across its per-project installs.

use super::{
    super::{
        super::{
            InstallError,
            InstallRunOptions,
            load_workspace_projects,
            replace_project_manifest,
        },
        InstallView,
        owned::InstallOwned,
    },
    WorkspaceDirs,
};
use std::path::Path;

/// The workspace projects the run reads, and the workspace the command
/// discovered for all its per-project installs when they come from it.
pub(in crate::install::run) struct LoadedWorkspace {
    pub(in crate::install::run) projects: Option<std::sync::Arc<[pnpm_workspace::Project]>>,
    discovered: Option<crate::DiscoveredWorkspace>,
    /// The routes the lockfile's plain keys resolved through, as the
    /// previous install recorded them (see
    /// [`WorkspaceStateSettings::registry_routes`](pnpm_workspace_state::WorkspaceStateSettings::registry_routes)).
    /// `None` without a readable record.
    pub(in crate::install::run) locked_registry_routes:
        Option<std::collections::BTreeMap<String, String>>,
}
impl LoadedWorkspace {
    pub(super) fn load(
        install: InstallView<'_>,
        owned: &mut InstallOwned,
        options: &InstallRunOptions<'_, '_>,
        (dirs, workspace_manifest): (
            &WorkspaceDirs<'_>,
            Option<&pnpm_workspace::WorkspaceManifest>,
        ),
    ) -> Result<Self, InstallError> {
        let config = install.context.config;
        let discovered = owned.projects.discovered_workspace.clone();
        let known_workspace_projects = owned.projects
            .workspace_projects_override
            .take()
            .map(|mut projects| {
                crate::apply_runtime_on_fail_to_projects(config, &mut projects);
                std::sync::Arc::from(projects)
            })
            .or_else(|| {
                discovered.as_ref().map(|workspace| std::sync::Arc::clone(&workspace.projects))
            });
        // A selection carries its own projects.
        let projects = match (&options.selection, known_workspace_projects) {
            (Some(_), _) => None,
            (None, Some(projects)) => Some(projects),
            (None, None) => load_workspace_projects(
                dirs.workspace_dir.as_deref().unwrap_or(&dirs.workspace_root),
                workspace_manifest,
                config,
            )
            .map_err(InstallError::FindWorkspaceProjects)?
            .map(|mut projects| {
                if may_hold_unwritten_manifest_edits(install, options) {
                    replace_project_manifest(&mut projects, install.context.manifest);
                }
                std::sync::Arc::from(projects)
            }),
        };
        let locked_registry_routes =
            locked_registry_routes(install.context.config, &dirs.workspace_root);
        Ok(LoadedWorkspace { projects, discovered, locked_registry_routes })
    }

    /// The command's workspace-package index, when `projects` are the
    /// command's own list. See [`crate::DiscoveredWorkspace`].
    pub(in crate::install::run) fn packages_of(
        &self,
        projects: Option<&[pnpm_workspace::Project]>,
    ) -> Option<std::sync::Arc<pnpm_resolving_resolver_base::WorkspacePackages>> {
        self.discovered.as_ref()?.packages_of(projects)
    }
}
/// Whether the command may hold manifest edits it has not written to disk.
fn may_hold_unwritten_manifest_edits(
    install: InstallView<'_>,
    options: &InstallRunOptions<'_, '_>,
) -> bool {
    // The command writes the manifest only after the install, so the walk read
    // the one from before the edit. A `--no-save` manifest does not count:
    // `readPackage` already rewrote it, and the resolver runs that hook on an
    // injected copy of the project.
    install.execution.mutation.may_edit_manifest()
        && options.manifests.specifier_manifests.is_none()
}
/// See [`LoadedWorkspace::locked_registry_routes`].
fn locked_registry_routes(
    config: &pnpm_config::Config,
    workspace_root: &Path,
) -> Option<std::collections::BTreeMap<String, String>> {
    pnpm_workspace_state::load_workspace_state_in_modules(&config.workspace_state_modules_dir(
        workspace_root,
    ))
    .ok()
    .flatten()
    .and_then(|state| state.settings.registry_routes)
}
