use super::{
    DeployArgs,
    SelectedProject,
    deployed_importers::DeployedImporters,
};
use crate::{
    cli_args::pipelines::{
        InstallFamilySelection,
        init_dedicated_project_state,
        project_manifest_name,
        select_workspace_projects,
    },
    state::{
        DedicatedCaches,
        State,
    },
};
use miette::Context;
use pnpm_config::Config;
use pnpm_fs::lexical_normalize;
use pnpm_workspace::importer_id_from_root_dir;
use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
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
    /// - Shared lockfile: the projects of [`DeployedImporters`].
    /// - One lockfile per project: the deployed project. The deploy reads no
    ///   other lockfile.
    pub(super) async fn check_source_lockfile_is_current(
        &self,
        config: &Config,
        selected: &SelectedProject,
        dir: &Path,
    ) -> miette::Result<()> {
        let (state, selection) = if config.shares_one_lockfile() {
            self.deployed_projects_install(config, selected, dir)?
        } else {
            (deployed_project_install(config, selected)?, None)
        };
        self.install_args.check_frozen_lockfile_is_current(&state, selection.as_ref()).await
    }

    /// The install of the command line's selection in a workspace that
    /// shares one lockfile, narrowed to the projects the deploy reads from
    /// that lockfile. Without a lockfile there is nothing to narrow by, and
    /// the check fails on its absence.
    fn deployed_projects_install(
        &self,
        config: &Config,
        selected: &SelectedProject,
        dir: &Path,
    ) -> miette::Result<(State, Option<InstallFamilySelection>)> {
        // A deploy selects its project whether or not the run is recursive.
        // An install reads the selectors only when it is.
        let source_config: &'static Config =
            Config::leak(Config { recursive: true, ..config.clone() });
        let manifest_path = dir.join("package.json");
        let mut selection =
            select_workspace_projects(source_config, dir, &manifest_path, source_config.sort)?;
        let state = State::init(manifest_path, source_config, true)
            .wrap_err("initialize the source workspace state")?;
        if let Some(selection) = &mut selection
            && let Some(lockfile) = state.lockfile.get().map_err(miette::Report::new)?
        {
            let lockfile_dir = state.lockfile_dir();
            let project_id = importer_id_from_root_dir(lockfile_dir, &selected.project.root_dir);
            let groups = self.install_args.dependency_options
                .dependency_groups(config.optional)
                .collect::<Vec<_>>();
            let project_dirs: HashSet<PathBuf> =
                DeployedImporters::walk(lockfile, selected, lockfile_dir, &project_id, &groups)
                    .ids
                    .into_iter()
                    .map(|id| lexical_normalize(&lockfile_dir.join(id)))
                    .collect();
            selection.install.dirs = Arc::new(project_dirs);
        }
        Ok((state, selection))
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
