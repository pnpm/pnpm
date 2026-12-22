use crate::{
    cli_args::{
        install::workspace_install_selection,
        pipelines::InstallFamilySelection,
        pre_command::fetch_locked_package_manager,
    },
    state::State,
};
use clap::Args;
use miette::Context;
use pnpm_package_manager::{
    Install,
    ProjectMutation,
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_reporter::Reporter;
use std::path::Path;

#[derive(Debug, Clone, Args)]
pub struct FetchArgs {
    #[clap(short = 'P', long, visible_alias = "production")]
    prod: bool,
    #[clap(short = 'D', long)]
    dev: bool,

    /// Disable pnpm hooks defined in `.pnpmfile.cjs`, including the
    /// pnpmfiles of config dependencies.
    #[clap(long = "ignore-pnpmfile")]
    pub(crate) ignore_pnpmfile: bool,
}

impl FetchArgs {
    /// Fetches every importer of the lockfile.
    pub(crate) async fn run<Reporter: self::Reporter + 'static>(
        self,
        state: State,
    ) -> miette::Result<()> {
        fetch_locked_package_manager::<Reporter>(state.config, state.lockfile_dir()).await?;
        let lockfile_path = state.lockfile_path();
        self.fetch_install(&state, &lockfile_path)
            .run::<Reporter>()
            .await
            .wrap_err("fetching dependencies")
    }

    /// Fetches the importers of a shared workspace lockfile that a
    /// `--filter` selected.
    pub(crate) async fn run_selected<Reporter: self::Reporter + 'static>(
        self,
        state: State,
        selection: &InstallFamilySelection,
    ) -> miette::Result<()> {
        fetch_locked_package_manager::<Reporter>(state.config, state.lockfile_dir()).await?;
        let lockfile_path = state.lockfile_path();
        self.fetch_install(&state, &lockfile_path)
            .run_selected::<Reporter>(workspace_install_selection(selection))
            .await
            .wrap_err("fetching dependencies")
    }

    fn fetch_install<'a>(
        &self,
        state: &'a State,
        lockfile_path: &'a Path,
    ) -> Install<'a, impl IntoIterator<Item = DependencyGroup> + use<>> {
        let mut fetch_config = (*state.config).clone();
        fetch_config.virtual_store_only = true;
        fetch_config.enable_modules_dir = true;
        fetch_config.apply_virtual_store_only_derivation();
        let fetch_config = fetch_config.leak();
        let has_both = self.prod == self.dev;
        let include_prod = has_both || self.prod;
        let include_dev = has_both || self.dev;

        let mut base_install = state.install(
            std::iter::empty()
                .chain(include_prod.then_some(DependencyGroup::Prod))
                .chain(include_dev.then_some(DependencyGroup::Dev))
                .chain(fetch_config.optional.then_some(DependencyGroup::Optional)),
        );
        base_install.context.config = fetch_config;
        base_install.lockfile_policy.frozen = true;
        base_install.lockfile_policy.ignore_manifest_check = true;
        base_install.execution.mutation = ProjectMutation::Fetch;
        base_install.context.lockfile_path = Some(lockfile_path);
        base_install
    }
}
