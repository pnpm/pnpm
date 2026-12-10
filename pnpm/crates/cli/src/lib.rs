#![cfg_attr(target_os = "wasi", feature(wasi_ext))]
#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]
// A command's install future carries the engine's whole resolve-and-fetch
// graph; proving it `Send` walks deeper than rustc's default limit.
#![recursion_limit = "256"]

#[cfg(target_family = "wasm")]
extern crate pnpm_which as which;

pub(crate) use pnpm_process as process;

#[cfg(target_family = "wasm")]
extern crate pnpm_http as reqwest;

mod boolean_negations;
mod boolean_values;
mod cargo_deps;
mod cargo_manifest;
mod checkbox_prompt;
#[cfg(target_family = "wasm")]
mod checkbox_terminal_wasm;
mod cli_args;
mod config_deps;
mod config_overrides;
mod confirm_prompt;
#[cfg(target_family = "wasm")]
mod dialoguer_wasm;
mod ecosystem_add;
mod ecosystem_install;
mod engine_pm;
mod env_file;
mod fatal_error;
mod flag_relocation;
mod github_actions;
mod help_all;
mod install_as_add;
mod invocation_environment;
mod leading_separator;
mod os_str_prefix;
mod package_specifier;
mod parse_boundary;
mod path_env;
mod pinned_dispatch;
mod pm_prefix;
mod renamed_options;
mod shim_dispatch;
mod shorthands;
mod slot_lock;
mod state;
mod stdio_inheritance;
mod virtual_terminal;
mod with_current;

#[cfg(test)]
mod no_env_host;
#[cfg(test)]
mod wasm_command_inventory;

use boolean_negations::with_boolean_negations;
use clap::{
    CommandFactory,
    FromArgMatches,
};
use cli_args::{
    CliArgs,
    pre_command::{
        EntryPoint,
        Invocation,
    },
    script_override::TypedCommandLine,
};
use config_overrides::ConfigOverrides;
use flag_relocation::relocate_pre_subcommand_flags;
use miette::{
    IntoDiagnostic,
    set_panic_hook,
};
use pnpm_diagnostics::{
    enable_tracing_by_env,
    install_report_handler,
};
use pnpm_package_manager::configure_rayon_pool;
use state::State;
use std::{
    ffi::OsString,
    future::Future,
    path::Path,
    process::ExitCode,
};

pub fn main() -> ExitCode {
    // Some Unix targets must briefly replace the mask to read it. Cache it
    // before the CLI starts any worker threads that can create files.
    #[cfg(unix)]
    let _ = pnpm_fs::file_mode::current_umask();
    #[cfg(target_family = "wasm")]
    if let Err(error) = initialize_wasm_paths() {
        pnpm_diagnostics::eprintln!("Failed to initialize pnpm host paths: {error}");
        return ExitCode::FAILURE;
    }
    // Runs before anything can print, so the first styled byte already
    // reaches a console that understands it; see `virtual_terminal`.
    virtual_terminal::enable();
    stdio_inheritance::disable();
    install_report_handler();
    set_panic_hook();
    state::set_init_hook(cargo_deps::crate_tool::register);
    // The launch verdict is resolved once and carried into the command:
    // re-reading the shim sidecar later could observe a concurrent shim
    // install or removal and disagree with the gate below (see
    // `shim_dispatch::ShimLaunch`).
    let argv: Vec<OsString> = std::env::args_os().collect();
    let launch = shim_dispatch::ShimLaunch::detect(&argv);
    let argv = if launch.is_shim() { argv } else { argv_with_alias_subcommand(argv) };
    if let Err(error) = prepare_environment(&launch, &argv) {
        report_fatal_error(&error);
        return ExitCode::FAILURE;
    }
    // Tracing reads `TRACE`/`TRACE_FORMAT`, which `--env-file` may define,
    // so it starts only after the load.
    enable_tracing_by_env();
    let result = run_on_big_stack(|| run_cli(&launch, argv));
    match result.and_then(|()| flush_stdout()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            report_fatal_error(&error);
            ExitCode::FAILURE
        }
    }
}

/// Make every change the startup path makes to the process environment.
/// Runs before the startup thread exists, because a change is refused
/// while another thread runs.
///
/// A shim launch takes only the preparation mark: its arguments belong to
/// the shim target and travel there untouched.
fn prepare_environment(
    launch: &shim_dispatch::ShimLaunch,
    argv: &[OsString],
) -> miette::Result<()> {
    let single_threaded = pnpm_ffi_process::SingleThreaded::claim()
        .expect("the CLI claims the single-threaded witness once, at startup");
    launch.mark_preparation(&single_threaded).into_diagnostic()?;
    if launch.is_shim() {
        return Ok(());
    }
    env_file::load_from_argv(argv, &single_threaded)?;
    with_current::ignore_pm_check_if_requested(argv, &single_threaded).into_diagnostic()
}

/// Flush what `print!` left buffered, and fail with the first write to
/// stdout that did not reach it.
fn flush_stdout() -> miette::Result<()> {
    use std::io::Write as _;
    pnpm_diagnostics::stdout::check(std::io::stdout().flush());
    match pnpm_diagnostics::stdout::take_write_error() {
        Some(error) => Err(miette::miette!("failed to write to stdout: {error}")),
        None => Ok(()),
    }
}

#[cfg(target_family = "wasm")]
fn initialize_wasm_paths() -> std::io::Result<()> {
    let directory = std::env::var_os("PNPM_WASM_CWD")
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "PNPM_WASM_CWD is not set")
        })?;
    std::env::set_current_dir(directory)?;
    tempfile::env::override_temp_dir(&pnpm_fs::temp_dir())
        .map_err(|path| {
            std::io::Error::other(format!("Temporary directory already set to {}", path.display()))
        })
}

/// Print what the default reporter holds back until the command ends: the
/// approval notice of append-only output, and the checks footer no `Done in
/// ...` line carried. Commands outside the install family, such as
/// `approve-builds`, emit no `Done in ...` footer to print them with, and a
/// failing command none at all. After a failure, only the footer's problems
/// print.
pub(crate) fn flush_held_notices(outcome: pnpm_default_reporter::state::CommandOutcome) {
    if matches!(
        cli_args::reporter::selected_reporter(),
        cli_args::reporter::ReporterType::Default | cli_args::reporter::ReporterType::AppendOnly,
    ) {
        pnpm_default_reporter::DefaultReporter::flush_pending_approvals();
        pnpm_default_reporter::DefaultReporter::flush_pending_checks(outcome);
    }
}

fn report_fatal_error(error: &miette::Report) {
    flush_held_notices(pnpm_default_reporter::state::CommandOutcome::Failed);
    for cause in error.chain() {
        if let Some(pnpm_package_manager::InstallError::PeerDependencyIssues { rendered }) =
            cause.downcast_ref::<pnpm_package_manager::InstallError>()
        {
            if let Some(rendered) = rendered {
                pnpm_diagnostics::eprint!("{rendered}");
            }
            return;
        }
    }
    if is_reported_error(error) {
        return;
    }
    if cli_args::reporter::selected_reporter() == cli_args::reporter::ReporterType::Ndjson {
        pnpm_reporter::NdjsonReporter::emit_fatal_error(&fatal_error::error_log(error));
    } else {
        pnpm_diagnostics::eprintln!("Error: {error:?}");
    }
}

fn is_reported_error(error: &miette::Report) -> bool {
    error
        .code()
        .is_some_and(|code| {
            matches!(
                code.to_string().as_str(),
                "ERR_PNPM_DEDUPE_CHECK_ISSUES" | cli_args::recursive::NO_MATCHING_PROJECTS_CODE,
            )
        })
}

/// Parse and execute the CLI, including shim dispatch and startup fast paths.
fn run_cli(launch: &shim_dispatch::ShimLaunch, argv: Vec<OsString>) -> miette::Result<()> {
    if let Some(exit_code) = launch.dispatch(&argv) {
        // The shim dispatcher propagates the dispatched command's exit status.
        pnpm_executor::exit(exit_code);
    }
    let child_argv: Vec<_> = env_file::strip_flags(&argv)
        .into_iter()
        .skip(1)
        .collect();
    let (argv, builtin_command_forced) = pm_prefix::strip_prefix(argv);
    let argv = with_current::rewrite(argv)?;
    let (config_overrides, argv) = ConfigOverrides::extract(argv);
    let mut typed_command = TypedCommandLine::new(argv.clone(), builtin_command_forced);
    pnpm_default_reporter::set_package_version(pnpm_config::PNPM_VERSION);
    let Some((mut args, argv)) =
        parse_or_answer(argv, &child_argv, &config_overrides, &mut typed_command)?
    else {
        return Ok(());
    };
    configure_cli_args(&mut args)?;
    let mut invocation = Invocation::from_argv(&argv, EntryPoint::Command);
    invocation.paths = args.paths.clone();
    let mut preloaded_config = None;
    if pinned_dispatch::dispatched_to_pinned_pnpm(
        &invocation,
        &config_overrides,
        &child_argv,
        &mut preloaded_config,
    )? || args.run_completion_if_requested()?
    {
        return Ok(());
    }
    configure_rayon_pool();
    if args.finished_via_install_fast_path(&invocation, &config_overrides, &mut preloaded_config) {
        return Ok(());
    }
    run_cli_command(args, &invocation, &config_overrides, &typed_command, preloaded_config)
}

/// Parse argv into a command to run and the argv clap parsed, or `None`
/// when the command line was already answered without one: the version
/// was printed, or the pnpm the project pins took a command line clap
/// rejected.
fn parse_or_answer(
    argv: Vec<OsString>,
    child_argv: &[OsString],
    config_overrides: &ConfigOverrides,
    typed_command: &mut TypedCommandLine,
) -> miette::Result<Option<(CliArgs, Vec<OsString>)>> {
    let (command, argv) = prepare_cli_argv(argv);
    let err = match parse_cli_args(command, &argv) {
        Ok(args) => return Ok(Some((args, argv))),
        Err(err) => err,
    };
    match err.kind() {
        clap::error::ErrorKind::DisplayVersion => {
            print_version(&argv, child_argv, config_overrides).map(|()| None)
        }
        clap::error::ErrorKind::DisplayHelp
        | clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => err.exit(),
        kind => match parse_for_script(typed_command, err) {
            Ok(parsed) => Ok(Some(parsed)),
            Err(err) if kind == clap::error::ErrorKind::UnknownArgument => {
                if pinned_dispatch::dispatched_unparsed_to_pinned_pnpm(
                    &argv,
                    child_argv,
                    config_overrides,
                )? {
                    return Ok(None);
                }
                err.exit()
            }
            Err(err) => err.exit(),
        },
    }
}

/// Parse a command line the built-in command rejected without the
/// command's arguments, for a same-named script that may replace the
/// command, and return it with the argv the checks ahead of the command
/// read; see [`ScriptRetry`]. The rejection is deferred to
/// [`script_override::resolve`] in case no script does; it is returned as
/// is for any other command.
///
/// [`ScriptRetry`]: cli_args::script_override::ScriptRetry
/// [`script_override::resolve`]: cli_args::script_override::resolve
fn parse_for_script(
    typed_command: &mut TypedCommandLine,
    rejection: clap::Error,
) -> Result<(CliArgs, Vec<OsString>), clap::Error> {
    let Some(retry) = typed_command.retry_for_script() else {
        return Err(rejection);
    };
    let (command, argv) = prepare_cli_argv(retry.parsed);
    let Ok(args) = parse_cli_args(command, &argv) else {
        return Err(rejection);
    };
    typed_command.defer_rejection(rejection);
    let (_, scanned) = prepare_cli_argv(retry.scanned);
    Ok((args, scanned))
}

/// Parse argv, recording whether `--dir` or `-r` came from the command line
/// and the relative order of `--filter` and `--filter-prod` flags.
pub(crate) fn parse_cli_args(
    command: clap::Command,
    argv: &[OsString],
) -> Result<CliArgs, clap::Error> {
    let matches = command.try_get_matches_from(argv)?;
    let dir_from_command_line =
        matches.value_source("dir") == Some(clap::parser::ValueSource::CommandLine);
    let recursive_from_command_line =
        matches.value_source("recursive") == Some(clap::parser::ValueSource::CommandLine);
    let no_recursive_from_command_line = matches.value_source("__negated__no-recursive")
        == Some(clap::parser::ValueSource::CommandLine);
    let mut args = CliArgs::from_arg_matches(&matches)?;
    args.paths.dir_from_command_line = dir_from_command_line;
    args.workspace.recursive_from_command_line = recursive_from_command_line;
    args.workspace.no_recursive_from_command_line = no_recursive_from_command_line;
    args.workspace.selection.filter_order = crate::cli_args::cli_command::extract_filter_order(
        &matches,
        argv,
        args.workspace.selection.filter.len(),
        args.workspace.selection.filter_prod.len(),
    );
    Ok(args)
}

/// pnpm prints the bare version, not clap's `pnpm <version>` rendering,
/// and a project that pins another pnpm answers for itself first.
fn print_version(
    argv: &[OsString],
    child_argv: &[OsString],
    config_overrides: &ConfigOverrides,
) -> miette::Result<()> {
    // The version is the command's output, so every warning the checks
    // below raise belongs on stderr, leaving stdout a bare version string.
    pnpm_default_reporter::use_stderr();
    if pinned_dispatch::pinned_pnpm_printed_the_version(argv, child_argv, config_overrides)? {
        return Ok(());
    }
    pnpm_diagnostics::println!("{}", pnpm_config::PNPM_VERSION);
    Ok(())
}

/// Stack size for the thread the command runs on. Generous headroom over
/// the 8 MiB Linux/macOS default so the deep install call chain has the
/// same room on every platform, including Windows (1 MiB default).
const MAIN_STACK_SIZE: usize = 32 * 1024 * 1024;

/// Run a synchronous closure on a fresh [`MAIN_STACK_SIZE`] thread and
/// return its result, re-raising any panic on the caller. Gives the CLI
/// startup the same stack headroom [`block_on_runtime`] gives the command,
/// without a tokio runtime (so it can wrap code that later builds one).
fn run_on_big_stack<Work, Output>(work: Work) -> Output
where
    Work: FnOnce() -> Output + Send,
    Output: Send,
{
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("pacquet-startup".to_string())
            .stack_size(MAIN_STACK_SIZE)
            .spawn_scoped(scope, work)
            .expect("spawn the pacquet startup thread")
            .join()
            .unwrap_or_else(|payload| std::panic::resume_unwind(payload))
    })
}

/// Poll the future on a fresh runtime with platform-independent stack headroom.
/// Propagate its result or panic to the caller.
fn block_on_runtime<Work, Output>(thread_name: &str, work: Work) -> Output
where
    Work: Future<Output = Output> + Send,
    Output: Send,
{
    std::thread::scope(|scope| {
        let handle = std::thread::Builder::new()
            .name(thread_name.to_string())
            .stack_size(MAIN_STACK_SIZE)
            .spawn_scoped(scope, move || {
                tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .expect("build the tokio runtime")
                    // Boxed for `clippy::large_futures`: the command future
                    // exceeds the lint's stack-size threshold.
                    .block_on(Box::pin(work))
            })
            .expect("spawn the pacquet runtime thread");
        handle
            .join()
            // Re-raise a panic from the worker on this thread so the process
            // still aborts with the original message and backtrace.
            .unwrap_or_else(|payload| std::panic::resume_unwind(payload))
    })
}

/// Process argv with a leading `dlx` injected when launched as `pnpx`/`pnx`
/// (shorthand for `pnpm dlx`), mirroring pnpm's `buildArgv`. Only the Windows
/// hardlink aliases rely on this (the Unix alias scripts inject `dlx`
/// themselves) and there `current_exe` is the only signal of the launch name.
fn argv_with_alias_subcommand(argv: Vec<OsString>) -> Vec<OsString> {
    let exe = pnpm_executor::current_executable().ok();
    let exe_name = exe
        .as_deref()
        .and_then(Path::file_stem)
        .map(|stem| stem.to_string_lossy());
    inject_alias_subcommand(exe_name.as_deref(), argv)
}

/// Insert a leading `dlx` token after the program name when `exe_name` is a
/// `pnpx`/`pnx` alias. Split out from [`argv_with_alias_subcommand`] so the
/// argv rewrite is unit-testable without depending on `current_exe`.
fn inject_alias_subcommand(exe_name: Option<&str>, mut argv: Vec<OsString>) -> Vec<OsString> {
    if exe_name.is_some_and(pnpm_executor::is_pnpx_alias) {
        argv.insert(argv.len().min(1), OsString::from("dlx"));
    }
    argv
}

#[cfg(test)]
mod tests;

/// Normalize pnpm argument syntax before passing it to clap.
fn prepare_cli_argv(argv: Vec<OsString>) -> (clap::Command, Vec<OsString>) {
    let command = with_boolean_negations(CliArgs::command());
    let argv = shorthands::expand_universal_shorthands(&command, argv);
    let argv = boolean_values::resolve_boolean_values(argv);
    let argv = renamed_options::drop_shadowed_aliases(&command, argv);
    let argv = relocate_pre_subcommand_flags(&command, argv);
    let argv = install_as_add::rewrite(&command, argv);
    let argv = help_all::drop_all_flag(&command, argv);
    let argv = leading_separator::preserve_leading_separator(argv);
    (command, argv)
}

fn configure_cli_args(args: &mut CliArgs) -> miette::Result<()> {
    cli_args::reporter::select_reporter(args.effective_reporter());
    fatal_error::set_prefix(&args.paths.dir);
    if let Err(err) = args.validate_command_scoped_global_options() {
        err.exit();
    }
    args.apply_parallel_run_options();
    args.promote_recursive_for_filter();
    args.apply_local_prefix()?;
    args.apply_workspace_root()?;
    args.ignore_workspace_for_global_config_read();
    args.promote_recursive_by_default();
    args.configure_reporter();
    fatal_error::set_prefix(&args.paths.dir);
    cli_args::sudo_guard::check_sudo(&args.command)?;
    Ok(())
}

/// Whether a command may retain its packument caches at exit. Commands
/// that spawn a user process are excluded: their install finishes before
/// the user's process runs, and that process may be long-lived, so the
/// cache must free on drop. That covers `dlx`, `create`, `exec`, `run`,
/// bare script shortcuts, `with`, `edit` (launches the editor),
/// `install-test`, pipelines, and the built-ins a same-named script can
/// replace (see `script_override::OVERRIDABLE_COMMANDS`): `deploy`,
/// `clean`/`purge`, `setup`, `rebuild`/`rb`, `tasks`.
fn retains_packument_caches(command: &cli_args::cli_command::CliCommand) -> bool {
    use cli_args::cli_command::CliCommand;
    !matches!(
        command,
        CliCommand::Deploy(_)
            | CliCommand::Dlx(_)
            | CliCommand::Create(_)
            | CliCommand::Edit(_)
            | CliCommand::Exec(_)
            | CliCommand::External(_)
            | CliCommand::Purge(_)
            | CliCommand::Rebuild(_)
            | CliCommand::Rb(_)
            | CliCommand::Run(_)
            | CliCommand::Setup(_)
            | CliCommand::With(_)
            | CliCommand::Test(_)
            | CliCommand::InstallTest(_)
            | CliCommand::Start(_)
            | CliCommand::Stop(_)
            | CliCommand::Restart(_)
            | CliCommand::Tasks(_)
            | CliCommand::Pipeline(_),
    )
}

fn run_cli_command(
    args: CliArgs,
    invocation: &cli_args::pre_command::Invocation,
    config_overrides: &ConfigOverrides,
    typed_command: &TypedCommandLine,
    preloaded_config: Option<Result<pnpm_config::Config, pnpm_config::ConfigLoadFailure>>,
) -> miette::Result<()> {
    // Tie the processes the command starts to pnpm, so they end with it if
    // it is killed. pnpm returning, as exiting, releases them: what a
    // command leaves running outlives pnpm as it would outlive the command
    // run without pnpm, whether it succeeded or failed.
    pnpm_executor::arm_process_tree_cleanup();
    if retains_packument_caches(&args.command) {
        pnpm_resolving_npm_resolver::retain_packument_caches_at_exit();
    }
    let result = block_on_runtime(
        "pacquet-main",
        args.run(invocation, config_overrides, typed_command, preloaded_config),
    );
    pnpm_executor::before_exit();
    result
}
