//! Preparing the deploy directory before anything is installed into it.

use super::{
    DeployArgs,
    SelectedProject,
    target::{
        copy_project,
        prepare_deploy_dir,
        validate_deploy_target,
    },
};
use pnpm_config::Config;
use pnpm_directory_fetcher::CopyFiles;
use pnpm_reporter::Reporter;
use std::path::Path;

impl DeployArgs {
    /// Validate the deploy directory, empty it, and copy the project into it.
    pub(super) fn prepare_target<ReporterT: Reporter>(
        &self,
        config: &Config,
        workspace_dir: &Path,
        selected: &SelectedProject,
        deploy_dir: &Path,
        dir: &Path,
    ) -> miette::Result<()> {
        validate_deploy_target(
            deploy_dir,
            workspace_dir,
            &selected.project.root_dir,
            dir,
            self.install_args.materialization.force,
        )?;
        prepare_deploy_dir::<ReporterT>(
            workspace_dir,
            deploy_dir,
            self.install_args.materialization.force,
        )?;
        let extra_symlink_roots: Vec<&Path> = config.enable_global_virtual_store
            .then(|| config.virtual_store_dir())
            .into_iter()
            .collect();
        copy_project(
            &selected.project.root_dir,
            deploy_dir,
            CopyFiles::from_deploy_all_files(config.deploy_all_files),
            &extra_symlink_roots,
        )?;

        Ok(())
    }
}
