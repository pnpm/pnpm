//! Script overrides for built-in commands, per
//! <https://pnpm.io/scripts#built-in-command-and-script-name-conflicts>.

use super::{
    dispatch::RunCtx,
    recursive::RecursiveExecutionArgs,
    run::RunArgs,
};
use crate::parse_boundary::command_arguments;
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
}

impl TypedCommandLine {
    pub(crate) fn new(argv: Vec<OsString>, builtin_command_forced: bool) -> Self {
        Self { builtin_command_forced, argv }
    }

    /// The positionals and the command's own options typed after the
    /// command name. pnpm's settings and top-level options stay with pnpm:
    /// a `--config.<key>=<value>` or a proxy URL may carry credentials, and
    /// the script's command line is echoed to the output.
    fn script_arguments(&self) -> Vec<String> {
        command_arguments(&self.argv)
            .into_iter()
            .map(|argument| argument.to_string_lossy())
            .map(std::borrow::Cow::into_owned)
            .collect()
    }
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
    if ctx.typed_command.builtin_command_forced {
        return Ok(None);
    }
    let dir = ctx.locations.dir;
    if declares_script(safe_read_project_manifest_only(dir)?.as_ref(), command_name) {
        ctx.builtin_replaced_by_script.store(true, Ordering::Relaxed);
        return Ok(Some(RunArgs {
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
        }));
    }
    if let Some(workspace_dir) = config.workspace_dir.as_deref()
        && lexical_normalize(workspace_dir) != lexical_normalize(dir)
        && declares_script(safe_read_project_manifest_only(workspace_dir)?.as_ref(), command_name)
    {
        return Err(ScriptOverrideInWorkspaceRoot { command: command_name.to_string() }.into());
    }
    Ok(None)
}

/// Whether `manifest` declares a `command_name` script with a body to run.
///
/// An empty script runs nothing, and pnpm reads it as no script at all, so
/// it leaves the built-in command in place.
fn declares_script(manifest: Option<&PackageManifest>, command_name: &str) -> bool {
    let Some(manifest) = manifest else { return false };
    matches!(manifest.script(command_name, true), Ok(Some(script)) if !script.is_empty())
}
