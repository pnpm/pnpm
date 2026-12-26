//! Script overrides for built-in commands, per
//! <https://pnpm.io/scripts#built-in-command-and-script-name-conflicts>.

use super::{
    dispatch::RunCtx,
    recursive::RecursiveExecutionArgs,
    run::RunArgs,
};
use crate::{
    config_overrides::names_setting,
    parse_boundary::CommandLineSplit,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config::Config;
use pnpm_fs::lexical_normalize;
use pnpm_package_manifest::PackageManifest;
use pnpm_workspace::safe_read_project_manifest_only;
use std::{
    ffi::OsString,
    sync::atomic::Ordering,
};

/// `pnpm <command>` was invoked from a subdirectory of a workspace whose
/// root `package.json` declares a `<command>` script. pnpm refuses to run
/// the built-in from the subdirectory in that case (it would shadow the
/// root script), and directs the user to `pnpm run <script>` at the root.
#[derive(Debug, Display, Error, Diagnostic)]
#[display(
    "The workspace root has a \"{command}\" script, so the built-in \"pnpm {command}\" command cannot run from a subdirectory"
)]
#[diagnostic(
    code(ERR_PNPM_SCRIPT_OVERRIDE_IN_WORKSPACE_ROOT),
    help("Run \"pnpm run {command}\" from the workspace root to execute the script")
)]
struct ScriptOverrideInWorkspaceRoot {
    command: String,
}

/// The built-in commands a same-named script replaces, under every name
/// they answer to.
pub(crate) const OVERRIDABLE_COMMANDS: &[&str] =
    &["clean", "purge", "setup", "deploy", "rebuild", "rb", "tasks"];

/// The command line as typed, for a same-named script that replaces the
/// built-in command.
pub(crate) struct TypedCommandLine {
    /// Whether a `pm` prefix forced the built-in command. See
    /// [`crate::pm_prefix`].
    pub(crate) builtin_command_forced: bool,
    /// `argv` (program name at index 0) after the `pm` prefix is stripped
    /// and the settings are extracted, before the passes that rewrite the
    /// command's own tokens.
    argv: Vec<OsString>,
    /// Why the built-in command rejected the command line, when only a
    /// same-named script can run it. See [`Self::defer_rejection`].
    rejection: Option<clap::Error>,
}

impl TypedCommandLine {
    pub(crate) fn new(argv: Vec<OsString>, builtin_command_forced: bool) -> Self {
        Self { builtin_command_forced, argv, rejection: None }
    }

    /// The command lines to parse and scan instead of one the built-in
    /// command rejected, for a built-in command a script may replace. A
    /// script takes arguments the built-in command does not accept, so pnpm
    /// parses only its own.
    pub(crate) fn retry_for_script(&self) -> Option<ScriptRetry> {
        if self.builtin_command_forced {
            return None;
        }
        let split = self
            .split()
            .filter(|split| {
                split
                    .command_name()
                    .to_str()
                    .is_some_and(|name| OVERRIDABLE_COMMANDS.contains(&name))
            })?;
        Some(ScriptRetry {
            parsed: split.with_pnpm_arguments_only(),
            scanned: split.with_declared_arguments_only(),
        })
    }

    fn split(&self) -> Option<CommandLineSplit<'_>> {
        CommandLineSplit::of(&self.argv, names_setting)
    }

    /// Keep the built-in command's rejection of the command line, which
    /// [`resolve`] reports if no script replaces the command.
    pub(crate) fn defer_rejection(&mut self, rejection: clap::Error) {
        self.rejection = Some(rejection);
    }

    /// The tokens typed after the command name that belong to the command.
    /// pnpm's settings and top-level options stay with pnpm: a
    /// `--config.<key>=<value>` or a proxy URL may carry credentials, and
    /// the script's command line is echoed to the output.
    fn script_arguments(&self) -> Vec<String> {
        self.split()
            .map(|split| split.script_arguments())
            .unwrap_or_default()
            .iter()
            .map(|argument| argument.to_string_lossy())
            .map(std::borrow::Cow::into_owned)
            .collect()
    }
}

/// A command line the built-in command rejected, without the arguments
/// pnpm does not read.
pub(crate) struct ScriptRetry {
    /// Only pnpm's options: what clap parses.
    pub(crate) parsed: Vec<OsString>,
    /// Without what only a script takes: what the checks ahead of the
    /// command read, as they read a command line clap accepts.
    pub(crate) scanned: Vec<OsString>,
}

/// Resolve a same-named script that replaces an overridable built-in
/// command, returning the `pnpm run <command>` invocation to dispatch.
/// `None` means the built-in command should run.
///
/// `command_name` is the name as typed, so each alias looks up its own
/// script: `pnpm rb` runs an `rb` script, not a `rebuild` one.
///
/// A caller that has no other use for `Config` can keep the load behind
/// its own [`TypedCommandLine::builtin_command_forced`] test.
pub(crate) fn resolve(
    ctx: &RunCtx<'_>,
    config: &Config,
    command_name: &str,
) -> miette::Result<Option<RunArgs>> {
    let run_args = resolve_from_project(ctx, command_name)?;
    if run_args.is_none() {
        check_workspace_root_script(ctx, config, command_name)?;
    }
    Ok(run_args)
}

/// The first step of [`resolve`]: the script of the current project that
/// replaces the built-in command. It reads only the project manifest, so
/// a caller can run it before it loads `Config`. When it returns `None`,
/// the caller finishes with [`check_workspace_root_script`].
pub(crate) fn resolve_from_project(
    ctx: &RunCtx<'_>,
    command_name: &str,
) -> miette::Result<Option<RunArgs>> {
    if ctx.typed_command.builtin_command_forced {
        return Ok(None);
    }
    if !declares_script(safe_read_project_manifest_only(ctx.locations.dir)?.as_ref(), command_name)
    {
        return Ok(None);
    }
    ctx.builtin_replaced_by_script.store(true, Ordering::Relaxed);
    Ok(Some(RunArgs {
        script: RunArgs::script(command_name.to_owned(), ctx.typed_command.script_arguments()),
        if_present: false,
        sequential: false,
        dry_run: false,
        json: false,
        workspace: RecursiveExecutionArgs {
            resume_from: None,
            report_summary: false,
            no_bail: false,
            sort: true,
            reverse: false,
            parallel: false,
        },
    }))
}

pub(crate) fn check_workspace_root_script(
    ctx: &RunCtx<'_>,
    config: &Config,
    command_name: &str,
) -> miette::Result<()> {
    if ctx.typed_command.builtin_command_forced {
        return Ok(());
    }
    exit_on_deferred_rejection(ctx);
    let dir = ctx.locations.dir;
    if let Some(workspace_dir) = config.workspace_dir.as_deref()
        && lexical_normalize(workspace_dir) != lexical_normalize(dir)
        && declares_script(safe_read_project_manifest_only(workspace_dir)?.as_ref(), command_name)
    {
        return Err(ScriptOverrideInWorkspaceRoot { command: command_name.to_string() }.into());
    }
    Ok(())
}

/// Exit with the error the built-in command deferred, once no project
/// script took the command line. See [`TypedCommandLine::defer_rejection`].
pub(crate) fn exit_on_deferred_rejection(ctx: &RunCtx<'_>) {
    if let Some(rejection) = &ctx.typed_command.rejection {
        // A diagnostic that cannot be printed still ends the command with
        // its code, as clap's own `exit` does.
        let _ = rejection.print();
        pnpm_executor::exit(rejection.exit_code());
    }
}

/// Whether `manifest` declares a `command_name` script with a body to run.
///
/// An empty script runs nothing, and pnpm reads it as no script at all, so
/// it leaves the built-in command in place.
fn declares_script(manifest: Option<&PackageManifest>, command_name: &str) -> bool {
    let Some(manifest) = manifest else { return false };
    matches!(manifest.script(command_name, true), Ok(Some(script)) if !script.is_empty())
}
