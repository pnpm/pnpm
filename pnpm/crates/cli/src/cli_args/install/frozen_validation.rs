use super::{
    InstallArgs,
    pnpr_config_validation,
    pnpr_config_validation::DryRunIncompatibleWithPnpr,
    uses_pnpr_server,
    workspace_install_selection,
};
use crate::{
    cli_args::pipelines::InstallFamilySelection,
    state::State,
};
use miette::Context;
use pnpm_lockfile::Lockfile;
use pnpm_package_manager::{
    FrozenVirtualStoreClean,
    PreparedFrozenInstall,
};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::Arc,
};

type DeployDirs<'a> = &'a (dyn Fn(&Lockfile) -> HashSet<PathBuf> + Sync);

impl InstallArgs {
    /// Fail unless a frozen install of `selection` accepts the lockfile as it
    /// is. Changes nothing on disk.
    ///
    /// Supply-chain policies are not applied: the caller installs from the
    /// lockfile afterwards, and that install applies them.
    pub(crate) async fn check_frozen_lockfile_is_current<
        Reporter: pnpm_reporter::Reporter + 'static,
    >(
        &self,
        state: &State,
        selection: Option<&InstallFamilySelection>,
        deploy_dirs: Option<DeployDirs<'_>>,
    ) -> miette::Result<Option<Arc<Lockfile>>> {
        let lockfile_path = state.lockfile_path();
        let mut link = self.resolve_link_options(state.config, &lockfile_path, true);
        link.lockfile.trust = true;
        let install = self.build_local_install(state, link);
        let selection = selection.map(workspace_install_selection);
        if deploy_dirs.is_some() {
            install.validate_frozen::<Reporter>(selection, deploy_dirs).await
        } else {
            install.validate_frozen::<pnpm_reporter::SilentReporter>(selection, None).await
        }
        .wrap_err("validating frozen lockfile")
    }

    /// Validate pre-clean invariants and prepare frozen-lockfile hook/verification
    /// artifacts before `pnpm ci` cleans `node_modules`.
    pub(crate) async fn prepare_for_ci<Reporter: pnpm_reporter::Reporter + 'static>(
        &self,
        state: &State,
        selection: Option<&InstallFamilySelection>,
        virtual_store_clean: FrozenVirtualStoreClean,
    ) -> miette::Result<Option<PreparedFrozenInstall>> {
        state.http_client.set_warning_handler(pnpm_reporter::emit_global_warning::<Reporter>);
        if state.config.pnpr_server.is_some() && self.materialization.dry_run {
            return Err(DryRunIncompatibleWithPnpr.into());
        }
        let frozen_lockfile = self.resolve_frozen_lockfile(state)?;
        let lockfile_path = state.lockfile_path();
        let link = self.resolve_link_options(state.config, &lockfile_path, frozen_lockfile);
        if uses_pnpr_server(state, selection, &link).await? {
            pnpr_config_validation::validate_pnpr_config(state.config, link.lockfile.frozen)?;
        }
        let install = self.build_local_install(state, link);
        let ws_selection = selection.map(workspace_install_selection);
        if self.lockfile.fix {
            install.validate_preflight(ws_selection).wrap_err("validating install preflight")?;
            return Ok(None);
        }
        install
            .prepare_frozen::<Reporter>(ws_selection, virtual_store_clean)
            .await
            .map(Some)
            .wrap_err("validating frozen lockfile")
    }
}
