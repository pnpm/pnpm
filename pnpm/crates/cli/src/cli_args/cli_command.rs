pub(super) mod options;

pub use commands::CliCommand;
pub use selection_settings::{
    SelectionSettingArgs,
    extract_filter_order,
};

use super::{
    access::AccessArgs,
    add::AddArgs,
    approve_builds::ApproveBuildsArgs,
    audit::AuditArgs,
    bin::BinArgs,
    bugs::BugsArgs,
    cache::CacheCommand,
    cat_file::CatFileArgs,
    cat_index::CatIndexArgs,
    catalog::CatalogArgs,
    change::ChangeArgs,
    ci::CiArgs,
    clean::CleanArgs,
    completion::{
        CompletionArgs,
        CompletionServerArgs,
    },
    config::{
        ConfigArgs,
        ConfigGetAliasArgs,
        ConfigSetAliasArgs,
    },
    create::CreateArgs,
    dedupe::DedupeArgs,
    deploy::DeployArgs,
    deprecate::DeprecateArgs,
    dist_tag::DistTagArgs,
    dlx::DlxArgs,
    docs::DocsArgs,
    doctor::DoctorArgs,
    edit::EditArgs,
    env::EnvArgs,
    exec::ExecArgs,
    fetch::FetchArgs,
    find_hash::FindHashArgs,
    fund::FundArgs,
    ignored_builds::IgnoredBuildsArgs,
    import::ImportArgs,
    init::InitArgs,
    install::InstallArgs,
    install_test::InstallTestArgs,
    lane::LaneArgs,
    licenses::LicensesArgs,
    link::LinkArgs,
    list::ListArgs,
    login::LoginArgs,
    logout::LogoutArgs,
    outdated::OutdatedArgs,
    owner::OwnerArgs,
    pack::PackArgs,
    pack_app::PackAppArgs,
    patch::PatchArgs,
    patch_commit::PatchCommitArgs,
    patch_remove::PatchRemoveArgs,
    peers::PeersArgs,
    permissions::{
        ApproveArgs,
        PermissionsArgs,
    },
    ping::PingArgs,
    pipeline::PipelineArgs,
    pkg::PkgArgs,
    prefix::PrefixArgs,
    profile::ProfileArgs,
    prune::PruneArgs,
    publish::PublishArgs,
    rebuild::RebuildArgs,
    remove::RemoveArgs,
    repo::RepoArgs,
    reporter::{
        LogLevelSetting,
        ReporterType,
    },
    restart::RestartArgs,
    root::RootArgs,
    run::RunArgs,
    runtime::RuntimeArgs,
    sbom::SbomArgs,
    script_shortcut::ScriptShortcutArgs,
    search::SearchArgs,
    self_update::SelfUpdateArgs,
    set_script::SetScriptArgs,
    setup::SetupArgs,
    shim::ShimArgs,
    stage::StageArgs,
    star::StarArgs,
    stars::StarsArgs,
    store::StoreCommand,
    tasks::TasksArgs,
    team::TeamArgs,
    token::TokenArgs,
    undeprecate::UndeprecateArgs,
    unlink::UnlinkArgs,
    unpublish::UnpublishArgs,
    unstar::UnstarArgs,
    update::UpdateArgs,
    version::VersionArgs,
    view::ViewArgs,
    whoami::WhoamiArgs,
    why::WhyArgs,
    with::WithArgs,
};
use clap::{
    CommandFactory,
    Parser,
    Subcommand,
    ValueHint,
    error::ErrorKind,
};

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pipe_trait::Pipe;
use pnpm_default_reporter::SummaryScope;
use std::path::PathBuf;

/// Package manager.
#[derive(Debug, Parser)]
#[clap(name = "pnpm")]
#[clap(bin_name = "pnpm")]
#[clap(version = pnpm_config::PNPM_VERSION)]
#[clap(disable_version_flag = true)]
#[clap(about = "Package manager")]
pub struct CliArgs {
    #[clap(subcommand)]
    pub command: CliCommand,
    /// Print the pnpm version.
    // Replaces clap's built-in flag, whose short form is `-V` and whose
    // output is prefixed; pnpm uses `-v` and prints the bare version in
    // `main` when the `Version` action raises `DisplayVersion`.
    #[clap(short = 'v', long = "version", action = clap::ArgAction::Version)]
    pub version: Option<bool>,
    /// Automatically answer yes to prompts.
    #[clap(short = 'y', long, global = true)]
    pub yes: bool,
    /// Load environment variables from a dotenv-style file before running.
    /// Repeat to layer more files: later files override earlier files, and
    /// variables already in the environment are never overridden. Relative
    /// paths resolve against the invocation working directory. The loaded
    /// variables are visible to config resolution (`PNPM_CONFIG_<KEY>`
    /// overrides and `${VAR}` tokens in user-level `.npmrc` files), to
    /// lifecycle scripts, and to any pnpm the command dispatches to.
    //
    // The load runs on the main thread before startup, since the process
    // environment must not be mutated once another thread is alive. This
    // field exists so the flag is still accepted, validated, documented,
    // and completed, a valueless `--env-file` is reported instead of
    // silently ignored.
    #[clap(long = "env-file", value_name = "PATH", value_hint = ValueHint::FilePath, global = true)]
    pub env_file: Vec<PathBuf>,
    #[clap(flatten)]
    pub paths: CliPathArgs,
    #[clap(flatten)]
    pub network: CliNetworkArgs,
    #[clap(flatten)]
    pub output: CliOutputArgs,
    #[clap(flatten)]
    pub workspace: CliWorkspaceArgs,
}

#[derive(Debug, Clone, clap::Args)]
pub struct CliOutputArgs {
    #[clap(flatten)]
    pub presentation: PresentationArgs,
    #[clap(flatten)]
    pub lifecycle: LifecycleOutputArgs,
}

#[derive(Debug, Clone, clap::Args)]
pub struct CliWorkspaceArgs {
    /// Run the command for every project in the workspace instead of only
    /// the project in `--dir`.
    #[clap(short = 'r', long, global = true)]
    pub recursive: bool,
    #[clap(skip)]
    pub recursive_from_command_line: bool,
    #[clap(skip)]
    pub no_recursive_from_command_line: bool,
    #[clap(skip)]
    pub default_scope: DefaultWorkspaceScope,
    #[clap(flatten)]
    pub selection: WorkspaceSelectionArgs,
    #[clap(flatten)]
    pub ordering: WorkspaceOrderingArgs,
    #[clap(flatten)]
    pub execution: WorkspaceExecutionArgs,
}

/// What a recursive-by-default command covers inside a workspace when
/// neither `-r` nor a filter is given.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DefaultWorkspaceScope {
    /// Every workspace project, or the `{.}...` selection when
    /// `recursiveInstall` is `false`.
    #[default]
    Workspace,
    /// The `{.}...` selection: the current project and the workspace
    /// projects it depends on.
    CurrentProjectAndDependencies,
}

#[derive(Debug, Clone, PartialEq, Eq, clap::Args)]
pub struct CliPathArgs {
    /// Set working directory. Accepted anywhere on the command line,
    /// before or after the subcommand, like every other rc-option.
    #[clap(
        short = 'C',
        long,
        alias = "prefix",
        default_value = ".",
        value_hint = ValueHint::DirPath,
        global = true
    )]
    pub dir: PathBuf,
    /// Whether `--dir` came from the command line rather than from its
    /// default. pnpm keeps that distinction: a `--dir` it was given is
    /// taken as is, while the default resolves to the local prefix and
    /// `init` scaffolds in the process cwd. `clap` cannot report it
    /// through a derived field, so the entry point fills it in from the
    /// parsed matches.
    #[clap(skip)]
    pub dir_from_command_line: bool,
    /// Directory in which the package store is created. Relative paths
    /// are resolved from the workspace root, or from `--dir` outside a
    /// workspace.
    #[clap(
        long = "store-dir",
        alias = "store",
        value_name = "DIR",
        value_hint = ValueHint::DirPath,
        global = true,
        overrides_with = "store_dir",
        value_parser = PathAllowingEmptyParser
    )]
    pub store_dir: Option<PathBuf>,
    /// Directory in which pnpm persists machine-local state.
    #[clap(
        long = "state-dir",
        value_name = "DIR",
        value_hint = ValueHint::DirPath,
        global = true,
        overrides_with = "state_dir",
        value_parser = PathAllowingEmptyParser
    )]
    pub state_dir: Option<PathBuf>,
    /// Path to an `.npmrc` to read auth settings from, overriding the
    /// default `~/.npmrc`.
    #[clap(
        long = "npmrc-auth-file",
        visible_alias = "userconfig",
        value_hint = ValueHint::FilePath,
        global = true
    )]
    pub npmrc_auth_file: Option<PathBuf>,
    /// Run as if the project were standalone, ignoring any
    /// `pnpm-workspace.yaml` above it.
    #[clap(long = "ignore-workspace", global = true)]
    pub ignore_workspace: bool,
    /// Glob patterns selecting the workspace's projects, overriding the
    /// `packages` field of `pnpm-workspace.yaml`. Repeat to add more.
    #[clap(long = "workspace-packages", global = true)]
    pub workspace_packages: Vec<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, clap::Args)]
pub struct CliNetworkArgs {
    /// Base URL of the npm registry to resolve and fetch packages from.
    /// Universal rc-option: accepted on every command and layered onto
    /// the config like `--config.registry=<url>`. Commands that expose
    /// their own `--registry` still read the same value.
    #[clap(long, global = true)]
    pub registry: Option<String>,
    /// Proxy for HTTPS registry and tarball requests.
    #[clap(long = "https-proxy", global = true)]
    pub https_proxy: Option<String>,
    /// Proxy for HTTP registry and tarball requests.
    #[clap(long = "http-proxy", global = true)]
    pub http_proxy: Option<String>,
    /// Hosts that bypass configured proxies.
    #[clap(long = "no-proxy", global = true)]
    pub no_proxy: Option<String>,
}

#[derive(Debug, Clone, clap::Args)]
pub struct PresentationArgs {
    /// Force colored output.
    #[clap(
        long,
        global = true,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "always",
        value_parser = parse_color_mode,
        overrides_with = "no_color"
    )]
    pub color: Option<pnpm_config::ColorMode>,
    /// Disable colored output.
    #[clap(long = "no-color", global = true, hide = true, overrides_with = "color")]
    pub no_color: bool,
    /// Reporter output format.
    // Self-override so a repeated `--reporter` takes the last occurrence,
    // like nopt does, `--silent` expands to `--reporter=silent` (see
    // `crate::shorthands`), so `--silent --reporter=ndjson` must not be a
    // duplicate-argument error.
    #[clap(long, value_enum, global = true, overrides_with = "reporter")]
    pub reporter: Option<ReporterType>,
    /// What level of logs to print. `silent` selects the silent reporter
    /// over any `--reporter` choice; the other levels cap the default
    /// reporter's output.
    #[clap(long, value_enum, global = true)]
    pub loglevel: Option<LogLevelSetting>,
    /// Enable dependency and download progress output.
    #[clap(long, global = true, overrides_with = "no_progress", hide = true)]
    pub progress: bool,
    /// Disable dependency and download progress output.
    #[clap(long = "no-progress", global = true, overrides_with = "progress")]
    pub no_progress: bool,
}

#[derive(Debug, Clone, clap::Args)]
pub struct WorkspaceSelectionArgs {
    /// Select which workspace projects to run on. Repeat to add more.
    /// Each selector can be a name pattern (`@scope/*`), a path (`./pkg`),
    /// a dependency query (`foo...`), an exclusion (`!bar`), a directory
    /// (`{dir}`), or a changed-since query (`[since]`). With `install`, a
    /// selector can also name the direct dependencies to install, such as
    /// `app>eslint` or `app>:prod`.
    #[clap(short = 'F', long, global = true)]
    pub filter: Vec<String>,
    /// Like `--filter`, but follow only production dependencies when
    /// selecting projects.
    #[clap(long = "filter-prod", global = true)]
    pub filter_prod: Vec<String>,
    #[clap(skip)]
    pub filter_order: Vec<pnpm_config::FilterSource>,
    /// Run the command on the root workspace project.
    #[clap(short = 'w', long = "workspace-root", global = true)]
    pub workspace_root: bool,
    #[clap(flatten)]
    pub settings: SelectionSettingArgs,
    /// Glob patterns naming test files, used by the `[since]` `--filter`
    /// selector to decide which changes count.
    #[clap(long = "test-pattern", global = true)]
    pub test_pattern: Vec<String>,
    /// Glob patterns of changed files that the `[since]` `--filter`
    /// selector should ignore.
    #[clap(long = "changed-files-ignore-pattern", global = true)]
    pub changed_files_ignore_pattern: Vec<String>,
}

#[derive(Debug, Clone, clap::Args)]
#[expect(clippy::struct_excessive_bools, reason = "flags mirror pnpm's global CLI options")]
pub struct WorkspaceOrderingArgs {
    /// Keep recursive workspace projects sorted topologically.
    #[clap(long = "sort", global = true, overrides_with = "no_sort")]
    pub sort: bool,
    /// Run recursive workspace projects in workspace order.
    #[clap(long = "no-sort", global = true, overrides_with = "sort")]
    pub no_sort: bool,
    /// Process recursive workspace projects in reverse order.
    #[clap(long, global = true, overrides_with = "no_reverse")]
    pub reverse: bool,
    /// Process recursive workspace projects in their normal order.
    #[clap(long = "no-reverse", global = true, hide = true, overrides_with = "reverse")]
    pub no_reverse: bool,
    /// Maximum number of workspace projects to process in parallel, or
    /// `Infinity` for no limit.
    #[clap(
        long = "workspace-concurrency",
        global = true,
        value_parser = parse_workspace_concurrency
    )]
    #[clap(id = "workspace_concurrency")]
    pub concurrency: Option<i32>,
    /// Run scripts in every selected workspace project concurrently,
    /// disregarding topological sorting.
    #[clap(long, global = true)]
    pub parallel: bool,
    /// Recursive only: resume execution from the given package.
    #[clap(long = "resume-from", global = true, hide = true)]
    pub resume_from: Option<String>,
}

#[derive(Debug, Clone, clap::Args)]
#[expect(clippy::struct_excessive_bools, reason = "flags mirror pnpm's top-level CLI options")]
pub struct WorkspaceExecutionArgs {
    /// Recursive only: write a `pnpm-exec-summary.json` execution report.
    #[clap(long = "report-summary", global = true, hide = true)]
    pub report_summary: bool,
    /// Recursive only: keep going after a project fails.
    #[clap(long = "no-bail", global = true, hide = true, overrides_with = "bail")]
    pub no_bail: bool,
    /// Stop a recursive command after the first failure.
    #[clap(long, global = true, hide = true, overrides_with = "no_bail")]
    pub bail: bool,
    /// Don't fail when the named script is undefined.
    #[clap(long = "if-present", hide = true)]
    pub if_present: bool,
    /// Run the specified scripts one by one. Spelled ahead of a script
    /// name (`pnpm -s lint`), where `run`'s own `-s` cannot reach it.
    #[clap(long, short = 's', hide = true)]
    pub sequential: bool,
}

#[derive(Debug, Clone, clap::Args)]
#[expect(clippy::struct_excessive_bools, reason = "flags mirror pnpm's global CLI options")]
pub struct LifecycleOutputArgs {
    /// Stream a recursive command's script output as it arrives, one
    /// prefixed line at a time.
    #[clap(long, global = true)]
    pub stream: bool,
    /// Hold each script's streamed output until the script exits, then
    /// print it as one block.
    #[clap(long = "aggregate-output", global = true)]
    pub aggregate_output: bool,
    /// Divert the reporter's output to stderr, leaving stdout for the
    /// command's own result.
    #[clap(long = "use-stderr", global = true)]
    pub use_stderr: bool,
    /// Omit the project prefix from the streamed output of running
    /// scripts. A `run` / `exec` option pnpm accepts anywhere on the
    /// command line, like the recursive-run flags above.
    #[clap(
        long = "reporter-hide-prefix",
        global = true,
        hide = true,
        overrides_with = "no_reporter_hide_prefix"
    )]
    #[clap(id = "reporter_hide_prefix")]
    pub hide_prefix: bool,
    /// Prefix the streamed output of running scripts with the project
    /// it came from, overriding a `reporterHidePrefix: true` setting.
    #[clap(
        long = "no-reporter-hide-prefix",
        global = true,
        hide = true,
        overrides_with = "reporter_hide_prefix"
    )]
    #[clap(id = "no_reporter_hide_prefix")]
    pub no_hide_prefix: bool,
}

#[derive(Debug, Clone, Copy)]
struct PathAllowingEmptyParser;

impl clap::builder::TypedValueParser for PathAllowingEmptyParser {
    type Value = PathBuf;

    fn parse_ref(
        &self,
        _cmd: &clap::Command,
        _arg: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> Result<Self::Value, clap::Error> {
        Ok(PathBuf::from(value))
    }

    fn parse(
        &self,
        _cmd: &clap::Command,
        _arg: Option<&clap::Arg>,
        value: std::ffi::OsString,
    ) -> Result<Self::Value, clap::Error> {
        Ok(PathBuf::from(value))
    }
}

fn parse_color_mode(value: &str) -> Result<pnpm_config::ColorMode, &'static str> {
    match value {
        "always" | "true" => Ok(pnpm_config::ColorMode::Always),
        "auto" => Ok(pnpm_config::ColorMode::Auto),
        "never" | "false" => Ok(pnpm_config::ColorMode::Never),
        _ => Err("expected one of: auto, always, never"),
    }
}

fn parse_workspace_concurrency(value: &str) -> Result<i32, std::num::ParseIntError> {
    if value == "Infinity" {
        return Ok(i32::MAX);
    }
    value.parse()
}

impl CliArgs {}

mod commands;
mod selection_settings;
