//! The pnpmfile's `preResolution` hook.

use super::{
    super::InstallError,
    InstallView,
    Verification,
    lockfile_load::Loaded,
    validate_frozen::PreparedFrozenRun,
    wanted::WantedLockfile,
    workspace::InstallWorkspace,
};
use pnpm_lockfile::Lockfile;
use pnpm_reporter::{
    HookLog,
    LogEvent,
    LogLevel,
    Reporter,
};
use serde_json::Value;
use std::{
    path::Path,
    sync::Arc,
};

pub(super) async fn apply_or_run_pre_resolution_hook<Reporter: self::Reporter>(
    install: InstallView<'_>,
    workspace: &InstallWorkspace<'_>,
    loaded: &mut Loaded<'_>,
    wanted: &mut WantedLockfile<'_>,
    prepared_frozen: Option<&mut PreparedFrozenRun>,
    verification: &mut Verification,
) -> Result<(), InstallError> {
    if let Some(pre_resolution) =
        prepared_frozen.and_then(|prepared| prepared.pre_resolution.take())
    {
        if let Some(hooked_wanted) = pre_resolution.hooked_wanted {
            wanted.set_hooked(hooked_wanted);
        }
        if let Some(hooked_current) = pre_resolution.hooked_current {
            loaded.current = Some(hooked_current);
        }
    } else {
        run_pre_resolution_hook::<Reporter>(install, workspace, loaded, wanted).await?;
    }
    verification.enrich_with_pnpmfile_hook(
        wanted.get(),
        install.context.config,
        install.context.http_client,
        loaded.pnpmfile_hook.as_deref(),
    )
    .await?;
    Ok(())
}

pub(super) async fn run_pre_resolution_hook_and_enrich<Reporter: self::Reporter>(
    install: InstallView<'_>,
    workspace: &InstallWorkspace<'_>,
    (loaded, wanted): (&mut Loaded<'_>, &mut WantedLockfile<'_>),
    verification: &mut Verification,
) -> Result<Option<Lockfile>, InstallError> {
    let hooked_current =
        run_pre_resolution_hook::<Reporter>(install, workspace, loaded, wanted).await?;
    verification.enrich_with_pnpmfile_hook(
        wanted.get(),
        install.context.config,
        install.context.http_client,
        loaded.pnpmfile_hook.as_deref(),
    )
    .await?;
    Ok(hooked_current)
}

/// Whether this install runs a `preResolution` hook.
///
/// It does not under `ignore_manifest_check`, for the reason
/// `pnpm:devPreinstall` does not run: a delegating CLI already ran it.
pub(super) async fn runs_pre_resolution_hook(
    install: InstallView<'_>,
    hook: Option<&dyn pnpm_hooks::PnpmfileHooks>,
) -> Result<bool, InstallError> {
    let Some(hook) = hook else { return Ok(false) };
    if install.lockfile_policy.ignore_manifest_check {
        return Ok(false);
    }
    hook.has_pre_resolution().await.map_err(InstallError::PreResolutionHook)
}

/// Run the `preResolution` hook on the settled lockfiles, before the install
/// decides whether the wanted lockfile is up to date. The install continues
/// from whatever the hook changed in either lockfile.
pub(super) async fn run_pre_resolution_hook<Reporter: self::Reporter>(
    install: InstallView<'_>,
    workspace: &InstallWorkspace<'_>,
    loaded: &mut Loaded<'_>,
    wanted: &mut WantedLockfile<'_>,
) -> Result<Option<Lockfile>, InstallError> {
    let Some(hook) = loaded.pnpmfile_hook.clone() else { return Ok(None) };
    if !runs_pre_resolution_hook(install, Some(hook.as_ref())).await? {
        return Ok(None);
    }
    let config = install.context.config;
    let lockfile_dir = &workspace.dirs.workspace_root;
    let wanted_json = lockfile_json(wanted.get())?;
    let current_json = lockfile_json(loaded.current.as_ref())?;
    let ctx = pnpm_hooks::PreResolutionHookContext {
        wanted_lockfile: wanted_json.clone(),
        current_lockfile: current_json.clone(),
        exists_current_lockfile: loaded.current.is_some(),
        exists_non_empty_wanted_lockfile: wanted.loaded.is_some()
            && wanted
                .get()
                .is_some_and(|lockfile| {
                    lockfile.snapshots
                        .as_ref()
                        .is_some_and(|snapshots| !snapshots.is_empty())
                }),
        lockfile_dir: lockfile_dir.to_string_lossy().into_owned(),
        store_dir: config.store_dir.display().to_string(),
        registries: serde_json::json!(config.resolved_registries()),
    };
    let logger = pnpm_hooks::PreResolutionHookLogger {
        info: pre_resolution_log_fn::<Reporter>(lockfile_dir, LogLevel::Info),
        warn: pre_resolution_log_fn::<Reporter>(lockfile_dir, LogLevel::Warn),
    };
    let hooked = hook.pre_resolution(ctx, logger).await.map_err(InstallError::PreResolutionHook)?;
    if hooked.wanted_lockfile != wanted_json {
        wanted.set_hooked(parse_hooked_lockfile("wantedLockfile", hooked.wanted_lockfile)?);
    }
    if hooked.current_lockfile != current_json {
        let parsed = parse_hooked_lockfile("currentLockfile", hooked.current_lockfile)?;
        loaded.current = Some(parsed.clone());
        return Ok(Some(parsed));
    }
    Ok(None)
}

/// The hook sees a missing lockfile as `{}`.
fn lockfile_json(lockfile: Option<&Lockfile>) -> Result<Value, InstallError> {
    lockfile
        .map(serde_json::to_value)
        .map(|value| value.map_err(InstallError::PreResolutionSerialize))
        .unwrap_or_else(|| Ok(Value::Object(serde_json::Map::new())))
}

fn parse_hooked_lockfile(field: &'static str, value: Value) -> Result<Lockfile, InstallError> {
    serde_json::from_value(value)
        .map_err(|error| InstallError::BadPreResolutionHookResult { field, error })
}

/// Build one side of the `preResolution` hook's `logger`: each
/// `logger.info(...)` / `logger.warn(...)` call emits a `pnpm:hook` event at
/// the given level. `from` is the literal `"pnpmfile"`, as pnpm's
/// `createPreResolutionHookLogger` hardcodes it.
fn pre_resolution_log_fn<Reporter: self::Reporter>(
    prefix: &Path,
    level: LogLevel,
) -> pnpm_hooks::LogFn {
    let prefix = prefix.to_string_lossy().into_owned();
    Arc::new(move |message: String| {
        Reporter::emit(&LogEvent::Hook(HookLog {
            level,
            from: "pnpmfile".to_string(),
            hook: "preResolution".to_string(),
            message,
            prefix: prefix.clone(),
        }));
    })
}
