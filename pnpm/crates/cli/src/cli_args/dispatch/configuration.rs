use super::{
    CliArgs,
    CliCommand,
    Config,
    ConfigWarnings,
    Context,
    DefaultReporterSetup,
    Host,
    IntoDiagnostic,
    Path,
    PathBuf,
    ReporterType,
    SummaryScope,
    configure_default_reporter,
    configure_max_log_level,
    default_pnpm_home_dir,
    now_millis,
    prepare_config,
    seed_config,
    warn_shared_workspace_lockfile_outside_workspace,
};
use crate::{
    cli_args::reporter::CliReporter,
    config_overrides::ConfigOverrides,
};
use pnpm_config::CommandTarget;
use pnpm_hooks::PnpmfileHooks;
use pnpm_workspace_projects_filter::{
    InvalidDependencySelector,
    split_dependency_selector,
};
use std::sync::Arc;

/// The directories a run is anchored at.
pub(super) struct RunAnchors {
    /// The canonicalized `--dir`.
    pub(super) dir: PathBuf,
    pub(super) cli_dir: PathBuf,
    pub(super) manifest_path: PathBuf,
    /// Where a `-g` install loads its config from. A `-g` install is
    /// isolated from the caller's project: pnpm runs it with `cwd` = the
    /// pnpm home dir, so a project `.npmrc` cannot influence the network /
    /// TLS / registry decisions of a *global* install. Mirror that by
    /// anchoring the global-install config at the pnpm home (resolved from
    /// `PNPM_HOME` / platform defaults, never the project). Falls back to
    /// the `--dir` anchor when the home can't be determined, the global
    /// command then fails at the missing-global-bin-dir check regardless.
    pub(super) global_config: PathBuf,
}

impl RunAnchors {
    /// Canonicalize `--dir` so the bunyan-envelope `prefix` emitted by the
    /// reporter is the same absolute, symlink-resolved path that
    /// `@pnpm/cli.default-reporter` derives via `process.cwd()`. Without
    /// this, a default `--dir=.` leaves `prefix` as `"."`, the reporter
    /// never matches it against its `cwd`, and every progress / stats line
    /// gets a redundant `.` path prefix prepended. The resolved path
    /// becomes `config.dir` (used as the install `lockfileDir`, threaded
    /// into every event's `prefix`).
    pub(super) fn resolve(args: &CliArgs) -> miette::Result<Self> {
        let dir = pnpm_fs::canonicalize_preserving_mapped_drive(&args.paths.dir)
            .into_diagnostic()
            .wrap_err_with(|| {
                format!("canonicalizing the `--dir` argument: {}", args.paths.dir.display())
            })?;
        let cli_dir = if args.paths.dir_from_command_line {
            dir.clone()
        } else {
            std::env::current_dir()
                .and_then(|cwd| pnpm_fs::canonicalize_preserving_mapped_drive(&cwd))
                .unwrap_or_else(|_| dir.clone())
        };
        let manifest_path = pnpm_workspace::project_manifest_path(&dir);
        let global_config = default_pnpm_home_dir::<Host>().unwrap_or_else(|| dir.clone());
        Ok(RunAnchors { dir, cli_dir, manifest_path, global_config })
    }
}

/// What the command line settles before any config is loaded, and when
/// the run began.
pub(super) struct RunSetup {
    pub(super) started_at: u128,
    pub(super) is_install_family: bool,
    pub(super) print_json_errors: bool,
    pub(super) recursive_by_default: bool,
    pub(super) summary_scope: SummaryScope,
    pub(super) reports_scope: bool,
    pub(super) uses_stderr_reporter: bool,
}

impl RunSetup {
    pub(super) fn of(args: &CliArgs) -> Self {
        RunSetup {
            started_at: now_millis(),
            is_install_family: matches!(
                &args.command,
                CliCommand::Add(_)
                    | CliCommand::Update(_)
                    | CliCommand::Remove(_)
                    | CliCommand::Install(_)
                    | CliCommand::InstallTest(_)
                    | CliCommand::Ci(_)
                    | CliCommand::Dlx(_)
                    | CliCommand::Link(_)
                    | CliCommand::Import(_)
                    | CliCommand::Dedupe(_)
                    | CliCommand::Deploy(_)
                    | CliCommand::Prune(_)
                    | CliCommand::Fetch(_)
                    | CliCommand::Unlink(_)
                    | CliCommand::Create(_)
                    | CliCommand::Runtime(_)
                    // `rebuild` drives the frozen-install pipeline and emits
                    // the same progress events, so it shares the `Done in ...`
                    // footer.
                    | CliCommand::Rebuild(_)
                    | CliCommand::Rb(_)
                    | CliCommand::PatchCommit(_)
                    | CliCommand::PatchRemove(_),
            ),
            print_json_errors: args.command.prints_json_errors(),
            recursive_by_default: args.command.recursive_by_default(),
            summary_scope: args.command.default_reporter_summary_scope(),
            reports_scope: args.command.reports_scope(args.workspace.recursive),
            uses_stderr_reporter: args.command.uses_stderr_reporter(),
        }
    }
}

/// Where a command's config is loaded from, and what that command does
/// with the package store.
#[derive(Clone, Copy)]
pub(super) struct ConfigTarget<'a> {
    pub(super) anchor: &'a Path,
    pub(super) is_global: bool,
    pub(super) command_target: CommandTarget,
    pub(super) store_use: StoreUse,
    pub(super) warnings: crate::cli_args::config_warnings::ConfigWarnings,
}

/// How a command uses the package store, which decides whether its config
/// load places the default store. Placing it probes for hardlink support
/// by writing a temporary file into the project directory, and file
/// watchers such as the Nx daemon pick that write up.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StoreUse {
    /// The command reads or writes the store.
    Opens,
    /// The command touches the store only to install the project's
    /// `configDependencies` before it runs the `updateConfig` hooks.
    ConfigDependencies,
    /// The command never touches the store.
    Never,
}

fn talks_only_to_the_registry(command: &CliCommand) -> bool {
    matches!(
        command,
        CliCommand::Access(_)
            | CliCommand::Bugs(_)
            | CliCommand::Deprecate(_)
            | CliCommand::DistTag(_)
            | CliCommand::Docs(_)
            | CliCommand::Login(_)
            | CliCommand::Logout(_)
            | CliCommand::Owner(_)
            | CliCommand::Ping(_)
            | CliCommand::Profile(_)
            | CliCommand::Repo(_)
            | CliCommand::Search(_)
            | CliCommand::Star(_)
            | CliCommand::Stars(_)
            | CliCommand::Team(_)
            | CliCommand::Undeprecate(_)
            | CliCommand::Unpublish(_)
            | CliCommand::Unstar(_)
            | CliCommand::Whoami(_),
    )
}

impl StoreUse {
    /// A command missing from these lists only pays for an unneeded probe.
    pub(super) fn of(command: &CliCommand) -> Self {
        match command {
            CliCommand::View(_)
            | CliCommand::Config(_)
            | CliCommand::Get(_)
            | CliCommand::Set(_)
            | CliCommand::Root(_)
            | CliCommand::Prefix(_)
            | CliCommand::Bin(_) => StoreUse::Never,
            command if talks_only_to_the_registry(command) => StoreUse::Never,
            CliCommand::Exec(_)
            | CliCommand::Run(_)
            | CliCommand::Test(_)
            | CliCommand::Start(_)
            | CliCommand::Stop(_)
            | CliCommand::Restart(_)
            | CliCommand::External(_) => StoreUse::ConfigDependencies,
            _ => StoreUse::Opens,
        }
    }

    /// Load the command's config through `load`, whose argument says
    /// whether to place the store. A config loaded without placing it is
    /// loaded again with it placed when the command turns out to need it.
    pub(super) fn load<Error>(
        self,
        mut load: impl FnMut(bool) -> Result<Config, Error>,
    ) -> Result<Config, Error> {
        let config = load(self == StoreUse::Opens)?;
        if config.skip_store_dir_resolution && self.needs_store_placed(&config) {
            return load(true);
        }
        Ok(config)
    }

    fn needs_store_placed(self, config: &Config) -> bool {
        match self {
            StoreUse::Opens => true,
            StoreUse::ConfigDependencies => config.config_dependencies
                .as_ref()
                .is_some_and(|deps| !deps.is_empty()),
            StoreUse::Never => false,
        }
    }
}

/// `--recursive` / `--filter` / `--filter-prod` / `--workspace-root` are
/// CLI-only upstream (not `.npmrc` / yaml keys), so the global flags are
/// threaded in here. Mirrors pnpm's `Config.recursive` / `.filter` /
/// `.filterProd` / `.workspaceRoot`.
pub(super) struct ProjectSelectors<'a> {
    pub(super) recursive: bool,
    pub(super) recursive_from_command_line: bool,
    pub(super) no_recursive_from_command_line: bool,
    pub(super) recursive_by_default_command: bool,
    pub(super) filter: &'a [String],
    pub(super) filter_prod: &'a [String],
    pub(super) filter_order: &'a [pnpm_config::FilterSource],
    pub(super) workspace_root: bool,
}

pub(super) fn apply_project_selectors(
    cfg: &mut Config,
    selectors: &ProjectSelectors<'_>,
) -> Result<(), InvalidDependencySelector> {
    cfg.recursive = selectors.recursive;
    cfg.dependency_filters.clear();
    cfg.filter = project_parts(selectors.filter, Some(&mut cfg.dependency_filters))?;
    cfg.filter_prod = project_parts(selectors.filter_prod, None)?;
    cfg.filter_order = selectors.filter_order.to_vec();
    if selectors.recursive_from_command_line || selectors.no_recursive_from_command_line {
        cfg.cli_settings.insert("recursive".to_string());
    }
    if !cfg.filter.is_empty() {
        cfg.cli_settings.insert("filter".to_string());
    }
    if !cfg.filter_prod.is_empty() {
        cfg.cli_settings.insert("filterProd".to_string());
    }
    if selectors.recursive_from_command_line {
        cfg.recursive_install = true;
    } else if selectors.recursive_by_default_command
        && cfg.recursive
        && !cfg.recursive_install
        && cfg.filter.is_empty()
        && cfg.filter_prod.is_empty()
    {
        cfg.filter.push("{.}...".to_string());
    }
    cfg.workspace_root = selectors.workspace_root;
    Ok(())
}

/// A `<project>><dependency>` selector given to a command other than
/// `install`.
#[derive(Debug, derive_more::Display, derive_more::Error, miette::Diagnostic)]
#[display(r#"Only "pnpm install" accepts a --filter selector that names dependencies, such as "{selector}""#)]
#[diagnostic(code(ERR_PNPM_DEPENDENCY_SELECTOR_UNSUPPORTED))]
pub(super) struct DependencySelectorUnsupported {
    #[error(not(source))]
    selector: String,
}

/// Reject [`Config::dependency_filters`] for any command but `install`,
/// named by its [`CliCommand::npm_command_name`].
pub(super) fn check_dependency_filters(
    cfg: &Config,
    npm_command: &str,
) -> Result<(), DependencySelectorUnsupported> {
    match cfg.dependency_filters.first() {
        Some(selector) if npm_command != "install" => {
            Err(DependencySelectorUnsupported { selector: selector.clone() })
        }
        _ => Ok(()),
    }
}

/// The project part of each of `selectors`, with the selectors that name
/// dependencies appended to `dependency_filters`. `None` rejects them, as
/// `--filter-prod` does.
fn project_parts(
    selectors: &[String],
    mut dependency_filters: Option<&mut Vec<String>>,
) -> Result<Vec<String>, InvalidDependencySelector> {
    selectors
        .iter()
        .map(|selector| {
            let split = split_dependency_selector(selector)?;
            if split.dependencies.is_some() {
                let Some(dependency_filters) = dependency_filters.as_deref_mut() else {
                    return Err(InvalidDependencySelector {
                        selector: selector.clone(),
                        reason: "only --filter selects dependencies",
                    });
                };
                dependency_filters.push(selector.clone());
            }
            Ok(split.project.to_string())
        })
        .collect()
}

/// The CLI flags that shape what the command prints and how much of it
/// runs at once.
pub(super) struct OutputOverrides<'a> {
    pub(super) reporter_hide_prefix: bool,
    pub(super) no_reporter_hide_prefix: bool,
    pub(super) workspace_packages: &'a [String],
    pub(super) test_pattern: &'a [String],
    pub(super) changed_files_ignore_pattern: &'a [String],
    pub(super) workspace_concurrency: Option<i32>,
}

pub(super) fn apply_output_overrides(cfg: &mut Config, overrides: &OutputOverrides<'_>) {
    if overrides.reporter_hide_prefix || overrides.no_reporter_hide_prefix {
        cfg.cli_settings.insert("reporterHidePrefix".to_string());
        cfg.reporter_hide_prefix = Some(overrides.reporter_hide_prefix);
    }
    if !overrides.workspace_packages.is_empty() {
        cfg.cli_settings.insert("workspacePackagePatterns".to_string());
        cfg.workspace_package_patterns = Some(overrides.workspace_packages.to_vec());
    }
    // Unlike the CLI-only selectors, these two are genuine config keys,
    // the flag overrides yaml / env only when actually given.
    if !overrides.test_pattern.is_empty() {
        cfg.cli_settings.insert("testPattern".to_string());
        cfg.test_pattern = overrides.test_pattern.to_vec();
    }
    if !overrides.changed_files_ignore_pattern.is_empty() {
        cfg.cli_settings.insert("changedFilesIgnorePattern".to_string());
        cfg.changed_files_ignore_pattern = overrides
            .changed_files_ignore_pattern
            .to_vec();
    }
    if let Some(workspace_concurrency) = overrides.workspace_concurrency {
        cfg.cli_settings.insert("workspaceConcurrency".to_string());
        cfg.workspace_concurrency =
            pnpm_config::resolve_child_concurrency(Some(workspace_concurrency));
    }
}

/// Install the project's config dependencies and apply their `updateConfig`
/// pnpmfile hooks to `config` before a command spawns anything, so a hook's
/// settings (`extraEnv` and `extraBinPaths` among them) reach the child
/// processes the command starts. pnpm applies them once per invocation,
/// whatever the command.
///
/// Every [`CommandLoaders::config`](super::CommandLoaders::config) call yields a fresh `Config`, so the pass has to
/// run on the instance the handler goes on to use; it cannot be hoisted ahead
/// of [`route`](super::routing::route). The install family and pack/publish apply the same pass at
/// their own entry points, where they already hold that instance.
pub(in super::super) async fn apply_update_config(
    config: &mut Config,
    dir: &Path,
) -> miette::Result<Vec<Arc<dyn PnpmfileHooks>>> {
    prepare_config::<CliReporter>(config, dir).await
}

/// Apply `updateConfig` hooks from the global pnpmfile (or the global packages
/// directory's pnpmfile) without touching the caller's project directory.
pub(in super::super) async fn apply_global_update_config(
    config: &mut Config,
) -> miette::Result<()> {
    if let Some(global_pkg_dir) = config.global_pkg_dir.clone() {
        crate::config_deps::run_update_config_hooks::<CliReporter>(config, &global_pkg_dir).await?;
    }
    Ok(())
}

pub(super) fn warn_fast_path_config(config_overrides: &ConfigOverrides, config: &Config) {
    warn_shared_workspace_lockfile_outside_workspace(
        config_overrides.shared_workspace_lockfile(),
        config.workspace_dir.as_deref(),
    );
}

fn apply_workspace_execution_config(
    cfg: &mut Config,
    execution: &crate::cli_args::cli_command::WorkspaceExecutionArgs,
) {
    if execution.bail || execution.no_bail {
        cfg.cli_settings.insert("bail".to_string());
    }
    cfg.bail = super::resolve_bool_override(execution.bail, execution.no_bail, cfg.bail);
}

fn apply_lifecycle_output_config(
    cfg: &mut Config,
    output: &crate::cli_args::cli_command::CliOutputArgs,
    progress_enabled: bool,
) {
    if output.presentation.progress || output.presentation.no_progress {
        cfg.cli_settings.insert("progress".to_string());
    }
    cfg.progress = progress_enabled;
    if output.lifecycle.stream {
        cfg.cli_settings.insert("stream".to_string());
    }
    cfg.stream |= output.lifecycle.stream;
    if output.lifecycle.aggregate_output {
        cfg.cli_settings.insert("aggregateOutput".to_string());
    }
    cfg.aggregate_output |= output.lifecycle.aggregate_output;
    if output.lifecycle.use_stderr {
        cfg.cli_settings.insert("useStderr".to_string());
    }
    cfg.use_stderr |= output.lifecycle.use_stderr;
}

fn apply_workspace_ordering_and_selection_config(
    cfg: &mut Config,
    workspace: &crate::cli_args::cli_command::CliWorkspaceArgs,
) {
    if workspace.ordering.sort || workspace.ordering.no_sort {
        cfg.cli_settings.insert("sort".to_string());
    }
    cfg.sort =
        super::resolve_bool_override(workspace.ordering.sort, workspace.ordering.no_sort, cfg.sort);
    if workspace.ordering.reverse || workspace.ordering.no_reverse {
        cfg.cli_settings.insert("reverse".to_string());
    }
    cfg.reverse = super::resolve_bool_override(
        workspace.ordering.reverse,
        workspace.ordering.no_reverse,
        cfg.reverse,
    );
    apply_selection_settings(cfg, &workspace.selection.settings);
}

fn apply_selection_settings(
    cfg: &mut Config,
    settings: &crate::cli_args::cli_command::SelectionSettingArgs,
) {
    if settings.include_workspace_root || settings.no_include_workspace_root {
        cfg.cli_settings.insert("includeWorkspaceRoot".to_string());
    }
    cfg.include_workspace_root = super::resolve_bool_override(
        settings.include_workspace_root,
        settings.no_include_workspace_root,
        cfg.include_workspace_root,
    );
    if settings.fail_if_no_match || settings.no_fail_if_no_match {
        cfg.cli_settings.insert("failIfNoMatch".to_string());
    }
    cfg.fail_if_no_match = super::resolve_bool_override(
        settings.fail_if_no_match,
        settings.no_fail_if_no_match,
        cfg.fail_if_no_match,
    );
}

pub(super) fn apply_run_output_config(args: &CliArgs, cfg: &mut Config) {
    apply_workspace_execution_config(cfg, &args.workspace.execution);
    apply_lifecycle_output_config(cfg, &args.output, args.progress_enabled(cfg.progress));
    apply_workspace_ordering_and_selection_config(cfg, &args.workspace);
    apply_output_overrides(
        cfg,
        &OutputOverrides {
            reporter_hide_prefix: args.output.lifecycle.hide_prefix,
            no_reporter_hide_prefix: args.output.lifecycle.no_hide_prefix,
            workspace_packages: &args.paths.workspace_packages,
            test_pattern: &args.workspace.selection.test_pattern,
            changed_files_ignore_pattern: &args.workspace.selection.changed_files_ignore_pattern,
            workspace_concurrency: args.workspace.ordering.concurrency,
        },
    );
}

impl CliArgs {
    pub(super) fn load_config_at(
        &self,
        anchor: &Path,
        command_target: CommandTarget,
        place_store: bool,
        config_overrides: &ConfigOverrides,
        warnings: ConfigWarnings,
    ) -> miette::Result<Config> {
        let mut seed = seed_config(
            self.paths.npmrc_auth_file.as_deref(),
            self.paths.ignore_workspace,
            config_overrides,
            self.network.registry.as_deref(),
        );
        seed.skip_store_dir_resolution = !place_store;
        seed.cli.command_target = command_target;
        seed.current_keeping_warnings::<Host>(anchor)
            .map_err(|failure| {
                warnings.report_failed_load(&failure.warnings);
                miette::Report::new(failure.error)
            })
            .wrap_err("load configuration")
    }

    pub(super) fn configure_run_reporter(
        &self,
        cfg: &Config,
        reporter: ReporterType,
        setup: &RunSetup,
        anchors: &RunAnchors,
    ) {
        pnpm_default_reporter::set_progress(cfg.progress);
        crate::cli_args::reporter::configure_progress_prefix(cfg);
        if self.output.presentation.loglevel.is_none()
            && let Some(config_loglevel) = cfg.loglevel
        {
            configure_max_log_level(Some(config_loglevel.into()));
        }
        configure_default_reporter(&DefaultReporterSetup {
            reporter,
            dir: &anchors.dir,
            summary_scope: setup.summary_scope,
            reports_scope: setup.reports_scope,
            hide_added_pkgs_progress: false,
            is_recursive: self.workspace.recursive,
            lifecycle: crate::cli_args::reporter::LifecycleReporterSetup {
                use_stderr: cfg.use_stderr || setup.uses_stderr_reporter,
                stream_output: cfg.stream,
                aggregate_output: cfg.aggregate_output,
                hide_prefix: cfg.reporter_hide_prefix.unwrap_or(false),
                summarize_scripts: self.command.summarizes_scripts(),
            },
        });
    }
}
