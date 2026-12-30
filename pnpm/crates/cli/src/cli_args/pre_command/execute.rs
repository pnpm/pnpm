use super::{
    super::self_update::install_pnpm::assert_release_is_installable,
    EnvLockfileSync,
    PreCommandPlan,
    SwitchPlan,
    SwitchSource,
    SwitchTarget,
    emit_warning_on_stderr,
    error_causes,
    global_warn,
};
use crate::{
    cli_args::reporter::{
        CliReporter,
        EventFilter,
    },
    config_deps,
    engine_pm::{
        channel::PackageManager,
        install::{
            EngineEnvRoot,
            InstalledEngine,
            install_engine_from_env,
            install_engine_to_store,
        },
    },
    process::Command,
    shim_dispatch::hand_over_to_pnpm,
};
use miette::{
    Context,
    IntoDiagnostic as _,
};
use pnpm_config::{
    Config,
    PNPM_VERSION,
};
use pnpm_env_installer::RecordedEntries;
use std::ffi::OsString;

/// Carry out what the pre-command checks planned. A switch hands this
/// process over to the pinned pnpm and does not return. Otherwise returns the
/// already-loaded full [`Config`] to reuse, if any.
pub(crate) async fn execute_plan_reusing_config(
    plan: PreCommandPlan,
    child_argv: &[OsString],
) -> miette::Result<Option<Config>> {
    match plan {
        PreCommandPlan::Switch(plan) => {
            execute_switch(plan, child_argv).await?;
            Ok(None)
        }
        PreCommandPlan::SyncEnvLockfile(sync) => Ok(Some(Box::pin(sync_env_lockfile(sync)).await?)),
    }
}

/// [`execute_plan_reusing_config`], for a caller with no use for the config.
pub(crate) async fn execute_plan(
    plan: PreCommandPlan,
    child_argv: &[OsString],
) -> miette::Result<()> {
    Box::pin(execute_plan_reusing_config(plan, child_argv)).await?;
    Ok(())
}

/// A frozen lockfile records nothing new, so the maturity lookup is skipped
/// there: the sync only checks the entry it already has.
async fn sync_env_lockfile(sync: EnvLockfileSync) -> miette::Result<Config> {
    let EnvLockfileSync {
        config,
        env_root,
        package_manager,
        frozen_lockfile,
    } = sync;
    let version = if package_manager.running_pnpm_for_range && !frozen_lockfile {
        let Some(version) =
            mature_version_to_record(&config, &package_manager.specifier, &package_manager.version)
                .await
        else {
            return Ok(config);
        };
        version
    } else {
        package_manager.version
    };
    config_deps::record_running_package_manager_pin(
        &config,
        &env_root,
        &package_manager.specifier,
        &version,
        frozen_lockfile,
        RecordedEntries::Reuse,
    )
    .await?;
    Ok(config)
}

/// Hand this process over to the pinned pnpm, the way a global shim hands
/// over to the program it resolved. Returns only when the running pnpm already
/// is the pinned one.
async fn execute_switch(plan: SwitchPlan, child_argv: &[OsString]) -> miette::Result<()> {
    let SwitchPlan { config, target } = plan;
    let SwitchTarget { spec, source } = target;
    let config = Config::leak(config);
    let Some((version, engine)) = install_switch_target(config, &spec, source).await? else {
        return Ok(());
    };
    let program = engine
        .program(PackageManager::Pnpm)
        .wrap_err_with(|| format!("switch pnpm to v{version}"))?;
    let mut command = Command::new(&program);
    command.args(child_argv);
    let InstalledEngine { private_install, .. } = engine;
    let error = hand_over_to_pnpm(command, private_install.into_iter().collect());
    Err(error)
        .into_diagnostic()
        .wrap_err_with(|| format!("run pnpm v{version} at {}", program.display()))
}

/// `None` when the lookup fails: nothing is recorded, and the command keeps
/// running on the current pnpm. Recording the running pnpm unchecked could
/// pin a release every other contributor's switch refuses, and the next
/// command retries the lookup.
async fn mature_version_to_record(config: &Config, range: &str, running: &str) -> Option<String> {
    match config_deps::mature_pnpm_version_for_range(config, range, running).await {
        Ok(version) => Some(version),
        Err(error) => {
            global_warn(
                emit_warning_on_stderr,
                &format!(
                    "Skipped recording pnpm v{running} in pnpm-lock.yaml because it could not be checked against minimumReleaseAge: {}",
                    error_causes(&error),
                ),
            );
            None
        }
    }
}

/// Install the pinned pnpm and return it. `None` when the running pnpm
/// already is the pinned one, so there is nothing to switch to.
async fn install_switch_target(
    config: &'static Config,
    spec: &str,
    source: SwitchSource,
) -> miette::Result<Option<(String, InstalledEngine)>> {
    match source {
        SwitchSource::LockedEnv { env, version } => {
            if version == PNPM_VERSION {
                return Ok(None);
            }
            assert_release_is_installable(&version)?;
            let quiet = EventFilter::All.apply();
            let engine = Box::pin(install_engine_from_env::<CliReporter>(
                config,
                PackageManager::Pnpm,
                &env,
                &version,
            ))
            .await?;
            drop(quiet);
            Ok(Some((version, engine)))
        }
        SwitchSource::Resolve {
            env_root,
            frozen_lockfile,
            recorded_entries,
            locked_version,
        } => {
            install_resolved_switch_target(
                config,
                spec,
                &env_root,
                frozen_lockfile,
                recorded_entries,
                locked_version,
            )
            .await
        }
    }
}

/// No switch to perform, but the recorded entries are invalid, heal
/// them now or every later invocation re-resolves over the network. A
/// frozen lockfile cannot be written, and nothing is installed here, so
/// the repair waits for a run that may write.
async fn repair_recorded_entries(
    config: &'static Config,
    env_root: &EngineEnvRoot,
    spec: &str,
    version: &str,
    frozen_lockfile: bool,
    recorded_entries: RecordedEntries,
) -> miette::Result<()> {
    let EngineEnvRoot::Project(env_root) = env_root else {
        return Ok(());
    };
    match recorded_entries {
        RecordedEntries::Reuse => return Ok(()),
        RecordedEntries::Resync => {}
    }
    if frozen_lockfile {
        return Ok(());
    }
    config_deps::record_running_package_manager_pin(
        config,
        env_root,
        spec,
        version,
        frozen_lockfile,
        RecordedEntries::Resync,
    )
    .await?;
    Ok(())
}

async fn install_resolved_switch_target(
    config: &'static Config,
    spec: &str,
    env_root: &EngineEnvRoot,
    frozen_lockfile: bool,
    recorded_entries: RecordedEntries,
    locked_version: Option<String>,
) -> miette::Result<Option<(String, InstalledEngine)>> {
    let version = match locked_version.filter(|_| frozen_lockfile) {
        Some(locked) => locked,
        None => {
            config_deps::resolve_engine_version(config, "pnpm", spec).await?
                .ok_or_else(|| miette::miette!(r#"Cannot resolve pnpm version for "{}""#, spec))?
                .version
        }
    };
    if version == PNPM_VERSION {
        repair_recorded_entries(
            config,
            env_root,
            spec,
            &version,
            frozen_lockfile,
            recorded_entries,
        )
        .await?;
        return Ok(None);
    }
    assert_release_is_installable(&version)?;
    let _quiet = EventFilter::All.apply();
    let engine = Box::pin(install_engine_to_store::<CliReporter>(
        config,
        PackageManager::Pnpm,
        env_root,
        spec,
        &version,
        frozen_lockfile,
        recorded_entries,
    ))
    .await?;
    Ok(Some((version, engine)))
}

#[cfg(test)]
mod tests;
