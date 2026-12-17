use super::{
    Config,
    Context,
    DependencyGroup,
    DeployArgs,
    DeployError,
    Path,
    SelectedProject,
    State,
};
use crate::{
    cli_args::pipelines::{
        InstallFamilySelection,
        init_dedicated_project_state,
        project_manifest_name,
        select_workspace_projects,
    },
    state::DedicatedCaches,
};

impl DeployArgs {
    /// Whether `--frozen-lockfile` or the `frozenLockfile` setting asks for
    /// a deploy that fails on an outdated source lockfile.
    pub(super) fn requires_current_lockfile(&self, config: &Config) -> bool {
        !self.install_args.lockfile.fix && self.install_args.effective_frozen_lockfile(config)
    }

    /// Fail unless a frozen install accepts the source lockfile for every
    /// project the deploy reads from it.
    ///
    /// - Shared lockfile: the deployed project and the workspace projects
    ///   the deploy installs with it.
    /// - One lockfile per project: the deployed project. The deploy reads no
    ///   other lockfile.
    pub(super) async fn check_source_lockfile_is_current(
        &self,
        config: &Config,
        selected: &SelectedProject,
        dir: &Path,
    ) -> miette::Result<()> {
        let (state, selection) = if config.shares_one_lockfile() {
            let (state, selection) = self.deployed_projects_install(config, selected, dir)?;
            (state, Some(selection))
        } else {
            (deployed_project_install(config, selected)?, None)
        };
        self.install_args.check_frozen_lockfile_is_current(&state, selection.as_ref()).await
    }

    /// The install of the deployed project and the workspace projects the
    /// deploy installs with it, in a workspace that shares one lockfile.
    fn deployed_projects_install(
        &self,
        config: &Config,
        selected: &SelectedProject,
        dir: &Path,
    ) -> miette::Result<(State, InstallFamilySelection)> {
        let project_dir = &selected.project.root_dir;
        let source_config: &'static Config =
            Config::leak(self.deployed_projects_config(config, project_dir, dir));
        let manifest_path = dir.join("package.json");
        let selection =
            select_workspace_projects(source_config, dir, &manifest_path, source_config.sort)?
                .filter(|selection| selection.selected_dirs.contains(project_dir))
                .ok_or_else(|| DeployError::UnselectableProject {
                    project_dir: project_dir.clone(),
                })?;
        let state = State::init(manifest_path, source_config, true)
            .wrap_err("initialize the source workspace state")?;
        Ok((state, selection))
    }

    /// `config` with its selectors replaced by one that selects the project
    /// at `project_dir` and the workspace projects the deploy installs with
    /// it. `dir` is where the selector resolves.
    ///
    /// The selector names the directory, so it does not depend on how the
    /// command line selected the project.
    fn deployed_projects_config(&self, config: &Config, project_dir: &Path, dir: &Path) -> Config {
        let relative_dir = pathdiff::diff_paths(project_dir, dir)
            .filter(|relative_dir| !relative_dir.as_os_str().is_empty())
            .unwrap_or_else(|| ".".into());
        let selector = format!("{{{}}}...", relative_dir.display());
        // A deploy without devDependencies installs no workspace project
        // that only they reach, which is the walk `--filter-prod` does.
        let deploys_dev_dependencies = self.install_args.dependency_options
            .dependency_groups(config.optional)
            .any(|group| group == DependencyGroup::Dev);
        let (filter, filter_prod) = if deploys_dev_dependencies {
            (vec![selector], Vec::new())
        } else {
            (Vec::new(), vec![selector])
        };
        Config {
            recursive: true,
            workspace_root: false,
            filter,
            filter_prod,
            filter_order: Vec::new(),
            dependency_filters: Vec::new(),
            ..config.clone()
        }
    }
}

/// The install of the deployed project alone, in a workspace whose projects
/// keep their own lockfiles.
fn deployed_project_install(config: &Config, selected: &SelectedProject) -> miette::Result<State> {
    let state = init_dedicated_project_state(
        config,
        &selected.project.root_dir,
        project_manifest_name(&selected.project),
        true,
        None,
    )?;
    Ok(state.into_dedicated_project(&DedicatedCaches::default(), None, None))
}
