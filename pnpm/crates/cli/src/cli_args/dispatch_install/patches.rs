use super::{
    super::{
        dispatch::{
            CommandFuture,
            RunCtx,
        },
        install::InstallArgs,
        pipelines::{
            installed_project_config,
            keeps_project_lockfiles,
            run_dedicated_lockfile_workspace_install,
        },
    },
    EditArgs,
    PatchArgs,
    PatchCommitArgs,
    PatchRemoveArgs,
};
use crate::{
    cli_args::reporter::CliReporter,
    state::State,
};
use indexmap::IndexMap;
use miette::Context;
use pnpm_config::Config;
use std::path::Path;

#[expect(
    clippy::unnecessary_wraps,
    reason = "shares the signature of the handlers `route` dispatches to, some of which fail"
)]
pub(in super::super) fn edit<'a>(
    ctx: &RunCtx<'a>,
    args: EditArgs,
) -> miette::Result<CommandFuture<'a>> {
    let config = ctx.prepared_config();
    let manifest_path = ctx.locations.manifest_path;
    Ok(Box::pin(async move {
        let config = installed_project_config(config.await?, manifest_path);
        let command_state = State::init(manifest_path.to_path_buf(), config, true)
            .wrap_err("initialize the state")?;
        Box::pin(args.run::<CliReporter>(command_state)).await
    }))
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "shares the signature of the handlers `route` dispatches to, some of which fail"
)]
pub(in super::super) fn patch<'a>(
    ctx: &RunCtx<'a>,
    args: PatchArgs,
) -> miette::Result<CommandFuture<'a>> {
    let config = ctx.prepared_config();
    let dir = ctx.locations.dir;
    let manifest_path = ctx.locations.manifest_path;
    Ok(Box::pin(async move {
        let config = installed_project_config(config.await?, manifest_path);
        let command_state = State::init(manifest_path.to_path_buf(), config, false)
            .wrap_err("initialize the state")?;
        Box::pin(args.run::<CliReporter>(dir, command_state)).await?;
        Ok(())
    }))
}

async fn run_reresolving_install(
    dir: &Path,
    manifest_path: &Path,
    config: &Config,
    patched_dependencies: IndexMap<String, String>,
) -> miette::Result<()> {
    let mut config = config.clone();
    config.patched_dependencies = Some(patched_dependencies);
    let dedicated_workspace_dir =
        keeps_project_lockfiles(&config).then(|| config.workspace_dir.clone()).flatten();
    config.workspace_dir.get_or_insert_with(|| dir.to_path_buf());
    let config = Config::leak(config);
    let args = InstallArgs::for_reresolving_install();
    if let Some(workspace_dir) = dedicated_workspace_dir {
        let http_client =
            State::new_http_client(config).wrap_err("initialize the install network")?;
        return run_dedicated_lockfile_workspace_install::<CliReporter>(
            &args,
            config,
            &workspace_dir,
            http_client,
        )
        .await;
    }
    let state =
        State::init(manifest_path.to_path_buf(), config, false).wrap_err("initialize the state")?;
    Box::pin(args.run::<CliReporter>(state)).await
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "shares the signature of the handlers `route` dispatches to, some of which fail"
)]
pub(in super::super) fn patch_commit<'a>(
    ctx: &RunCtx<'a>,
    args: PatchCommitArgs,
) -> miette::Result<CommandFuture<'a>> {
    let dir = ctx.locations.dir;
    let manifest_path = ctx.locations.manifest_path;
    let config = ctx.prepared_config();
    Ok(Box::pin(async move {
        let config = config.await?;
        let state = State::init(
            manifest_path.to_path_buf(),
            installed_project_config(config, manifest_path),
            false,
        )
        .wrap_err("initialize the state")?;
        if let Some(patched_dependencies) = Box::pin(args.run::<CliReporter>(dir, state)).await? {
            Box::pin(run_reresolving_install(dir, manifest_path, config, patched_dependencies))
                .await?;
        }
        Ok(())
    }))
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "shares the signature of the handlers `route` dispatches to, some of which fail"
)]
pub(in super::super) fn patch_remove<'a>(
    ctx: &RunCtx<'a>,
    args: PatchRemoveArgs,
) -> miette::Result<CommandFuture<'a>> {
    let dir = ctx.locations.dir;
    let manifest_path = ctx.locations.manifest_path;
    let config = ctx.prepared_config();
    Ok(Box::pin(async move {
        let config = config.await?;
        let state = State::init(
            manifest_path.to_path_buf(),
            patch_state_config(config, manifest_path),
            false,
        )
        .wrap_err("initialize the state")?;
        let patched_dependencies = args.run(dir, &state)?;
        Box::pin(run_reresolving_install(dir, manifest_path, config, patched_dependencies)).await?;
        Ok(())
    }))
}

/// The workspace config with the modules directory of the active project,
/// where `pnpm patch` records its edit directories.
fn patch_state_config(config: &'static Config, manifest_path: &Path) -> &'static Config {
    let modules_dir = &installed_project_config(config, manifest_path).modules_dir;
    if *modules_dir == config.modules_dir {
        return config;
    }
    let mut config = config.clone();
    config.modules_dir.clone_from(modules_dir);
    Config::leak(config)
}
