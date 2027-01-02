use super::super::{
    approve_builds::ApproveBuildsArgs,
    dedupe::DedupeArgs,
    deploy::DeployArgs,
    dispatch::{
        CommandFuture,
        RunCtx,
        apply_update_config,
    },
    dispatch_script,
    env::{
        EnvArgs,
        EnvSubcommand,
    },
    fetch::FetchArgs,
    import::ImportArgs,
    install::{
        InstallArgs,
        resolve_bool_override,
    },
    link::LinkArgs,
    permissions::{
        ApproveArgs,
        CapabilitySelection,
        PermissionsArgs,
        PermissionsCommand,
        render_permissions,
        render_permissions_json,
    },
    pipelines::{
        DedupePipeline,
        DeployPipeline,
        InstallPipeline,
        PrunePipeline,
        apply_install_cli_config,
        derive_config_root,
        installed_project_config,
        keeps_project_lockfiles,
        warn_about_config_root,
    },
    prune::PruneArgs,
    rebuild::RebuildArgs,
    runtime::RuntimeArgs,
    script_override,
    unlink::UnlinkArgs,
};
use crate::cli_args::{
    dispatch_query::dedicated_subproject,
    listed_projects::listed_projects,
    permissions::{
        ListArgs,
        check_pending_permissions,
        check_projects_pending_permissions,
    },
    reporter::{
        CliReporter,
        selected_reporter,
    },
};
use miette::Context;
use pnpm_env_installer::ConfigDepsInstallMode;

pub(in super::super) fn deploy<'a>(
    ctx: &RunCtx<'a>,
    args: DeployArgs,
) -> miette::Result<CommandFuture<'a>> {
    let dir = ctx.locations.dir;
    // Ahead of the target validation, so a project with a `deploy` script
    // never has to name a target it does not deploy to.
    if let Some(run_args) = script_override::resolve_from_project(ctx, "deploy")? {
        return dispatch_script::run(ctx, run_args);
    }
    // Ahead of the config load, which probes the store location on disk.
    script_override::exit_on_deferred_rejection(ctx);
    args.reject_dry_run()?;
    let cfg = (ctx.loaders.config)()?;
    let reporter = selected_reporter();
    script_override::check_workspace_root_script(ctx, cfg, "deploy")?;
    apply_install_cli_config(cfg, &args.install_args);
    Ok(Box::pin(async move {
        let config_root = derive_config_root(&mut *cfg, dir, reporter)
            .wrap_err("derive workspace root and package manager policy")?;
        let pipeline = DeployPipeline { args, cfg, config_root };
        Box::pin(pipeline.run::<CliReporter>(dir)).await?;
        Ok(())
    }))
}

pub(in super::super) fn dedupe<'a>(
    ctx: &RunCtx<'a>,
    args: DedupeArgs,
) -> miette::Result<CommandFuture<'a>> {
    let dir = ctx.locations.dir;
    let manifest_path = ctx.locations.manifest_path;
    let cfg = (ctx.loaders.config)()?;
    let reporter = selected_reporter();
    Ok(Box::pin(async move {
        args.apply_cli_config(cfg);
        let config_root = derive_config_root(&mut *cfg, dir, reporter)
            .wrap_err("derive workspace root and package manager policy")?;
        let recursive_sort = cfg.sort;
        let dedupe = DedupePipeline {
            args,
            cfg,
            config_root,
            prefix: dir.to_path_buf(),
            manifest_path: manifest_path.to_path_buf(),
            recursive_sort,
        };
        Box::pin(dedupe.run::<CliReporter>()).await?;
        Ok(())
    }))
}

pub(in super::super) fn prune<'a>(
    ctx: &RunCtx<'a>,
    args: PruneArgs,
) -> miette::Result<CommandFuture<'a>> {
    let dir = ctx.locations.dir;
    let manifest_path = ctx.locations.manifest_path;
    let cfg = (ctx.loaders.config)()?;
    let reporter = selected_reporter();
    Ok(Box::pin(async move {
        let config_root = derive_config_root(&mut *cfg, dir, reporter)
            .wrap_err("derive workspace root and package manager policy")?;
        let recursive_sort = cfg.sort;
        let pipeline = PrunePipeline {
            args,
            cfg,
            config_root,
            prefix: dir.to_path_buf(),
            manifest_path: manifest_path.to_path_buf(),
            recursive_sort,
        };
        Box::pin(pipeline.run::<CliReporter>()).await?;
        Ok(())
    }))
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "shares the signature of the handlers `route` dispatches to, some of which fail"
)]
pub(in super::super) fn fetch<'a>(
    ctx: &RunCtx<'a>,
    args: FetchArgs,
) -> miette::Result<CommandFuture<'a>> {
    let ignore_pnpmfile = args.ignore_pnpmfile;
    let manifest_path = ctx.locations.manifest_path;
    let config = ctx.prepared_config_with(move |config| {
        config.ignore_pnpmfile |= ignore_pnpmfile;
    });
    Ok(Box::pin(async move {
        super::super::pipelines::run_fetch::<CliReporter>(args, config.await?, manifest_path).await
    }))
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "shares the signature of the handlers `route` dispatches to, some of which fail"
)]
pub(in super::super) fn import<'a>(
    ctx: &RunCtx<'a>,
    args: ImportArgs,
) -> miette::Result<CommandFuture<'a>> {
    let dir = ctx.locations.dir;
    let command_state = ctx.prepared_state(false);
    Ok(Box::pin(async move {
        let command_state = command_state.await?;
        let reporter = selected_reporter();
        warn_about_config_root(command_state.config, dir, reporter)?;
        args.run::<CliReporter>(command_state).await
    }))
}

pub(in super::super) fn link<'a>(
    ctx: &RunCtx<'a>,
    args: LinkArgs,
) -> miette::Result<CommandFuture<'a>> {
    let config = (ctx.loaders.config)()?;
    let dir = ctx.locations.dir;
    let cli_dir = ctx.locations.cli_dir.to_path_buf();
    let manifest_path = ctx.locations.manifest_path.to_path_buf();
    Ok(Box::pin(async move {
        apply_update_config(config, dir).await?;
        args.run::<CliReporter>(config, manifest_path, &cli_dir).await
    }))
}

pub(in super::super) fn unlink<'a>(
    ctx: &RunCtx<'a>,
    args: UnlinkArgs,
) -> miette::Result<CommandFuture<'a>> {
    let dir = ctx.locations.dir;
    let manifest_path = ctx.locations.manifest_path;
    let cfg = (ctx.loaders.config)()?;
    let reporter = selected_reporter();
    Ok(Box::pin(async move {
        let recursive_sort = cfg.sort;
        args.apply_cli_config(cfg);
        if !args.remove_links(cfg, dir, manifest_path, recursive_sort)? {
            return Ok(());
        }
        // Reinstall through the install-family pipeline, exactly as pnpm's
        // `unlink` delegates to its install handler, so `-r` / `--filter`
        // selection and per-project lockfiles apply. The reinstall forces a
        // fresh resolution so the removed `link:` overrides re-resolve from
        // the registry.
        let config_root = derive_config_root(&mut *cfg, dir, reporter)
            .wrap_err("derive workspace root and package manager policy")?;
        let pipeline = InstallPipeline {
            args: InstallArgs::for_reresolving_install(),
            cfg,
            config_root,
            prefix: dir.to_path_buf(),
            manifest_path: manifest_path.to_path_buf(),
            recursive_sort,
            require_lockfile: false,
            frozen_lockfile: false,
        };
        Box::pin(pipeline.run::<CliReporter>()).await?;
        Ok(())
    }))
}

pub(in super::super) fn rebuild<'a>(
    ctx: &RunCtx<'a>,
    mut args: RebuildArgs,
    command_name: &'static str,
) -> miette::Result<CommandFuture<'a>> {
    let dir = ctx.locations.dir;
    let manifest_path = ctx.locations.manifest_path;
    let cfg = (ctx.loaders.config)()?;
    if let Some(run_args) = script_override::resolve(ctx, cfg, command_name)? {
        return dispatch_script::run(ctx, run_args);
    }
    Ok(Box::pin(async move {
        apply_update_config(cfg, dir).await?;
        let recursive_sort = cfg.sort;
        let recursive_no_bail = !cfg.bail;
        args.pending = resolve_bool_override(args.pending, args.no_pending, cfg.pending);
        Box::pin(args.run_from_cli::<CliReporter>(
            cfg,
            dir.to_path_buf(),
            manifest_path.to_path_buf(),
            recursive_sort,
            recursive_no_bail,
        ))
        .await?;
        Ok(())
    }))
}

pub(in super::super) fn runtime<'a>(
    ctx: &RunCtx<'a>,
    args: RuntimeArgs,
) -> miette::Result<CommandFuture<'a>> {
    if args.global {
        let config = (ctx.loaders.global_packages_config)()?;
        let dir = ctx.locations.dir;
        return Ok(Box::pin(args.run_global::<CliReporter>(config, dir)));
    }
    let command_state = ctx.prepared_state(false);
    Ok(Box::pin(async move {
        let command_state = command_state.await?;
        args.run::<CliReporter>(command_state).await
    }))
}

// `pnpm env use` installs a runtime globally, so it takes the same
// global-config load `runtime set -g` does; `pnpm env list` only queries a
// mirror and needs no install pipeline at all.
pub(in super::super) fn env<'a>(
    ctx: &RunCtx<'a>,
    args: EnvArgs,
) -> miette::Result<CommandFuture<'a>> {
    let config = (ctx.loaders.global_packages_config)()?;
    let dir = ctx.locations.dir;
    Ok(match args.subcommand::<CliReporter>(config)? {
        EnvSubcommand::Use { package_name } => {
            Box::pin(EnvArgs::run_use::<CliReporter>(package_name, config, dir))
        }
        EnvSubcommand::Remove { versions } => {
            Box::pin(async move { EnvArgs::run_remove::<CliReporter>(&versions, config, dir) })
        }
        EnvSubcommand::List { version_spec } => Box::pin(async move {
            pnpm_diagnostics::println!("{}", EnvArgs::run_list(version_spec, config).await?);
            Ok(())
        }),
    })
}

pub(in super::super) fn permissions<'a>(
    ctx: &RunCtx<'a>,
    args: PermissionsArgs,
) -> miette::Result<CommandFuture<'a>> {
    match args.command {
        Some(PermissionsCommand::Approve(args)) => approve(ctx, args),
        Some(PermissionsCommand::List(args)) => Ok(list_permissions(ctx, args)),
        Some(PermissionsCommand::Check) => Ok(check_permissions(ctx)),
        None => Ok(list_permissions(ctx, ListArgs::default())),
    }
}

fn check_permissions<'a>(ctx: &RunCtx<'a>) -> CommandFuture<'a> {
    let recursive = ctx.workspace.recursive;
    let recursive_from_command_line = ctx.workspace.recursive_from_command_line;
    let config = ctx.prepared_config();
    let dir = ctx.locations.dir;
    let manifest_path = ctx.locations.manifest_path;
    let manifest_dir = manifest_path.parent().unwrap_or(dir);
    Box::pin(async move {
        let config = config.await?;
        let Some(workspace_root) =
            config.workspace_dir.as_deref().filter(|_| keeps_project_lockfiles(config))
        else {
            return check_pending_permissions(config, manifest_dir);
        };
        let recursive =
            recursive && !dedicated_subproject(config, manifest_dir, recursive_from_command_line);
        let projects = listed_projects(config, manifest_dir, recursive)?;
        check_projects_pending_permissions(config, workspace_root, &projects)
    })
}

fn list_permissions<'a>(ctx: &RunCtx<'a>, args: ListArgs) -> CommandFuture<'a> {
    let load_config = ctx.loaders.config;
    let dir = ctx.locations.dir;
    let manifest_path = ctx.locations.manifest_path;
    let manifest_dir = manifest_path.parent().unwrap_or(dir);
    Box::pin(async move {
        let config = load_config()?;
        let mode = if args.json {
            ConfigDepsInstallMode::Preview
        } else {
            ConfigDepsInstallMode::Bootstrap
        };
        Box::pin(crate::config_deps::prepare_config::<CliReporter>(config, dir, mode)).await?;
        let config = installed_project_config(config, manifest_path);
        if args.json {
            pnpm_diagnostics::println!("{}", render_permissions_json(config, manifest_dir, &args)?);
        } else {
            let selection = CapabilitySelection::of(&args.capabilities);
            pnpm_diagnostics::print!("{}", render_permissions(config, &selection, &args.statuses)?);
        }
        Ok(())
    })
}

pub(in super::super) fn approve<'a>(
    ctx: &RunCtx<'a>,
    args: ApproveArgs,
) -> miette::Result<CommandFuture<'a>> {
    if args.global {
        let config = (ctx.loaders.global_packages_config)()?;
        let dir = ctx.locations.dir;
        let manifest_path = ctx.locations.manifest_path;
        return Ok(Box::pin(args.run::<CliReporter>(dir, config, manifest_path)));
    }
    let config = ctx.prepared_config();
    let dir = ctx.locations.dir;
    let manifest_path = ctx.locations.manifest_path;
    Ok(Box::pin(async move {
        let config = installed_project_config(config.await?, manifest_path);
        Box::pin(args.run::<CliReporter>(dir, config, manifest_path)).await
    }))
}

pub(in super::super) fn approve_builds<'a>(
    ctx: &RunCtx<'a>,
    args: ApproveBuildsArgs,
) -> miette::Result<CommandFuture<'a>> {
    approve(ctx, args.into_approve_args())
}
