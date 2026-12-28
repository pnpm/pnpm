pub(crate) use environment::script_environment;
pub(in crate::cli_args) use execution::add_project_script_env;
pub(super) use execution::{
    RunContext,
    get_run_script_commands,
    run_stages,
};
pub(crate) use injected_sync::project_modules_dirs;
pub(super) use listing::ScriptSelector;
pub(super) use recursive::task_declaration;

use super::{
    exec::{
        ExecArgs,
        ExecDirs,
        ExecError,
    },
    reporter::{
        ReporterType,
        reporter_emit,
        script_output_colors,
        suppresses_info_output,
    },
};
use clap::Args;
use derive_more::{
    Display,
    Error,
};

use execution::{
    MissingScript,
    ScriptOutcome,
    run_selected_scripts,
    script_concurrency,
    script_extra_env,
    selected_scripts,
};
use filter_hint::filter_placement_hint;

use listing::render_project_commands;
use miette::Diagnostic;
use pnpm_config::Config;
use pnpm_executor::{
    ProcessTracker,
    ScriptExit,
    ScriptOutput,
};
use pnpm_package_manifest::PackageManifest;
use pnpm_workspace::{
    ReadProjectManifestOnlyError,
    read_project_manifest_only,
};
use recursive::{
    RecursiveRunError,
    RecursiveRunOutcome,
};
use std::{
    env,
    path::{
        Path,
        PathBuf,
    },
    sync::Mutex,
};

mod environment;
mod filter_hint;
mod recursive;

#[derive(Debug, Args)]
#[expect(clippy::struct_excessive_bools, reason = "flags mirror `pnpm run`'s CLI options")]
pub struct RunArgs {
    /// A pre-defined package script followed by the arguments passed to
    /// it. When empty, the available scripts are listed.
    // One positional rather than a script name plus a separate argument
    // list, so parsing stops *at* the script name, pnpm puts `run` in
    // `SPECIALLY_ESCAPED_CMDS` to the same effect. Every later token
    // reaches the script verbatim, including a `--` separator and
    // anything shaped like a pnpm flag. Splitting the two lets clap keep
    // parsing past the script name, which swallows both
    // (pnpm/pnpm#13295). `exec` / `dlx` / `with` take the same shape.
    #[clap(trailing_var_arg = true, allow_hyphen_values = true)]
    pub script: Vec<String>,
    /// Avoid exiting with a non-zero exit code when the script is undefined.
    #[clap(long)]
    pub if_present: bool,
    /// Run the specified scripts one by one.
    #[clap(long, short = 's')]
    pub sequential: bool,
    /// Print the task graph a recursive run would execute, without
    /// running anything. Only meaningful together with the global `-r` /
    /// `--recursive` flag.
    #[clap(long = "dry-run")]
    pub dry_run: bool,
    /// With `--dry-run`, print the tasks and their resolved dependency
    /// edges as JSON.
    #[clap(long)]
    pub json: bool,
    #[clap(flatten)]
    pub workspace: super::recursive::RecursiveExecutionArgs,
}

/// Errors from `pnpm run`, including the hidden-script rejections from
/// the script filter.
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum RunError {
    #[diagnostic(transparent)]
    Manifest(#[error(source)] ReadProjectManifestOnlyError),

    #[display("Missing script: {script}")]
    #[diagnostic(code(ERR_PNPM_NO_SCRIPT), help("{hint}"))]
    NoScript { script: String, hint: String },

    #[display("Script \"{script}\" is hidden and cannot be run directly")]
    #[diagnostic(
        code(ERR_PNPM_HIDDEN_SCRIPT),
        help(r#"Scripts starting with "." are hidden and can only be called from other scripts."#)
    )]
    HiddenScript { script: String },

    #[display("All matched scripts are hidden and cannot be run directly: {scripts}")]
    #[diagnostic(
        code(ERR_PNPM_HIDDEN_SCRIPT),
        help(r#"Scripts starting with "." are hidden and can only be called from other scripts."#)
    )]
    AllHidden { scripts: String },

    #[display("Command \"{command}\" not found")]
    #[diagnostic(code(ERR_PNPM_RECURSIVE_EXEC_FIRST_FAIL), help("{hint}"))]
    NoScriptOrCommand { command: String, hint: String },

    #[display("Missing script start or file server.js")]
    #[diagnostic(code(ERR_PNPM_NO_SCRIPT_OR_SERVER))]
    NoScriptOrServer,

    #[display("RegExp flags are not supported in script command selector")]
    #[diagnostic(code(ERR_PNPM_UNSUPPORTED_SCRIPT_COMMAND_FORMAT))]
    UnsupportedScriptCommandFormat,

    #[display("Some scripts failed: {failed} of {total}")]
    #[diagnostic(code(ERR_PNPM_RUN_FAILED), help("{hint}"))]
    SomeScriptsFailed {
        failed: usize,
        total: usize,
        hint: String,
        /// The exit of the failed script with the highest exit code, which
        /// is how pnpm ends.
        exit: ScriptExit,
    },

    #[display("The --dry-run option is only supported with recursive runs")]
    #[diagnostic(
        code(ERR_PNPM_DRY_RUN_NOT_RECURSIVE),
        help(
            r#"Use "pnpm -r run --dry-run <script>" to print the task graph of a recursive run."#
        )
    )]
    DryRunNotRecursive,
}

/// How pnpm ends for an `error` that reports failed scripts. `None` for any
/// other failure.
pub(crate) fn failed_script_exit(error: &miette::Report) -> Option<ScriptExit> {
    if let Some(RunError::SomeScriptsFailed { exit, .. }) = error.downcast_ref() {
        return Some(*exit);
    }
    match error.downcast_ref()? {
        RecursiveRunError::RecursiveFail { exit, .. }
        | RecursiveRunError::RecursiveRunFirstFail { exit, .. } => Some(*exit),
        _ => None,
    }
}

impl RunError {
    /// Every argument after the script name belongs to the script, so a
    /// `--filter` there selected no projects.
    fn no_script(script_name: &str, args: &[String]) -> Self {
        let not_found = format!(r#"Command "{script_name}" not found."#);
        let hint = match filter_placement_hint(script_name, args) {
            Some(placement) => format!("{not_found} {placement}"),
            None => not_found,
        };
        RunError::NoScript { script: script_name.to_owned(), hint }
    }
}

impl RunArgs {
    /// Build the positional from a script name and its arguments, for the
    /// paths that synthesize a `run` rather than parsing one.
    pub(super) fn script<Args>(name: String, args: Args) -> Vec<String>
    where
        Args: IntoIterator<Item = String>,
    {
        std::iter::once(name).chain(args).collect()
    }

    /// The script to run, or `None` when `run` was given no positional and
    /// should list the available scripts instead.
    pub(super) fn script_name(&self) -> Option<&str> {
        self.script.first().map(String::as_str)
    }

    /// The arguments to forward to the script, verbatim.
    pub(super) fn script_args(&self) -> &[String] {
        self.script.get(1..).unwrap_or_default()
    }

    /// Execute the subcommand in `dir`. `silent` suppresses the
    /// `$ <script>` echo (set when the reporter is `silent`).
    ///
    /// On a non-zero script exit code this terminates the process with
    /// the same code, matching pnpm where a failing script sets the
    /// process exit code.
    ///
    /// The `resume_from` / `report_summary` fields are only meaningful
    /// for the recursive path (see [`Self::run_recursive`]) and are
    /// ignored here. `no_bail` applies to a `/pattern/` run and, as in
    /// pnpm 11, to a single selected script: every script runs, and the
    /// command ends with [`RunError::SomeScriptsFailed`] if any failed.
    pub fn run(self, dir: &Path, config: &Config, reporter: ReporterType) -> miette::Result<()> {
        self.run_inner(ExecDirs::same(dir), config, reporter, MissingScript::ReportError)
    }

    /// Like [`Self::run`], but a name that matches no script is handed to
    /// `exec`, which runs it in `dirs.run`.
    pub fn run_fallback(
        self,
        dirs: ExecDirs<'_>,
        config: &Config,
        reporter: ReporterType,
    ) -> miette::Result<()> {
        self.run_inner(dirs, config, reporter, MissingScript::FallbackToExec)
    }

    fn run_inner(
        self,
        dirs: ExecDirs<'_>,
        config: &Config,
        reporter: ReporterType,
        missing_script: MissingScript,
    ) -> miette::Result<()> {
        let dir = dirs.project;
        // Before the dependency verification: an unsupported flag must
        // fail before anything can trigger an install or a prompt.
        if self.dry_run {
            return Err(RunError::DryRunNotRecursive.into());
        }
        // Before the manifest is read, so a mistyped command in a
        // directory without a project skips the check instead of
        // spawning a doomed install (see check_deps_status_before_run_at).
        super::verify_deps::verify_deps_before_run(dir, &[dir], config, reporter)?;
        let Some((script_name, args)) = self.script.split_first() else {
            let manifest = read_project_manifest_only(dir).map_err(RunError::Manifest)?;
            pnpm_diagnostics::println!("{}", render_project_commands(manifest.value(), None));
            return Ok(());
        };
        let manifest = match read_project_manifest_only(dir) {
            Ok(manifest) => manifest,
            Err(err @ ReadProjectManifestOnlyError::NoImporterManifestFound { .. }) => {
                match missing_script {
                    MissingScript::FallbackToExec => {
                        return exec_fallback(script_name, args, dirs, config);
                    }
                    MissingScript::ReportError => return Err(RunError::Manifest(err).into()),
                }
            }
            Err(err) => return Err(RunError::Manifest(err).into()),
        };

        let specified = selected_scripts(&manifest, dir, script_name)?;
        if specified.is_empty() {
            return self.no_matching_script(script_name, args, dirs, config, missing_script);
        }
        self.run_scripts_here(dir, &manifest, config, reporter, specified, args)
    }

    /// Run the selected scripts of the project at `dir`, several at once
    /// when the concurrency allows it.
    fn run_scripts_here(
        &self,
        dir: &Path,
        manifest: &PackageManifest,
        config: &Config,
        reporter: ReporterType,
        specified: Vec<String>,
        args: &[String],
    ) -> miette::Result<()> {
        let extra_env = script_extra_env(config, dir, manifest.value()["name"].as_str());
        let init_cwd: PathBuf = env::current_dir().unwrap_or_else(|_| dir.to_path_buf());
        let concurrency =
            script_concurrency(config, specified.len(), self.workspace.parallel, self.sequential);
        // Several scripts running at once share this process's terminal,
        // so their output is prefixed. Their children are tracked only
        // when a failure should cancel the siblings still running, which
        // `--no-bail` rules out.
        let interleaved = specified.len() > 1 && concurrency > 1;
        let bail = !self.workspace.no_bail;
        let process_tracker = (interleaved && bail).then(ProcessTracker::foreground);
        let dep_path = dir.to_string_lossy().into_owned();
        let ctx = RunContext {
            manifest,
            dir,
            init_cwd: &init_cwd,
            config,
            extra_env: &extra_env,
            silent: suppresses_info_output(reporter),
            output: if interleaved {
                ScriptOutput::Streamed {
                    dep_path: &dep_path,
                    emit: reporter_emit(reporter),
                    color: script_output_colors(),
                }
            } else {
                ScriptOutput::Inherit
            },
            process_tracker: process_tracker.as_ref(),
            emit: reporter_emit(reporter),
        };
        let outcome = ScriptOutcome {
            failures: Mutex::new(Vec::new()),
            abort: Mutex::new(None),
            process_tracker: process_tracker.as_ref(),
            bail,
            scripts: specified,
        };
        run_selected_scripts(&ctx, &outcome, args, concurrency)?;
        outcome.into_result()
    }

    /// Execute the subcommand across the `--filter`-selected workspace
    /// projects, in topological order. The recursive counterpart of
    /// [`Self::run`], selected when the global `-r` / `--recursive` flag is set.
    pub fn run_recursive(
        &self,
        config: &Config,
        dir: &Path,
        reporter: ReporterType,
    ) -> miette::Result<()> {
        recursive::run_recursive(self, config, dir, reporter, false).map(drop)
    }

    /// Like [`Self::run_recursive`], but when no selected project has a
    /// script the name matches, the command is handed to a recursive
    /// `exec` over the same selection.
    pub fn run_recursive_fallback(
        &self,
        config: &Config,
        dir: &Path,
        reporter: ReporterType,
    ) -> miette::Result<()> {
        match recursive::run_recursive(self, config, dir, reporter, true)? {
            RecursiveRunOutcome::Done => Ok(()),
            RecursiveRunOutcome::NoMatchingScript => ExecArgs {
                command: self.script.clone(),
                shell_mode: false,
                workspace: self.workspace.clone(),
            }
            .run_recursive(config, dir, reporter),
        }
    }
}

/// Hand a name that matches no script to `exec`. When `exec` finds no such
/// command either, the error says where a trailing filter option belongs.
fn exec_fallback(
    script_name: &str,
    args: &[String],
    dirs: ExecDirs<'_>,
    config: &Config,
) -> miette::Result<()> {
    let result = exec_script_name(script_name.to_owned(), args, dirs, config);
    let Some(hint) = filter_placement_hint(script_name, args) else {
        return result;
    };
    result.map_err(|report| match report.downcast::<ExecError>() {
        Ok(ExecError::CommandNotFound { command }) => {
            RunError::NoScriptOrCommand { command, hint }.into()
        }
        Ok(error) => error.into(),
        Err(report) => report,
    })
}

fn exec_script_name(
    script_name: String,
    args: &[String],
    dirs: ExecDirs<'_>,
    config: &Config,
) -> miette::Result<()> {
    ExecArgs {
        command: RunArgs::script(script_name, args.iter().cloned()),
        shell_mode: false,
        workspace: crate::cli_args::recursive::RecursiveExecutionArgs {
            resume_from: None,
            report_summary: false,
            no_bail: false,
            sort: true,
            reverse: false,
            parallel: false,
        },
    }
    .run_verified(dirs, config)
}

#[cfg(test)]
mod tests;

mod execution;

mod injected_sync;

mod lifecycle_failure;

mod listing;
