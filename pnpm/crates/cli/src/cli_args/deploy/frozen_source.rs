use super::{
    DeployArgs,
    SelectedProject,
    deployed_importers::DeployedImporters,
    warn,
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
use pnpm_lockfile::Lockfile;
use pnpm_package_manifest::PackageManifest;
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

    pub(super) async fn shared_source_lockfile<Reporter: pnpm_reporter::Reporter + 'static>(
        &self,
        config: &Config,
        workspace_dir: &Path,
        selected: &SelectedProject,
        dir: &Path,
        deploy_dir: &Path,
        hooks: Option<&Arc<dyn pnpm_hooks::PnpmfileHooks>>,
    ) -> miette::Result<Option<Arc<Lockfile>>> {
        let validated = if self.requires_current_lockfile(config) {
            Box::pin(self.check_source_lockfile_is_current::<Reporter>(config, selected, dir))
                .await?
        } else {
            None
        };
        if !config.shares_one_lockfile() {
            return Ok(None);
        }
        if self.legacy || config.force_legacy_deploy {
            warn::<Reporter>(
                deploy_dir,
                "Shared workspace lockfile detected but configuration forces legacy deploy implementation.",
            );
            return Ok(None);
        }
        match self.load_deploy_lockfile::<Reporter>(
            workspace_dir,
            config,
            selected,
            validated,
            hooks,
        )
        .await?
        {
            Ok(lockfile) => {
                let project_id = importer_id_from_root_dir(
                    config.lockfile_dir_for(workspace_dir),
                    &selected.project.root_dir,
                );
                super::lockfile::deploy_importer(&lockfile, &project_id)?;
                Ok(Some(lockfile))
            }
            Err(warning) => {
                warn::<Reporter>(deploy_dir, warning);
                Ok(None)
            }
        }
    }

    /// Fail unless a frozen install accepts the source lockfile for every
    /// project the deploy reads from it.
    ///
    /// - Shared lockfile: the projects of [`DeployedImporters`].
    /// - One lockfile per project: the deployed project. The deploy reads no
    ///   other lockfile.
    async fn check_source_lockfile_is_current<Reporter: pnpm_reporter::Reporter + 'static>(
        &self,
        config: &Config,
        selected: &SelectedProject,
        dir: &Path,
    ) -> miette::Result<Option<Arc<Lockfile>>> {
        let (state, selection) = if config.shares_one_lockfile() {
            self.deployed_projects_install(config, selected, dir)?
        } else {
            (deployed_project_install(config, selected)?, None)
        };
        let shared = config.shares_one_lockfile() && !self.legacy && !config.force_legacy_deploy;
        let lockfile_dir = state.lockfile_dir();
        let dirs = |lockfile: &Lockfile| {
            self.deployed_project_dirs(config, selected, lockfile_dir, lockfile)
        };
        self.install_args.check_frozen_lockfile_is_current::<Reporter>(
            &state,
            selection.as_ref(),
            shared.then_some(&dirs),
        )
        .await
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
            selection.install.dirs = Arc::new(self.deployed_project_dirs(
                config,
                selected,
                state.lockfile_dir(),
                lockfile,
            ));
        }
        Ok((state, selection))
    }

    fn deployed_project_dirs(
        &self,
        config: &Config,
        selected: &SelectedProject,
        lockfile_dir: &Path,
        lockfile: &Lockfile,
    ) -> HashSet<PathBuf> {
        let project_id = importer_id_from_root_dir(lockfile_dir, &selected.project.root_dir);
        let groups = self.install_args.dependency_options
            .dependency_groups(config.optional)
            .collect::<Vec<_>>();
        DeployedImporters::walk(lockfile, selected, lockfile_dir, &project_id, &groups)
            .ids
            .into_iter()
            .map(|id| lexical_normalize(&lockfile_dir.join(id)))
            .collect()
    }

    pub(super) fn merge_manifests<'a>(
        &self,
        config: &Config,
        selected: &'a SelectedProject,
        lockfile_dir: &Path,
        lockfile: &Lockfile,
    ) -> Vec<(PathBuf, &'a PackageManifest)> {
        let dirs = self.deployed_project_dirs(config, selected, lockfile_dir, lockfile);
        std::iter::once(&selected.project)
            .chain(&selected.other_merge_projects)
            .filter(|project| dirs.contains(&lexical_normalize(&project.root_dir)))
            .map(|project| (project.root_dir.clone(), &project.manifest))
            .collect()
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
