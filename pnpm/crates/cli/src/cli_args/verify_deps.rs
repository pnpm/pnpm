//! The verify-deps-before-run gate: before `pnpm run` / `pnpm exec`
//! execute anything, verify that `node_modules` is in sync with the
//! lockfile and apply the configured action, spawn an install, prompt
//! for one, error out, or warn. pnpm's counterpart is
//! `runDepsStatusCheck` in `exec/commands`.

use super::{
    legacy_pnpm_field::ignored_lockfile_pnpm_field_keys,
    package_manager::read_root_manifest,
    reporter::{
        ReporterType,
        quiet_loglevel_arg,
    },
};
use crate::{
    cli_args::dependency_selector::split_dependency_selector,
    process::Command,
};
use derive_more::{
    Display,
    Error,
};
use miette::{
    Diagnostic,
    IntoDiagnostic,
};
use pnpm_config::{
    Config,
    VerifyDepsBeforeRun,
};
use pnpm_default_reporter::colors::Colors;
use pnpm_fs::DirLock;
use pnpm_package_manager::{
    GateWorkspace,
    RunDepsStatus,
    check_deps_status_before_run_at,
    deps_install_root,
};
use pnpm_workspace_projects_filter::rebase_project_selector;
use std::{
    collections::HashSet,
    io::{
        self,
        IsTerminal,
    },
    path::Path,
    time::Duration,
};

/// The per-user lock directory namespace of the gate's install locks.
const INSTALL_LOCK_NAMESPACE: &str = "pnpm-verify-deps-install-locks";

/// How long a gate waits for another gate's install in the same workspace
/// before installing without the lock.
const INSTALL_LOCK_WAIT: Duration = Duration::from_mins(5);

/// Comfortably above how long an install can legitimately take, so a
/// holder that cannot prove it is alive never has its lock stolen.
const INSTALL_LOCK_ABANDONED_AFTER: Duration = Duration::from_mins(30);

#[derive(Debug, Display, Error, Diagnostic)]
enum VerifyDepsError {
    #[diagnostic(code(ERR_PNPM_VERIFY_DEPS_BEFORE_RUN), help(r#"Run "pnpm install""#))]
    OutOfSync { issue: String },

    #[diagnostic(
        code(ERR_PNPM_VERIFY_DEPS_BEFORE_RUN),
        help(
            r#"Run "pnpm install" before running scripts. The "verifyDepsBeforeRun: prompt" setting cannot prompt for confirmation in non-interactive environments."#
        )
    )]
    CannotPrompt { issue: String },

    #[display(
        "Your node_modules are out of sync with your lockfile, and installing would drop {keys} from the lockfile, because the \"pnpm\" field in package.json is no longer read by pnpm"
    )]
    #[diagnostic(
        code(ERR_PNPM_VERIFY_DEPS_BEFORE_RUN),
        help(
            r#"Move these settings to pnpm-workspace.yaml (see https://pnpm.io/settings), then run "pnpm install"."#
        )
    )]
    IgnoredLockfileSettings { keys: String },
}

/// Run the configured verify-deps-before-run action for the project at
/// `dir`. `Ok(())` means the script may proceed, including after a
/// spawned install, a declined prompt, or a warning.
///
/// `selected_project_dirs` are the project directories the gated command
/// selected: a state that records a filtered install exempts the projects
/// that install did not select from the modules-directory requirement, but
/// the selected ones are still held to it.
pub(crate) fn verify_deps_before_run(
    dir: &Path,
    selected_project_dirs: &[&Path],
    config: &Config,
    reporter: ReporterType,
) -> miette::Result<()> {
    if !config.verify_deps_before_run.is_enabled() {
        return Ok(());
    }
    verify_deps_before_run_in(dir, (selected_project_dirs, None), config, reporter)
}

/// [`verify_deps_before_run`] with the workspace projects a recursive
/// command discovered once for the gates of all its projects. The gate
/// forgets them when it finds the dependencies out of date. The caller
/// checks that `verifyDepsBeforeRun` is enabled.
fn verify_deps_before_run_in(
    dir: &Path,
    (selected_project_dirs, workspace): (&[&Path], Option<&mut GateWorkspace>),
    config: &Config,
    reporter: ReporterType,
) -> miette::Result<()> {
    let Some(status) =
        check_deps_status_before_run_at(dir, config, selected_project_dirs, workspace.as_deref())
    else {
        return Ok(());
    };
    let (issue, install_args) = match status {
        RunDepsStatus::UpToDate => return Ok(()),
        RunDepsStatus::SkippedPnp => return warn_skipped_pnp(reporter),
        RunDepsStatus::Outdated {
            issue,
            install_args,
            dependency_filters,
        } => {
            if let Some(workspace) = workspace {
                workspace.forget_projects();
            }
            (issue, gate_install_args(install_args, &dependency_filters, dir, config))
        }
    };
    match config.verify_deps_before_run {
        VerifyDepsBeforeRun::Install => {
            locked_install(dir, selected_project_dirs, config, &install_args, reporter)
        }
        VerifyDepsBeforeRun::Prompt => {
            prompt_install(dir, selected_project_dirs, config, &install_args, reporter, issue)
        }
        VerifyDepsBeforeRun::Error => Err(VerifyDepsError::OutOfSync { issue }.into()),
        VerifyDepsBeforeRun::Warn => {
            warn(
                matches!(reporter, ReporterType::Silent),
                &format!("Your node_modules are out of sync with your lockfile. {issue}"),
            );
            Ok(())
        }
        // `true` runs the check without acting on the verdict; `false`
        // returned before the check.
        VerifyDepsBeforeRun::True | VerifyDepsBeforeRun::False => Ok(()),
    }
}

/// Run the verify-deps-before-run check before a recursive run or exec.
///
/// When a single shared lockfile covers the entire workspace, verifying the
/// workspace root checks the shared lockfile and shared workspace state once.
///
/// Under dedicated per-project lockfiles (`sharedWorkspaceLockfile: false`),
/// each project owns its own lockfile and workspace state file, and the
/// workspace root may not participate in the install. In that case, each
/// selected project directory is verified independently.
pub(crate) fn verify_deps_before_recursive_run<ProjectPath: AsRef<Path>>(
    workspace_root: &Path,
    selected_project_dirs: impl IntoIterator<Item = ProjectPath>,
    config: &Config,
    reporter: ReporterType,
) -> miette::Result<()> {
    if !config.verify_deps_before_run.is_enabled() {
        return Ok(());
    }
    let mut seen = HashSet::new();
    let project_dirs: Vec<ProjectPath> = selected_project_dirs
        .into_iter()
        .filter(|dir| seen.insert(dir.as_ref().to_path_buf()))
        .collect();
    if project_dirs.is_empty() {
        return Ok(());
    }
    if config.shares_one_lockfile() {
        let selected: Vec<&Path> = project_dirs
            .iter()
            .map(AsRef::as_ref)
            .collect();
        verify_deps_before_run(workspace_root, &selected, config, reporter)
    } else {
        let mut workspace = GateWorkspace::of(workspace_root, config);
        for project_dir in &project_dirs {
            let project_dir = project_dir.as_ref();
            verify_deps_before_run_in(
                project_dir,
                (&[project_dir], workspace.as_mut()),
                config,
                reporter,
            )?;
        }
        Ok(())
    }
}

/// Refuse an install that would ignore the settings the root manifest still
/// keeps in its `pnpm` field and rewrite the lockfile without the ones the
/// lockfile records. That drops them silently, so the gate leaves the
/// decision to an explicit `pnpm install` after the settings have moved.
fn refuse_install_dropping_ignored_settings(dir: &Path, config: &Config) -> miette::Result<()> {
    let manifest = read_root_manifest(config.root_project_manifest_dir(dir));
    let keys = ignored_lockfile_pnpm_field_keys(manifest.as_ref());
    if keys.is_empty() {
        return Ok(());
    }
    let keys = keys
        .iter()
        .map(|key| format!(r#""pnpm.{key}""#))
        .collect::<Vec<_>>()
        .join(", ");
    Err(VerifyDepsError::IgnoredLockfileSettings { keys }.into())
}

/// Install while holding the workspace's gate lock, so concurrent `run` and
/// `exec` gates on one stale tree start one install rather than one each,
/// racing in the same `node_modules`. A gate that found the lock held
/// re-checks the dependencies once it gets the lock, and installs only if
/// its predecessor's install left them out of date.
fn locked_install(
    dir: &Path,
    selected_project_dirs: &[&Path],
    config: &Config,
    install_args: &[String],
    reporter: ReporterType,
) -> miette::Result<()> {
    refuse_install_dropping_ignored_settings(dir, config)?;
    let root = deps_install_root(dir, config);
    let (_lock, waited) = acquire_install_lock(&root).unwrap_or_else(|error| {
        warn(
            matches!(reporter, ReporterType::Silent),
            &format!(
                "Could not lock the dependency install at {}: {error}. Installing without it, which is unsafe if another pnpm is installing there concurrently.",
                root.display(),
            ),
        );
        (None, false)
    });
    let install_args = if waited {
        match check_deps_status_before_run_at(dir, config, selected_project_dirs, None) {
            Some(RunDepsStatus::Outdated {
                install_args, dependency_filters, ..
            }) => gate_install_args(install_args, &dependency_filters, dir, config),
            _ => return Ok(()),
        }
    } else {
        install_args.to_vec()
    };
    if spawn_install(dir, config, &install_args, reporter)? {
        warn_if_still_outdated(dir, selected_project_dirs, config, reporter);
    }
    Ok(())
}

/// Warn when the install the gate spawned left the dependencies out of date,
/// since every later command then installs again.
fn warn_if_still_outdated(
    dir: &Path,
    selected_project_dirs: &[&Path],
    config: &Config,
    reporter: ReporterType,
) {
    if let Some(RunDepsStatus::Outdated { issue, .. }) =
        check_deps_status_before_run_at(dir, config, selected_project_dirs, None)
    {
        warn(
            matches!(reporter, ReporterType::Silent),
            &format!(
                "The install that ran before the script left node_modules out of date, so the next run installs again. {issue}",
            ),
        );
    }
}

/// Take the gate's install lock for the workspace at `root`. The flag
/// reports that another process held it, so the dependencies may have
/// been installed meanwhile. The lock is `None` when the wait ran out.
fn acquire_install_lock(root: &Path) -> io::Result<(Option<DirLock>, bool)> {
    let root = pnpm_fs::realpath_missing(&pnpm_fs::lexical_normalize(root))?;
    let path = pnpm_fs::secure_user_lock_file_path(INSTALL_LOCK_NAMESPACE, &root, "lock")?;
    if let Some(lock) =
        DirLock::acquire(path.clone(), Duration::ZERO, INSTALL_LOCK_ABANDONED_AFTER)?
    {
        return Ok((Some(lock), false));
    }
    let lock = DirLock::acquire(path, INSTALL_LOCK_WAIT, INSTALL_LOCK_ABANDONED_AFTER)?;
    Ok((lock, true))
}

/// Re-run the kind of install the workspace state recorded, in-place
/// and with inherited stdio, the way pnpm's `runDepsStatusCheck` spawns
/// `pnpm install` through `runPnpmCli`. Reporter output goes to stderr so
/// the command being run owns stdout, in the format selected by the parent.
/// The spawned install never re-enters this gate: only `run` / `exec` consult
/// it. Its up-to-date shortcuts are bypassed because the pre-run check has
/// already decided that an install is required.
///
/// An install that exits with an error only warns, so a sandbox with a
/// read-only store or no network can still run its scripts. An interrupted
/// install aborts the command. Returns whether the install succeeded.
fn spawn_install(
    dir: &Path,
    config: &Config,
    install_args: &[String],
    reporter: ReporterType,
) -> miette::Result<bool> {
    let exe = pnpm_executor::current_pnpm_exe().into_diagnostic()?;
    let mut command = Command::new(exe);
    command
        .args(["install", "--verify-deps-before-run-install", "--use-stderr"])
        .args(install_args)
        .args(install_config_args(config))
        .current_dir(dir);
    match reporter {
        ReporterType::Default => {}
        ReporterType::AppendOnly => {
            command.arg("--reporter=append-only");
        }
        ReporterType::Ndjson => {
            command.arg("--reporter=ndjson");
        }
        ReporterType::Silent => {
            command.arg("--reporter=silent");
        }
    }
    if let Some(loglevel) = quiet_loglevel_arg() {
        command.arg(loglevel);
    }
    let status = command.status().into_diagnostic()?;
    if status.success() {
        return Ok(true);
    }
    // The child already reported its own failure.
    if is_interrupted(status) {
        pnpm_executor::exit(1);
    }
    warn(matches!(reporter, ReporterType::Silent), FAILED_INSTALL_WARNING);
    Ok(false)
}

const FAILED_INSTALL_WARNING: &str = r#"The install that runs before scripts failed, so your node_modules may be out of sync with your lockfile. Set "verifyDepsBeforeRun: false" to skip this install."#;

/// The exit code Windows reports for a process ended by `Ctrl+C`.
#[cfg(windows)]
const STATUS_CONTROL_C_EXIT: u32 = 0xC000_013A;

/// Whether the install ended by a signal, or by `Ctrl+C` on Windows,
/// rather than by exiting with an error of its own.
fn is_interrupted(status: crate::process::ExitStatus) -> bool {
    match status.code() {
        None => true,
        #[cfg(windows)]
        Some(code) => code.cast_unsigned() == STATUS_CONTROL_C_EXIT,
        #[cfg(not(windows))]
        Some(_) => false,
    }
}

/// Print a `globalWarn`-shaped line to stderr. The gate runs before any
/// reporter pipeline exists, so it renders the label the way the
/// default reporter would.
fn warn(silent: bool, message: &str) {
    if silent {
        return;
    }
    let colors =
        Colors { enabled: pnpm_default_reporter::colors_enabled(std::io::stderr().is_terminal()) };
    pnpm_diagnostics::eprintln!("{} {message}", colors.warn_label());
}

fn prompt_install(
    dir: &Path,
    selected_project_dirs: &[&Path],
    config: &Config,
    install_args: &[String],
    reporter: ReporterType,
    issue: String,
) -> miette::Result<()> {
    if !crate::confirm_prompt::stdin_is_terminal().into_diagnostic()? {
        refuse_install_dropping_ignored_settings(dir, config)?;
        return Err(VerifyDepsError::CannotPrompt { issue }.into());
    }
    let command = std::iter::once("install")
        .chain(install_args.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    let message = format!(
        "Your \"node_modules\" directory is out of sync with the \"pnpm-lock.yaml\" file. This can lead to issues during scripts execution.\n\nWould you like to run \"pnpm {command}\" to update your \"node_modules\"?",
    );
    match crate::confirm_prompt::confirm(&message, Some(true)) {
        Ok(true) => locked_install(dir, selected_project_dirs, config, install_args, reporter),
        Ok(false) => Ok(()),
        // The prompt was interrupted (Esc / Ctrl-C); exit like
        // pnpm's ExitPromptError handler.
        Err(_) => pnpm_executor::exit(1),
    }
}

/// The `--filter` arguments that make the install the gate spawns select the
/// same projects as the gated command.
///
/// The gate installs in the directory the command was given, so the selectors
/// resolve there the way they did for the command. Under dedicated
/// per-project lockfiles the gate installs inside each selected project
/// directory instead, where the command's selectors need not select the
/// project, and such an install already covers the project.
fn warn_skipped_pnp(reporter: ReporterType) -> miette::Result<()> {
    warn(
        matches!(reporter, ReporterType::Silent),
        "verify-deps-before-run does not work with node-linker=pnp",
    );
    Ok(())
}

/// The arguments of the install the gate spawns in `dir`: `install_args`
/// and the project selection. A recorded dependency-filtered install is
/// repeated with its own selectors, rebased from the workspace root to `dir`.
/// Otherwise the gated command's selection applies, since a filtered `run`
/// or `exec` only selected some of the workspace's projects.
fn gate_install_args(
    mut install_args: Vec<String>,
    dependency_filters: &[String],
    dir: &Path,
    config: &Config,
) -> Vec<String> {
    if dependency_filters.is_empty() {
        install_args.extend(install_selection_args(config));
        return install_args;
    }
    let workspace_root = deps_install_root(dir, config);
    install_args.extend(
        dependency_filters
            .iter()
            .filter_map(|selector| {
                let split = split_dependency_selector(selector).ok()?;
                let dependency_part = &selector[split.project.len()..];
                let project = rebase_project_selector(split.project, &workspace_root, dir);
                Some(format!("--filter={project}{dependency_part}"))
            }),
    );
    install_args
}

fn install_selection_args(config: &Config) -> Vec<String> {
    if config.shares_one_lockfile() {
        filter_selector_args(&config.filter, &config.filter_prod, &config.filter_order)
    } else {
        Vec::new()
    }
}

/// The `--filter` / `--filter-prod` arguments that reproduce the gated
/// command's project selection in the install the gate spawns. Each selector
/// also selects its dependencies, because a selected project needs the
/// workspace projects it depends on installed too.
fn filter_selector_args(
    filters: &[String],
    filter_prod: &[String],
    filter_order: &[pnpm_config::FilterSource],
) -> Vec<String> {
    pnpm_config::ordered_filter_entries(filters, filter_prod, filter_order)
        .into_iter()
        .map(|(source, selector)| {
            let flag = match source {
                pnpm_config::FilterSource::Filter => "--filter",
                pnpm_config::FilterSource::FilterProd => "--filter-prod",
            };
            format!("{flag}={}", with_dependencies(selector))
        })
        .collect()
}

pub(crate) fn with_dependencies(selector: &str) -> String {
    if selector.starts_with('!') || selector.ends_with("...") {
        selector.to_string()
    } else {
        format!("{selector}...")
    }
}

/// The command line's setting overrides, which the install inherits.
/// They stay out of the prompt, which could otherwise print a credential
/// such as `--config.//registry.example/:_authToken=...`.
pub(crate) fn install_config_args(config: &Config) -> impl Iterator<Item = String> {
    let raw = config.cli.npmrc_tokens
        .iter()
        .map(|(key, value)| {
            let resolved = match pnpm_config::naming_cases::to_kebab_case(key).as_str() {
                "lockfile-dir" => config.lockfile_dir.as_deref().map(Path::display),
                "store-dir" if !value.is_empty() => Some(config.store_dir.root().display()),
                "state-dir" if !value.is_empty() => Some(config.state_dir.display()),
                "global-dir" => config.global_dir.as_deref().map(Path::display),
                _ => None,
            };
            match resolved {
                Some(path) => format!("--config.{key}={path}"),
                None => format!("--config.{key}={value}"),
            }
        });
    let npmrc_auth_file = config.npmrc_auth_file
        .as_deref()
        .map(resolve_against_current_dir)
        .map(|path| format!("--npmrc-auth-file={}", path.display()));
    let ignore_workspace =
        config.workspace_search_skipped.then(|| "--ignore-workspace".to_string());
    let workspace_packages = cli_list_args(
        config,
        "workspacePackagePatterns",
        "workspace-packages",
        config.workspace_package_patterns.as_deref().unwrap_or_default(),
    );
    let test_pattern = cli_list_args(config, "testPattern", "test-pattern", &config.test_pattern);
    let changed_files_ignore_pattern = cli_list_args(
        config,
        "changedFilesIgnorePattern",
        "changed-files-ignore-pattern",
        &config.changed_files_ignore_pattern,
    );
    raw.chain(npmrc_auth_file)
        .chain(ignore_workspace)
        .chain(workspace_packages)
        .chain(test_pattern)
        .chain(changed_files_ignore_pattern)
}

/// `values` as one `--<flag>=<value>` each when the command line set the
/// `setting`, else nothing: a value from the workspace manifest or the
/// environment reaches the install on its own.
fn cli_list_args<'a>(
    config: &'a Config,
    setting: &str,
    flag: &'a str,
    values: &'a [String],
) -> impl Iterator<Item = String> + 'a {
    config.cli_settings
        .contains(setting)
        .then_some(values)
        .into_iter()
        .flatten()
        .map(move |value| format!("--{flag}={value}"))
}

fn resolve_against_current_dir(path: &Path) -> std::path::PathBuf {
    if path.is_relative() {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => path.to_path_buf(),
        }
    } else {
        path.to_path_buf()
    }
}

#[cfg(test)]
mod tests;
