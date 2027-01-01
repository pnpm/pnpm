pub(super) use maintenance::{
    approve,
    approve_builds,
    dedupe,
    deploy,
    env,
    fetch,
    import,
    link,
    permissions,
    prune,
    rebuild,
    runtime,
    unlink,
};
pub(super) use patches::{
    edit,
    patch,
    patch_commit,
    patch_remove,
};
pub(super) use pipeline::{
    install_test,
    pipeline,
};

use super::{
    add::{
        AddArgs,
        apply_allow_build,
    },
    approve_builds::ApprovalStore,
    ci::CiArgs,
    create::CreateArgs,
    dispatch::{
        CommandFuture,
        RunCtx,
        apply_global_update_config,
    },
    dlx::DlxArgs,
    global,
    install::{
        InstallArgs,
        InstallCommandArgs,
        preview::{
            AddPreview,
            InstallPreview,
        },
    },
    pipelines::{
        AddPipeline,
        InstallPipeline,
        RemovePipeline,
        UpdatePipeline,
        apply_install_cli_config,
        derive_config_root,
        ensure_project_manifest,
    },
    remove::RemoveArgs,
    reporter::{
        ReporterType,
        reporter_emit,
    },
    runtime_build_peers::add_node_peers_for_project_runtime,
    update::UpdateArgs,
    update_notifier,
    workspace_option::workspace_link_root,
};
use crate::{
    cli_args::{
        add::AddRequest,
        reporter::{
            CliReporter,
            selected_reporter,
        },
    },
    engine_pm::selector::tool_install_selector,
    package_specifier::{
        EcosystemPackageSpecifier,
        PackageSpecifierPlan,
        take_crate_groups,
    },
};
use miette::Context;
use pnpm_config::Config;
use pnpm_resolving_parse_wanted_dependency::parse_wanted_dependency;
use pnpm_tool_protocol::{
    CrateToolRequest,
    strip_tool_protocol,
};
use std::path::{
    Path,
    PathBuf,
};

pub(super) fn add<'a>(ctx: &RunCtx<'a>, mut args: AddArgs) -> miette::Result<CommandFuture<'a>> {
    if args.target.global {
        return add_global(ctx, args);
    }
    let ecosystem_packages = route_package_specifiers(&mut args)?;
    let config_dependencies = args.parse_config_dependencies()?;
    let dir = ctx.locations.dir;
    let cli_dir = ctx.locations.cli_dir;
    let manifest_path = ctx.locations.manifest_path;
    let cfg = (ctx.loaders.config)()?;
    let reporter = selected_reporter();
    Ok(Box::pin(async move {
        let (config_root, recursive_sort) =
            prepare_add_config(&args, cfg, dir, cli_dir, reporter, config_dependencies.is_none())?;
        let preview = args.install.preview.report.clone();
        let update_check = if preview.is_none() {
            update_notifier::spawn(cfg, reporter_emit(reporter))
        } else {
            None
        };
        let added = Box::pin(
            AddPipeline {
                args,
                cfg,
                config_root,
                prefix: dir.to_path_buf(),
                manifest_path: manifest_path.to_path_buf(),
                recursive_sort,
                config_dependencies,
                ecosystem_packages,
            }
            .run::<CliReporter>(),
        )
        .await;
        update_notifier::settle(update_check);
        added?;
        if let Some(preview) = preview {
            preview.print();
        }
        Ok(())
    }))
}

/// Resolve each selector to the spelling its ecosystem's add path reads,
/// leaving the npm ones in [`AddArgs::package_names`] and returning the rest.
fn route_package_specifiers(args: &mut AddArgs) -> miette::Result<Vec<EcosystemPackageSpecifier>> {
    let package_names = std::mem::take(&mut args.package_names);
    let mut plan = if args.dependency_options.save_tool() {
        PackageSpecifierPlan::parse_crates_as_tools(package_names)?
    } else {
        PackageSpecifierPlan::parse(package_names)?
    };
    // A global add installs the toolchain itself rather than pinning a
    // project, and takes `rust` from the selectors on its own.
    if !args.target.global {
        plan.take_rust_toolchains()?;
    }
    check_specifier_combination(args, &plan)?;
    if args.install.preview.dry_run {
        if !plan.ecosystem_packages.is_empty() {
            miette::bail!("pnpm add --dry-run only supports package manifest dependencies");
        }
        args.install.preview.report = Some(AddPreview::default());
    }
    if args.dependency_options.save_tool() {
        check_tool_selectors(&plan)?;
    } else {
        reject_aliased_crate_tools(&plan)?;
    }
    args.package_names = plan.node_packages;
    Ok(plan.ecosystem_packages)
}

/// Apply the add's settings to the config and derive its root. Returns the
/// config root and the `sort` setting as it stood before the command-line
/// settings applied.
fn prepare_add_config(
    args: &AddArgs,
    cfg: &mut Config,
    dir: &Path,
    cli_dir: &Path,
    reporter: ReporterType,
    plain_dependencies: bool,
) -> miette::Result<(PathBuf, bool)> {
    // Before `apply_allow_build` persists anything: a `--workspace` add
    // that cannot run must leave `pnpm-workspace.yaml` untouched.
    workspace_link_root(args.target.workspace, cfg.workspace_dir.as_deref())?;
    let recursive_sort = cfg.sort;
    if plain_dependencies {
        args.check_workspace_root(cfg, dir, cli_dir)?;
    }
    args.install.lockfile_dir.apply_to(cfg, dir);
    args.apply_cli_config(cfg);
    if args.install.preview.dry_run {
        super::add::allow_build::validate_allow_build(cfg, &args.install.allow_build)?;
        let root = super::pipelines::preview_config_root(cfg, dir, reporter)?;
        return Ok((root, recursive_sort));
    }
    let config_root = derive_config_root(&mut *cfg, dir, reporter)
        .wrap_err("derive workspace root and package manager policy")?;
    // `allowBuilds` is persisted to `pnpm-workspace.yaml`, which stays
    // at the workspace root even when `lockfileDir` moved the config
    // root elsewhere.
    let allow_build_root = cfg.workspace_dir.clone().unwrap_or_else(|| config_root.clone());
    apply_allow_build(cfg, &args.install.allow_build, ApprovalStore::Workspace(&allow_build_root))?;
    if !cfg.recursive
        && !args.target.config
        && let Some(node_range) = added_node_runtime(&args.package_names)
    {
        let added = add_node_peers_for_project_runtime(cfg, &allow_build_root, dir, &node_range)?;
        added.apply_to(cfg);
        added.report();
    }
    Ok((config_root, recursive_sort))
}

/// The version range of the Node.js runtime among `requests`, which
/// [`tool_install_selector`] spells out for a bare `node@<range>`. The last
/// `node` request is the one the manifest keeps.
fn added_node_runtime(requests: &[AddRequest]) -> Option<String> {
    let parsed = requests
        .iter()
        .map(|request| match tool_install_selector(request.selector()) {
            Some(selector) if request.may_name_a_tool() => selector,
            _ => request.selector().to_string(),
        })
        .map(|selector| parse_wanted_dependency(&selector))
        .rfind(|parsed| parsed.alias.as_deref() == Some("node"))?;
    strip_tool_protocol(parsed.bare_specifier.as_deref()?).map(str::trim).map(str::to_string)
}

fn add_global<'a>(ctx: &RunCtx<'a>, mut args: AddArgs) -> miette::Result<CommandFuture<'a>> {
    // A comma groups what a global add installs together, so the crates are
    // taken as groups before the selectors are read one by one.
    let (crates, others) = take_crate_groups(std::mem::take(&mut args.package_names))?;
    args.package_names = others;
    route_package_specifiers(&mut args)?;
    let config = (ctx.loaders.global_packages_config)()?;
    args.install.lockfile_dir.apply_to_global(config)?;
    args.apply_cli_config(config);
    let dir = ctx.locations.dir;
    let reporter = selected_reporter();
    Ok(Box::pin(async move {
        apply_global_update_config(config).await?;
        let update_check = update_notifier::spawn(config, reporter_emit(reporter));
        let installed = Box::pin(args.run_global::<CliReporter>(config, &crates, dir)).await;
        update_notifier::settle(update_check);
        installed
    }))
}

/// Reject the flag and specifier combinations `pnpm add` cannot honour.
///
/// Checked up front: `AddPipeline::run` scaffolds a `package.json`
/// through `State::init`, and an invalid selector must be rejected
/// before that.
fn check_specifier_combination(args: &AddArgs, plan: &PackageSpecifierPlan) -> miette::Result<()> {
    if args.dependency_options.save_build() && !plan.has_cargo() {
        return Err(miette::miette!("--save-build requires at least one Cargo dependency"));
    }
    if args.target.workspace && (plan.has_cargo() || plan.has_python()) {
        return Err(miette::miette!(
            "--workspace cannot be combined with Cargo or Python dependencies"
        ));
    }
    if args.target.workspace && args.target.config {
        return Err(miette::miette!("`pnpm add --config` cannot be combined with --workspace."));
    }
    if args.target.config && plan.has_rust_toolchain() {
        return Err(miette::miette!("The Rust toolchain cannot be a configuration dependency"));
    }
    check_non_npm_targets(args, plan)
}

/// A Python specifier has no global install, and neither it nor a Cargo one
/// has a configuration-dependency form, however its selector spelled it.
fn check_non_npm_targets(args: &AddArgs, plan: &PackageSpecifierPlan) -> miette::Result<()> {
    if args.dependency_options.save_tool()
        && (args.target.global || args.target.config || args.target.workspace)
    {
        return Err(miette::miette!(
            "--save-tool cannot be combined with --global, --config, or --workspace"
        ));
    }
    if args.target.global && plan.has_python() {
        return Err(miette::miette!("Python dependencies cannot be installed globally"));
    }
    if args.target.config {
        if plan.has_cargo() {
            return Err(miette::miette!("Cargo dependencies cannot be configuration dependencies"));
        }
        if plan.has_python() {
            return Err(miette::miette!(
                "Python dependencies cannot be configuration dependencies"
            ));
        }
    }
    Ok(())
}

pub(super) fn update<'a>(ctx: &RunCtx<'a>, args: UpdateArgs) -> miette::Result<CommandFuture<'a>> {
    if args.selection.global {
        let config = (ctx.loaders.global_packages_config)()?;
        args.install.lockfile_dir.apply_to_global(config)?;
        args.apply_cli_config(config);
        return Ok(Box::pin(async move {
            apply_global_update_config(config).await?;
            Box::pin(args.run_global::<CliReporter>(config)).await
        }));
    }
    let dir = ctx.locations.dir;
    let manifest_path = ctx.locations.manifest_path;
    let cfg = (ctx.loaders.config)()?;
    let reporter = selected_reporter();
    Ok(Box::pin(async move {
        let recursive_sort = cfg.sort;
        args.install.lockfile_dir.apply_to(cfg, dir);
        args.apply_cli_config(cfg);
        let config_root = derive_config_root(&mut *cfg, dir, reporter)
            .wrap_err("derive workspace root and package manager policy")?;
        let pipeline = UpdatePipeline {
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

pub(super) fn remove<'a>(ctx: &RunCtx<'a>, args: RemoveArgs) -> miette::Result<CommandFuture<'a>> {
    if args.global {
        remove_global(ctx, &args)?;
        return Ok(Box::pin(std::future::ready(Ok(()))));
    }
    let dir = ctx.locations.dir;
    let manifest_path = ctx.locations.manifest_path;
    let cfg = (ctx.loaders.config)()?;
    let reporter = selected_reporter();
    Ok(Box::pin(async move {
        let recursive_sort = cfg.sort;
        args.lockfile_dir.apply_to(cfg, dir);
        args.apply_cli_config(cfg);
        let config_root = derive_config_root(&mut *cfg, dir, reporter)
            .wrap_err("derive workspace root and package manager policy")?;
        let pipeline = RemovePipeline {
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

/// Whether the command driving the install pipeline is one pnpm checks for
/// a newer pnpm on. `pnpm ci` and `pnpm install-test` run the same pipeline
/// but are their own commands, and pnpm only checks on `install` and `add`.
#[derive(Debug, Clone, Copy)]
enum UpdateCheckPolicy {
    Run,
    Skip,
}

pub(super) fn install<'a>(
    ctx: &RunCtx<'a>,
    InstallCommandArgs { mut args, json }: InstallCommandArgs,
) -> miette::Result<CommandFuture<'a>> {
    if json {
        args.materialization.entry_mode =
            super::install::InstallEntryMode::JsonPreview(InstallPreview::default());
        return install_with_update_check(ctx, args, UpdateCheckPolicy::Skip);
    }
    install_with_update_check(ctx, args, UpdateCheckPolicy::Run)
}

fn install_with_update_check<'a>(
    ctx: &RunCtx<'a>,
    args: InstallArgs,
    update_check_policy: UpdateCheckPolicy,
) -> miette::Result<CommandFuture<'a>> {
    let preview = args.materialization.entry_mode.preview().cloned();
    let install = install_with_config(ctx, args, update_check_policy)?;
    Ok(Box::pin(async move {
        install.await?;
        if let Some(preview) = preview {
            preview.print();
        }
        Ok(())
    }))
}

fn prepare_install_root(
    args: &InstallArgs,
    cfg: &mut Config,
    dir: &Path,
    reporter: ReporterType,
) -> miette::Result<PathBuf> {
    if args.materialization.entry_mode.preview().is_some() {
        super::add::allow_build::validate_allow_build(cfg, args.allow_build())?;
        return super::pipelines::preview_config_root(cfg, dir, reporter);
    }
    let root = derive_config_root(cfg, dir, reporter)
        .wrap_err("derive workspace root and package manager policy")?;
    let allow_build_root = cfg.workspace_dir.clone().unwrap_or_else(|| root.clone());
    apply_allow_build(cfg, args.allow_build(), ApprovalStore::Workspace(&allow_build_root))?;
    Ok(root)
}

fn install_with_config<'a>(
    ctx: &RunCtx<'a>,
    args: InstallArgs,
    update_check_policy: UpdateCheckPolicy,
) -> miette::Result<CommandFuture<'a, &'static Config>> {
    let dir = ctx.locations.dir;
    let manifest_path = ctx.locations.manifest_path;
    let cfg = (ctx.loaders.config)()?;
    ensure_project_manifest(cfg, manifest_path)?;
    let reporter = selected_reporter();
    Ok(Box::pin(async move {
        // Applied between `config()` and `State::init`, while
        // the loaded `Config` is still mutable through
        // `Config::leak`'s `&'static mut Config` return. How
        // each `--flag` / `--no-flag` pair beats the configured
        // value is `resolve_bool_override`'s contract.
        let recursive_sort = cfg.sort;
        args.lockfile.directory.apply_to(cfg, dir);
        apply_install_cli_config(cfg, &args);
        let frozen_lockfile = args.effective_frozen_lockfile(cfg);
        let require_lockfile = frozen_lockfile;
        let config_root = prepare_install_root(&args, cfg, dir, reporter)?;
        let update_check = match update_check_policy {
            UpdateCheckPolicy::Run => update_notifier::spawn(cfg, reporter_emit(reporter)),
            UpdateCheckPolicy::Skip => None,
        };
        // Resolve + install configurational dependencies, then
        // run their `updateConfig` plugin hooks, before the main
        // install. The env lockfile must land at the top of
        // `pnpm-lock.yaml` before `State::init` loads the wanted
        // lockfile, and `updateConfig` must mutate `cfg` (still
        // `&'static mut`) before it's frozen and the install reads it.
        let pipeline = InstallPipeline {
            args,
            cfg,
            config_root,
            prefix: dir.to_path_buf(),
            manifest_path: manifest_path.to_path_buf(),
            recursive_sort,
            require_lockfile,
            frozen_lockfile,
        };
        let installed = Box::pin(pipeline.run_with_config::<CliReporter>()).await;
        update_notifier::settle(update_check);
        installed
    }))
}

pub(super) fn ci<'a>(ctx: &RunCtx<'a>, args: CiArgs) -> miette::Result<CommandFuture<'a>> {
    let mut install_args = args.install_args;
    install_args.lockfile.frozen = true;
    install_args.lockfile.no_frozen = false;
    install_args.materialization.entry_mode =
        crate::cli_args::install::InstallEntryMode::CleanInstall;

    install_with_update_check(ctx, install_args, UpdateCheckPolicy::Skip)
}

pub(super) fn dlx<'a>(ctx: &RunCtx<'a>, args: DlxArgs) -> miette::Result<CommandFuture<'a>> {
    let dir = ctx.locations.cli_dir;
    let config = (ctx.loaders.dlx_config)()?;
    Ok(Box::pin(args.run::<CliReporter>(dir, config)))
}

pub(super) fn create<'a>(ctx: &RunCtx<'a>, args: CreateArgs) -> miette::Result<CommandFuture<'a>> {
    let dir = ctx.locations.cli_dir;
    let config = (ctx.loaders.dlx_config)()?;
    Ok(Box::pin(args.run::<CliReporter>(dir, config)))
}

fn remove_global(ctx: &RunCtx<'_>, args: &RemoveArgs) -> miette::Result<()> {
    let config = (ctx.loaders.global_packages_config)()?;
    args.lockfile_dir.apply_to_global(config)?;
    global::handle_global_remove::<CliReporter>(config, &args.package_names)?;
    Ok(())
}

mod maintenance;

mod pipeline;

mod patches;

/// `--save-tool` adds npm packages and the selectors whose protocol names a
/// tool, not the packages of other ecosystems.
fn check_tool_selectors(plan: &PackageSpecifierPlan) -> miette::Result<()> {
    if plan.ecosystem_packages.is_empty() {
        return Ok(());
    }
    Err(miette::miette!("--save-tool cannot add pypi: packages or the Rust toolchain"))
}

/// Without `--save-tool`, a crate is a Cargo dependency, so an alias cannot
/// turn it into a tool.
fn reject_aliased_crate_tools(plan: &PackageSpecifierPlan) -> miette::Result<()> {
    let aliased = plan.node_packages
        .iter()
        .map(AddRequest::selector)
        .find_map(CrateToolRequest::from_selector);
    match aliased {
        Some((_, request)) => {
            let name = request.name;
            Err(miette::miette!(
                help = "Run `pnpm add --save-tool crate:<name>` to add a crate as a tool.",
                "crate {name} is named under an alias, which only --save-tool accepts",
            ))
        }
        None => Ok(()),
    }
}
