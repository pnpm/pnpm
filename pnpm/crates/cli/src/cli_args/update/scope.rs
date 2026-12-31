use super::UpdateArgs;
use crate::{
    cli_args::{
        install::{
            PnprLink,
            PnprTarget,
            install_selected_via_pnpr,
            install_via_pnpr,
        },
        pipelines::InstallFamilySelection,
        recursive,
        update_interactive::InteractiveUpdateOptions,
    },
    state::State,
};
use pnpm_config::Config;
use pnpm_lockfile::Lockfile;
use pnpm_package_manager::{
    Update,
    UpdateError,
    build_workspace_packages_map,
};
use pnpm_reporter::Reporter;
use pnpm_resolving_resolver_base::WorkspacePackages;
use std::path::{
    Path,
    PathBuf,
};

/// The projects an update runs on. Each implementation holds the code of
/// one case, so the update pipeline never branches on which case it runs.
pub(super) trait UpdateScope: Send + Sync {
    /// The selection, for the engine and ecosystem steps, which take it as
    /// an `Option`.
    fn selection(&self) -> Option<&InstallFamilySelection>;

    /// [`Self::selection`], mutably.
    fn selection_mut(&mut self) -> Option<&mut InstallFamilySelection>;

    /// Directories outside the workspace whose non-Node.js dependencies
    /// the update also covers.
    fn standalone_dirs(&self) -> &[PathBuf];

    /// The workspace packages a `workspace:` range resolves against.
    fn workspace_packages(
        &self,
        workspace_root: Option<&Path>,
        config: &Config,
    ) -> miette::Result<Option<WorkspacePackages>>;

    /// The directory whose `.github/workflows` the GitHub Actions update
    /// rewrites.
    fn actions_root(&self, state: &State) -> PathBuf;

    /// Whether the Node.js update has projects to run on, given whether the
    /// ecosystem step updated anything.
    fn has_node_targets(&self, state: &State, ecosystem_updated_any: bool) -> bool;

    /// Refresh the patches through the pnpr server.
    fn install_via_pnpr<Reporter: self::Reporter + 'static>(
        &self,
        state: &State,
        target: PnprTarget<'_>,
        link: PnprLink<'_>,
    ) -> impl Future<Output = miette::Result<()>> + Send;

    /// The packages to update. See [`UpdateArgs::prompted_or_given`].
    fn prompted_or_given<Reporter: self::Reporter + 'static>(
        &self,
        args: &UpdateArgs,
        state: &State,
        lockfile: Option<&Lockfile>,
        actions_root: &Path,
        prompt: InteractiveUpdateOptions<'_>,
        given: Vec<String>,
    ) -> impl Future<Output = miette::Result<Option<Vec<String>>>> + Send;

    /// Run the Node.js update.
    fn run_update<Reporter: self::Reporter + 'static>(
        &mut self,
        update: Update<'_>,
    ) -> impl Future<Output = Result<(), UpdateError>> + Send;
}

/// `pnpm update` on the active project, in a workspace or not.
pub(super) struct ActiveProject;

impl UpdateScope for ActiveProject {
    fn selection(&self) -> Option<&InstallFamilySelection> {
        None
    }

    fn selection_mut(&mut self) -> Option<&mut InstallFamilySelection> {
        None
    }

    fn standalone_dirs(&self) -> &[PathBuf] {
        &[]
    }

    fn workspace_packages(
        &self,
        workspace_root: Option<&Path>,
        config: &Config,
    ) -> miette::Result<Option<WorkspacePackages>> {
        workspace_root
            .map(|workspace_root| {
                recursive::discover_workspace_projects(workspace_root, config)
                    .map(|(projects, _)| build_workspace_packages_map(Some(&projects)))
            })
            .transpose()
            .map(Option::flatten)
    }

    fn actions_root(&self, state: &State) -> PathBuf {
        state.config.workspace_dir
            .clone()
            .unwrap_or_else(|| {
                state.manifest
                    .path()
                    .parent()
                    .expect("manifest path always has a parent directory")
                    .to_path_buf()
            })
    }

    fn has_node_targets(&self, state: &State, ecosystem_updated_any: bool) -> bool {
        state.manifest.path().exists() || !ecosystem_updated_any
    }

    async fn install_via_pnpr<Reporter: self::Reporter + 'static>(
        &self,
        state: &State,
        target: PnprTarget<'_>,
        link: PnprLink<'_>,
    ) -> miette::Result<()> {
        install_via_pnpr::<Reporter>(state, target, link).await
    }

    async fn prompted_or_given<Reporter: self::Reporter + 'static>(
        &self,
        args: &UpdateArgs,
        state: &State,
        lockfile: Option<&Lockfile>,
        actions_root: &Path,
        prompt: InteractiveUpdateOptions<'_>,
        given: Vec<String>,
    ) -> miette::Result<Option<Vec<String>>> {
        args.prompted_or_given::<Reporter>(state, lockfile, actions_root, prompt, given).await
    }

    async fn run_update<Reporter: self::Reporter + 'static>(
        &mut self,
        update: Update<'_>,
    ) -> Result<(), UpdateError> {
        update.run::<Reporter>().await
    }
}

/// `pnpm update` on the projects a recursive or filtered run selected.
pub(super) struct WorkspaceSelection {
    pub(super) selection: InstallFamilySelection,
    pub(super) standalone_dirs: Vec<PathBuf>,
}

impl UpdateScope for WorkspaceSelection {
    fn selection(&self) -> Option<&InstallFamilySelection> {
        Some(&self.selection)
    }

    fn selection_mut(&mut self) -> Option<&mut InstallFamilySelection> {
        Some(&mut self.selection)
    }

    fn standalone_dirs(&self) -> &[PathBuf] {
        &self.standalone_dirs
    }

    fn workspace_packages(
        &self,
        workspace_root: Option<&Path>,
        _config: &Config,
    ) -> miette::Result<Option<WorkspacePackages>> {
        Ok(workspace_root.and_then(|_| {
            build_workspace_packages_map(Some(&self.selection.projects))
        }))
    }

    fn actions_root(&self, _state: &State) -> PathBuf {
        self.selection.workspace_root.clone()
    }

    fn has_node_targets(&self, _state: &State, _ecosystem_updated_any: bool) -> bool {
        !self.selection.selected_dirs.is_empty()
    }

    async fn install_via_pnpr<Reporter: self::Reporter + 'static>(
        &self,
        state: &State,
        target: PnprTarget<'_>,
        link: PnprLink<'_>,
    ) -> miette::Result<()> {
        install_selected_via_pnpr::<Reporter>(state, target, &self.selection, link).await
    }

    async fn prompted_or_given<Reporter: self::Reporter + 'static>(
        &self,
        args: &UpdateArgs,
        state: &State,
        lockfile: Option<&Lockfile>,
        actions_root: &Path,
        prompt: InteractiveUpdateOptions<'_>,
        given: Vec<String>,
    ) -> miette::Result<Option<Vec<String>>> {
        args.prompted_or_given_for_projects::<Reporter>(
            state,
            (&self.selection, &self.standalone_dirs),
            lockfile,
            actions_root,
            prompt,
            given,
        )
        .await
    }

    async fn run_update<Reporter: self::Reporter + 'static>(
        &mut self,
        update: Update<'_>,
    ) -> Result<(), UpdateError> {
        update.run_selected::<Reporter>(self.selection.selected_projects()).await
    }
}
