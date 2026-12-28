use super::{
    PnprLink,
    pnpr_local_specs::{
        check_no_local_lockfile_specs_for_pnpr,
        check_no_local_specs_for_pnpr,
    },
    pnpr_lockfile::pnpr_lockfile_dir,
    pnpr_request::{
        pnpr_catalogs,
        resolve_projects_for_pnpr,
    },
};
use crate::{
    cli_args::pipelines::InstallFamilySelection,
    state::State,
};
use pnpm_hooks::PnpmfileHooks;
use pnpm_lockfile::{
    Lockfile,
    MaybeLazyLockfile,
};
use pnpm_network::redact_url_for_display;
use pnpm_reporter::Reporter;
use std::sync::Arc;

/// The pnpr server an install resolves through, and the pnpmfile hooks the
/// install runs around it.
pub(crate) struct PnprTarget<'a> {
    pub(crate) server: &'a str,
    pub(crate) pnpmfile_hook: Option<Arc<dyn PnpmfileHooks>>,
}

/// Stamp the pnpmfile fields a local resolution records onto a lockfile the
/// server produced. The server never sees the pnpmfile, so its lockfile
/// carries neither.
pub(super) async fn record_pnpmfile(
    hook: Option<&Arc<dyn PnpmfileHooks>>,
    lockfile: &mut Lockfile,
) -> miette::Result<()> {
    lockfile.pnpmfile_checksum = pnpmfile_checksum(hook).await;
    let untracked = pnpm_hooks::untracked_read_package_hook(hook).await
        .map_err(|error| miette::miette!("{error}"))?;
    lockfile.set_untracked_pnpmfile_read_package_hook(untracked);
    Ok(())
}

/// Reject a frozen install whose lockfile records a different
/// `pnpmfileChecksum` than the pnpmfile has now, as a local frozen install
/// does. The server skips that comparison, and a frozen install must not
/// rewrite the recorded checksum. `ignorePnpmfile` leaves it uncompared.
pub(super) async fn check_frozen_pnpmfile(
    state: &State,
    hook: Option<&Arc<dyn PnpmfileHooks>>,
    lockfile: &Lockfile,
) -> miette::Result<()> {
    if state.config.ignore_pnpmfile || lockfile.pnpmfile_checksum == pnpmfile_checksum(hook).await {
        return Ok(());
    }
    Err(pnpm_package_manager::InstallError::LockfileConfigMismatch { setting: "pnpmfileChecksum" }
        .into())
}

async fn pnpmfile_checksum(hook: Option<&Arc<dyn PnpmfileHooks>>) -> Option<String> {
    match hook {
        Some(hook) => hook.calculate_pnpmfile_checksum().await,
        None => None,
    }
}

/// The configured pnpr server, unless the pnpmfile defines a hook that
/// shapes resolution. The server runs no pnpmfile, so such an install
/// resolves locally and warns that the server is not used
/// ([pnpm/pnpm#14460](https://github.com/pnpm/pnpm/issues/14460)).
pub(crate) async fn pnpr_target<'a, Reporter: self::Reporter>(
    state: &'a State,
    link: &PnprLink<'_>,
) -> miette::Result<Option<PnprTarget<'a>>> {
    let Some(server) = state.config.pnpr_server.as_deref() else {
        return Ok(None);
    };
    if state.config.reference_time_applies() {
        let server = redact_url_for_display(server);
        pnpm_reporter::emit_global_warning::<Reporter>(&format!(
            "Resolving dependencies locally because the pnpr server at {server} does not support referenceTime",
        ));
        return Ok(None);
    }
    if requires_local_platform_resolution(state.config) {
        pnpm_reporter::emit_global_warning::<Reporter>(
            "Resolving dependencies locally to apply supportedArchitectures.resolve or supportedArchitectures.required.",
        );
        return Ok(None);
    }
    let pnpmfile_hook = load_pnpmfile(state, pnpr_lockfile_dir(state, link))?;
    if let Some(hook) = pnpmfile_hook.as_ref()
        && let Some(unsupported) = resolution_hook(hook.as_ref()).await?
    {
        let server = redact_url_for_display(server);
        pnpm_reporter::emit_global_warning::<Reporter>(&format!(
            "Resolving dependencies locally because the pnpr server at {server} cannot run the pnpmfile's {unsupported}",
        ));
        return Ok(None);
    }
    Ok(Some(PnprTarget { server, pnpmfile_hook }))
}

/// Side-effect-free counterpart to [`pnpr_target`] for pre-clean validation,
/// avoiding a duplicate fallback warning when the install later runs locally.
pub(crate) async fn uses_pnpr_server(
    state: &State,
    selection: Option<&InstallFamilySelection>,
    link: &PnprLink<'_>,
) -> miette::Result<bool> {
    if state.config.pnpr_server.is_none()
        || state.config.reference_time_applies()
        || requires_local_platform_resolution(state.config)
    {
        return Ok(false);
    }
    let pnpmfile_hook = load_pnpmfile(state, pnpr_lockfile_dir(state, link))?;
    if let Some(hook) = pnpmfile_hook.as_ref()
        && resolution_hook(hook.as_ref()).await?.is_some()
    {
        return Ok(false);
    }
    let projects = resolve_projects_for_pnpr(state, selection, link.use_state_lockfile)?;
    let catalogs = pnpr_catalogs(state)?;
    if check_no_local_specs_for_pnpr(state.config, &projects, catalogs.as_ref()).is_err() {
        return Ok(false);
    }
    if link.lockfile.ignore_manifest_check
        && check_no_local_lockfile_specs_for_pnpr(state.config, peek_previous_wanted(state, link)?)
            .is_err()
    {
        return Ok(false);
    }
    Ok(true)
}

fn peek_previous_wanted<'a>(
    state: &'a State,
    link: &PnprLink<'_>,
) -> miette::Result<Option<&'a Lockfile>> {
    if !link.use_state_lockfile {
        return Ok(None);
    }
    let lockfile_source = if link.lockfile.fix {
        MaybeLazyLockfile::Repair(&state.lockfile)
    } else {
        MaybeLazyLockfile::Lazy(&state.lockfile)
    };
    match lockfile_source.get() {
        Ok(lockfile) => Ok(lockfile),
        Err(_) if !link.lockfile.frozen => Ok(None),
        Err(error) => Err(miette::Report::new(error).wrap_err("load the lockfile")),
    }
}

/// The pnpmfile hooks this install runs, unless the run disabled them.
fn load_pnpmfile(
    state: &State,
    lockfile_dir: &std::path::Path,
) -> miette::Result<Option<Arc<dyn PnpmfileHooks>>> {
    if state.config.ignore_pnpmfile {
        return Ok(None);
    }
    pnpm_hooks::finder::load_pnpmfiles(
        lockfile_dir,
        pnpm_package_manager::pnpmfile_selection(state.config),
    )
    .map_err(|error| miette::miette!(code = "ERR_PNPM_PNPMFILE_NOT_FOUND", "{error}"))
}

/// The first pnpmfile hook that changes what resolution produces, named
/// for the warning.
async fn resolution_hook(hook: &dyn PnpmfileHooks) -> miette::Result<Option<&'static str>> {
    let hook_error = |error: pnpm_hooks::HookError| miette::miette!("{error}");
    if hook.has_read_package().await.map_err(hook_error)? {
        return Ok(Some(r#""readPackage" hook"#));
    }
    if hook.has_after_all_resolved().await.map_err(hook_error)? {
        return Ok(Some(r#""afterAllResolved" hook"#));
    }
    if hook.has_scanner().await.map_err(hook_error)? {
        return Ok(Some("scanner"));
    }
    if hook.has_pre_resolution().await.map_err(hook_error)? {
        return Ok(Some(r#""preResolution" hook"#));
    }
    if !hook
        .get_custom_resolvers()
        .await
        .map_err(hook_error)?
        .is_empty()
    {
        return Ok(Some("custom resolvers"));
    }
    Ok(None)
}

fn requires_local_platform_resolution(config: &pnpm_config::Config) -> bool {
    config
        .architecture_policy()
        .is_some_and(|policy| policy.resolve.is_some() || policy.required.is_some())
}
