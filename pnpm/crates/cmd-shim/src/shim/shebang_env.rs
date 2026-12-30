//! The variables a shebang such as `#!/usr/bin/env -S KEY=value node` sets, in
//! each shim flavor.

use super::{
    cmd_escape,
    pwsh_quote,
    quoting::pwsh_escape_double_quoted,
    sh_single_quote,
};
use pnpm_package_manifest::{
    EnvAssignment,
    ScriptRuntime,
};
use std::fmt::Write as _;

pub(super) fn runtime_env(runtime: Option<&ScriptRuntime>) -> &[EnvAssignment] {
    runtime.map(|runtime| runtime.env.as_slice()).unwrap_or_default()
}

/// Whether the program of `runtime` is one, and not an operand of `env` that
/// [`parse_shebang`](super::parse_shebang) cannot read, such as `KEY='a b'` or
/// `-i`.
pub(super) fn names_interpreter(runtime: &ScriptRuntime) -> bool {
    runtime.prog
        .as_deref()
        .is_none_or(|prog| prog.starts_with('/') || !prog.starts_with('-') && !prog.contains('='))
}

/// Variables a shebang cannot set on Windows. A `PATH` written for POSIX names
/// no directory there, and it or a `PATHEXT` would hide the interpreter. A
/// `.cmd` shim reads the others after its target ran, to restore the code page
/// and return the exit code.
const WINDOWS_UNSETTABLE_VARIABLES: [&str; 5] =
    ["ERRORLEVEL", "PATH", "PATHEXT", "SYSTEMROOT", "_PNPM_CODEPAGE"];

/// `runtime` with the variables that a Windows host, where the case of a name
/// does not matter, can take from a shebang.
pub(super) fn for_windows_host(mut runtime: ScriptRuntime) -> ScriptRuntime {
    runtime.env.retain(|assignment| {
        !WINDOWS_UNSETTABLE_VARIABLES
            .iter()
            .any(|name| assignment.name.eq_ignore_ascii_case(name))
    });
    for EnvAssignment { name, .. } in &mut runtime.env {
        if name.eq_ignore_ascii_case("NODE_OPTIONS") {
            name.make_ascii_uppercase();
        }
    }
    runtime
}

/// Variables a shebang cannot set through the sh shim, which exports the
/// shebang's variables before it picks the program to run.
const SH_UNEXPORTABLE_VARIABLES: [&str; 35] = [
    // The shim reads or assigns these after that point.
    "basedir",
    "basedir_abs",
    "basedir_win",
    "exe",
    "msys",
    "new_node_path",
    "node_path_sep",
    // bash refuses to assign these, which ends a script it runs as `sh`.
    "BASHOPTS",
    "BASH_ARGC",
    "BASH_ARGV",
    "BASH_LINENO",
    "BASH_SOURCE",
    "BASH_VERSINFO",
    "EUID",
    "FUNCNAME",
    "GROUPS",
    "PPID",
    "SHELLOPTS",
    "UID",
    // bash gives these a value of its own, whatever a script assigns.
    "BASHPID",
    "BASH_ALIASES",
    "BASH_CMDS",
    "BASH_COMMAND",
    "BASH_MONOSECONDS",
    "BASH_SUBSHELL",
    "DIRSTACK",
    "EPOCHREALTIME",
    "EPOCHSECONDS",
    "HISTCMD",
    "LINENO",
    "RANDOM",
    "SHLVL",
    "SRANDOM",
    "_",
    // dash ends the script when the value is not a number.
    "OPTIND",
];

pub(super) fn is_env_sh_exportable(env: &[EnvAssignment]) -> bool {
    env.iter()
        .all(|assignment| !SH_UNEXPORTABLE_VARIABLES.contains(&assignment.name.as_str()))
}

pub(super) fn write_sh_env(sh: &mut String, env: &[EnvAssignment]) {
    for assignment in env {
        let name = &assignment.name;
        let value = sh_single_quote(&assignment.value);
        if assignment.extends_callers_value() {
            writeln!(sh, r#"export {name}="${{{name}:+${name} }}"{value}"#).unwrap();
        } else {
            writeln!(sh, "export {name}={value}").unwrap();
        }
    }
}

/// The caller's value goes through delayed expansion, which cmd.exe does after
/// it has read the line. A `%NAME%` would let a quote in the value end the
/// quoted part of the line, and an `&` after it start another command. The
/// `SETLOCAL` that turns delayed expansion off keeps the new value, and the end
/// of the batch file closes both scopes.
pub(super) fn write_cmd_env(cmd: &mut String, env: &[EnvAssignment]) {
    for assignment in env {
        let name = &assignment.name;
        let value = cmd_escape(&assignment.value);
        if assignment.extends_callers_value() {
            write!(
                cmd,
                "@SETLOCAL EnableDelayedExpansion\r\n@IF DEFINED {name} SET \"{name}=!{name}! {value}\"\r\n@IF NOT DEFINED {name} SET \"{name}={value}\"\r\n@SETLOCAL DisableDelayedExpansion\r\n",
            )
            .unwrap();
        } else {
            write!(cmd, "@SET \"{name}={value}\"\r\n").unwrap();
        }
    }
}

/// Set `env` for the commands up to [`write_pwsh_env_end`]. What a script
/// assigns to `$env:` stays set in the session that ran it, so the caller's
/// values are put back in a `finally` block, which Ctrl+C runs too.
pub(super) fn write_pwsh_env_start(pwsh: &mut String, env: &[EnvAssignment]) {
    if env.is_empty() {
        return;
    }
    let caller_values = env
        .iter()
        .map(|assignment| format!("$env:{}", assignment.name))
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(pwsh, "$caller_env=@({caller_values})\ntry {{").unwrap();
    for assignment in env {
        let name = &assignment.name;
        if assignment.extends_callers_value() {
            let value = pwsh_escape_double_quoted(&assignment.value);
            writeln!(pwsh, r#"$env:{name}="$env:{name} {value}".Trim()"#).unwrap();
        } else {
            writeln!(pwsh, "$env:{name}={}", pwsh_quote(&assignment.value)).unwrap();
        }
    }
}

/// `restore_node_path` is the statement that undoes the shim's own `NODE_PATH`.
/// An interpreter that does not exist ends the `try` block before the shim
/// gets to that statement.
pub(super) fn write_pwsh_env_end(
    pwsh: &mut String,
    env: &[EnvAssignment],
    restore_node_path: Option<&str>,
) {
    if env.is_empty() {
        return;
    }
    writeln!(pwsh, "}} finally {{").unwrap();
    if let Some(restore_node_path) = restore_node_path {
        writeln!(pwsh, "{restore_node_path}").unwrap();
    }
    for (index, EnvAssignment { name, .. }) in env.iter().enumerate() {
        writeln!(pwsh, "$env:{name}=$caller_env[{index}]").unwrap();
    }
    writeln!(pwsh, "}}").unwrap();
}
