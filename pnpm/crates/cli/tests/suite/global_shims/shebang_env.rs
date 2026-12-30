//! Variables the shebang of a global target assigns through `env`.

use super::{
    shim_command,
    write_script,
};
use command_extra::CommandExtra;
use std::{
    fs,
    process::Command,
};
use tempfile::TempDir;

/// A command that runs, outside of any project, the global shim of a script
/// with `shebang` and `body`.
fn global_script_command(root: &TempDir, shebang: &str, body: &str) -> Command {
    let target = root.path().join("global/node_modules/tool/cli.js");
    write_script(&target, "");
    fs::write(&target, format!("{shebang}\n{body}\n")).unwrap();
    let cwd = root.path().join("outside");
    fs::create_dir_all(&cwd).unwrap();
    shim_command(root, &cwd, "tool", target.to_str().unwrap()).without_env("NODE_OPTIONS")
}

fn assert_prints(mut command: Command, expected: &str) {
    let output = command.output().unwrap();
    assert!(output.status.success(), "stderr:\n{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), expected);
}

/// The variables reach the target, and are not taken for the interpreter.
#[test]
fn global_fallback_sets_the_variables_the_shebang_assigns() {
    let root = tempfile::tempdir().unwrap();
    let command = global_script_command(
        &root,
        "#!/usr/bin/env -S SHIM_FIRST=1 SHIM_SECOND=a=b node --no-warnings",
        "console.log(process.env.SHIM_FIRST, process.env.SHIM_SECOND, ...process.execArgv, ...process.argv.slice(2))",
    );
    assert_prints(command.with_arg("--flag"), "1 a=b --no-warnings --flag");
}

/// The extension names the interpreter when an assignment has quotes, as it does
/// for a `node_modules/.bin` shim.
#[test]
fn global_fallback_runs_a_script_whose_shebang_quotes_a_variable() {
    let root = tempfile::tempdir().unwrap();
    let command = global_script_command(
        &root,
        "#!/usr/bin/env -S SHIM_FIRST=1 SHIM_SECOND='a b' node",
        "console.log('ran', ...process.argv.slice(2))",
    );
    assert_prints(command.with_arg("--flag"), "ran --flag");
}

/// pnpm passes module loaders and the `nodeOptions` setting in `NODE_OPTIONS`.
#[test]
fn global_fallback_extends_the_callers_node_options() {
    let root = tempfile::tempdir().unwrap();
    let command = global_script_command(
        &root,
        "#!/usr/bin/env -S NODE_OPTIONS=--no-warnings NODE_OPTIONS=--trace-exit node",
        "console.log(process.env.NODE_OPTIONS)",
    );
    assert_prints(
        command.with_env("NODE_OPTIONS", "--no-deprecation"),
        "--no-deprecation --no-warnings --trace-exit",
    );
}
