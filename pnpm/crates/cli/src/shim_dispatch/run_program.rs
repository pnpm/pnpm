//! Running the program a dispatch resolved to: by replacing this process
//! with it, or in a child this process waits for.

use super::{
    ShimInvocation,
    ShimTarget,
    rust_toolchain::{
        RUST_SHIM_PACKAGE,
        run_next_on_path,
    },
    unmark_preparation,
};
use crate::process::Command;
use pnpm_cmd_shim::{
    EnvAssignment,
    Host as CmdShimHost,
    ScriptRuntime,
    search_script_runtime,
};
use pnpm_store_dir::PrivateInstall;
use std::{
    ffi::{
        OsStr,
        OsString,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// Run the global target the way a direct cmd-shim would: a script runs with
/// the variables its shebang sets, under the interpreter it names, taken from
/// the bin dir when a sibling of that name is installed there (so a global
/// tool runs on the global `node` shim) and from `PATH` otherwise; anything
/// else executes as it is. A target-less shim has nothing to run and says so.
pub(super) fn run_global_target(shim: &ShimInvocation<'_>, args: &[OsString]) -> i32 {
    let target = match shim.target {
        ShimTarget::Installed(target) => target,
        ShimTarget::Executable(target) => {
            return exec_program(&pnpm_fs::lexical_normalize(&shim.bin_dir.join(target)), args);
        }
        ShimTarget::WithRustup { rustup, target } => return exec_with_rustup(rustup, target, args),
        // The Rust shims stand in front of the toolchains on `PATH`, so
        // switched off they give way to those.
        ShimTarget::Virtual(package) if package == RUST_SHIM_PACKAGE => {
            return run_next_on_path(shim, args);
        }
        ShimTarget::Virtual(package) => {
            pnpm_diagnostics::eprintln!(
                r#"ERR_PNPM_SHIM_NO_TARGET  Nothing provides {} in this project. Add {package} to it, or pin it with "packageManager" in package.json."#,
                shim.name,
            );
            return 1;
        }
    };
    match search_script_runtime::<CmdShimHost>(target) {
        // `.cmd` and `.bat` targets go to `Command::new` directly (see
        // `exec_program_with_path`) rather than through an explicit `cmd`.
        Ok(Some(ScriptRuntime {
            env,
            prog: Some(prog),
            args: shebang_args,
        })) if prog != "cmd" => {
            let mut argv = split_shebang_args(&shebang_args);
            argv.push(target.into());
            argv.extend_from_slice(args);
            let program = interpreter_path(shim.bin_dir, &prog);
            exec_program_with_env(&program, &[], &shebang_variables(&env), &argv)
        }
        Ok(_) => exec_program(target, args),
        Err(error) => {
            pnpm_diagnostics::eprintln!("pnpm: failed to read {}: {error}", target.display());
            126
        }
    }
}

/// What a Rust tool sets for the programs it runs, each naming the toolchain
/// that tool belongs to. A target that runs with rustup leaves the choice of
/// toolchain to rustup.
const TOOLCHAIN_ENV: [&str; 4] = ["RUSTUP_TOOLCHAIN", "CARGO", "RUSTC", "RUSTDOC"];

/// Run `target` with the proxies of the rustup installed in `rustup` first
/// on `PATH`, and with that rustup's home.
fn exec_with_rustup(rustup: &Path, target: &Path, args: &[OsString]) -> i32 {
    let bin_dirs = [pnpm_rust_toolchain::rustup_bin_dir(rustup)];
    let mut command = match program_command(target, args, &bin_dirs) {
        Ok(command) => command,
        Err(code) => return code,
    };
    command.env("RUSTUP_HOME", pnpm_rust_toolchain::rustup_home(rustup));
    for name in TOOLCHAIN_ENV {
        command.env_remove(name);
    }
    exec_command(target, command)
}

/// Where the shebang's interpreter comes from: the bin dir's own entry
/// when there is one, else the bare name for a `PATH` lookup. An absolute
/// interpreter path joins to itself.
fn interpreter_path(bin_dir: &Path, prog: &str) -> PathBuf {
    let sibling = bin_dir.join(prog);
    if sibling.is_file() {
        return sibling;
    }
    if cfg!(windows) {
        let sibling = bin_dir.join(format!("{prog}.exe"));
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from(prog)
}

fn shebang_variables(assignments: &[EnvAssignment]) -> Vec<(&str, OsString)> {
    let mut variables: Vec<(&str, OsString)> = Vec::new();
    for assignment in assignments {
        let name = assignment.name.as_str();
        let mut value = OsString::new();
        if assignment.extends_callers_value()
            && let Some(current) = variables
                .iter()
                .rfind(|(earlier, _)| *earlier == name)
                .map(|(_, value)| value.clone())
                .or_else(|| std::env::var_os(name))
            && !current.is_empty()
        {
            value.push(current);
            value.push(" ");
        }
        value.push(&assignment.value);
        variables.push((name, value));
    }
    variables
}

/// The interpreter arguments a shebang carries, split the way the shell
/// running a cmd-shim would split them. A line the shell could not parse
/// (an unbalanced quote) falls back to whitespace splitting.
fn split_shebang_args(shebang_args: &str) -> Vec<OsString> {
    let words = shell_words::split(shebang_args)
        .unwrap_or_else(|_| {
            shebang_args
                .split_whitespace()
                .map(str::to_string)
                .collect()
        });
    words
        .into_iter()
        .map(OsString::from)
        .collect()
}

/// Run `program` with `bin_dirs` prepended to `PATH`. A JavaScript
/// package manager needs the Node.js it was provisioned with to be
/// reachable, and its own directory has to come first so a nested
/// invocation finds the same version.
pub(super) fn exec_program_with_bin_dirs(
    program: &Path,
    bin_dirs: &[PathBuf],
    args: &[OsString],
) -> i32 {
    exec_program_with_env::<&OsStr>(program, bin_dirs, &[], args)
}

/// [`exec_program_with_bin_dirs`], with `env` set for the program too.
pub(super) fn exec_program_with_env<Value: AsRef<OsStr>>(
    program: &Path,
    bin_dirs: &[PathBuf],
    env: &[(&str, Value)],
    args: &[OsString],
) -> i32 {
    match program_command(program, args, bin_dirs) {
        Ok(mut command) => {
            command.envs(
                env.iter()
                    .map(|(name, value)| (name, value)),
            );
            exec_command(program, command)
        }
        Err(code) => code,
    }
}

/// Run `program` with `args`, replacing this process where the platform
/// allows. Exit codes follow the shell convention: 127 when the program
/// does not exist, 126 when it cannot be executed.
pub(super) fn exec_program(program: &Path, args: &[OsString]) -> i32 {
    exec_program_with_bin_dirs(program, &[], args)
}

/// Run `program` in this process's place and end the way it ended. See
/// [`hand_over`] for how.
pub(super) fn run_in_place(
    program: &Path,
    bin_dirs: &[PathBuf],
    args: &[OsString],
    held: Vec<PrivateInstall>,
) -> i32 {
    match program_command(program, args, bin_dirs) {
        Ok(command) => report_failed_start(program, &hand_over(command, held)),
        Err(code) => code,
    }
}

/// [`run_in_place`] for a pnpm, through [`hand_over_to_pnpm`].
pub(super) fn run_pnpm_in_place(program: &Path, args: &[OsString]) -> i32 {
    match program_command(program, args, &[]) {
        Ok(command) => report_failed_start(program, &hand_over_to_pnpm(command, Vec::new())),
        Err(code) => code,
    }
}

/// Report that `program` could not start, and return the exit code for it.
fn report_failed_start(program: &Path, error: &std::io::Error) -> i32 {
    pnpm_diagnostics::eprintln!("pnpm: failed to run {}: {error}", program.display());
    if error.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 }
}

/// [`hand_over`] for a program that is another pnpm. A native one handles
/// the console's interrupts itself, so on Windows this process leaves them
/// to it (see `pnpm_executor::leave_interrupts_to_children`). A `.cmd` one
/// keeps the relay, which ends a cmd.exe stuck on its batch prompt.
pub(crate) fn hand_over_to_pnpm(command: Command, held: Vec<PrivateInstall>) -> std::io::Error {
    #[cfg(windows)]
    let command = leave_interrupts_to_a_native_program(command);
    hand_over(command, held)
}

#[cfg(windows)]
fn leave_interrupts_to_a_native_program(command: Command) -> Command {
    if Path::new(command.get_program())
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    {
        pnpm_executor::leave_interrupts_to_children();
    }
    command
}

/// Run `command` in this process's place and end the way it ended. Returns
/// only the error that kept it from starting.
///
/// On Unix, with nothing in `held`, `command` replaces this process.
/// Otherwise it runs in a child under the interrupt relay, which this
/// process waits for. The in-use markers of the private installs in `held`
/// stay locked until the child exits: an `exec` would drop them with the
/// process image and let a concurrent `pnpm store prune` remove the
/// running copy.
fn hand_over(mut command: Command, held: Vec<PrivateInstall>) -> std::io::Error {
    #[cfg(unix)]
    if held.is_empty() {
        return command.exec();
    }
    // A shim hands over before the CLI arms the cleanup that ties what pnpm
    // starts to its lifetime.
    pnpm_executor::arm_process_tree_cleanup();
    match pnpm_executor::spawn_child(&mut command, None).and_then(|mut child| child.wait()) {
        Ok(status) => {
            drop(held);
            pnpm_executor::exit_like(pnpm_executor::ScriptExit::Process(status))
        }
        Err(error) => error,
    }
}

/// The command running `program` with `args`, with `bin_dirs` prepended
/// to its `PATH`. The `PATH` travels on the command rather than through
/// this process's own environment: an `exec` hands the child the
/// command's environment just the same, and nothing here has to reason
/// about which threads are running. `Err` carries the exit code for a
/// `PATH` that cannot be built.
fn program_command(
    program: &Path,
    args: &[OsString],
    bin_dirs: &[PathBuf],
) -> Result<Command, i32> {
    let mut command = Command::new(program);
    command.args(args);
    unmark_preparation(&mut command);
    if bin_dirs.is_empty() {
        return Ok(command);
    }
    match crate::path_env::prepend_dirs_to_path(bin_dirs) {
        Ok(path) => {
            crate::path_env::set_command_path(&mut command, path.as_os_str());
            Ok(command)
        }
        Err(error) => {
            // Rendered as a report so the failure carries the same
            // `ERR_PNPM_BAD_PATH_DIR` code the commands report it under.
            pnpm_diagnostics::eprintln!("pnpm: {:?}", miette::Report::new(error));
            Err(1)
        }
    }
}

#[cfg(unix)]
fn exec_command(program: &Path, mut command: Command) -> i32 {
    let error = command.exec();
    pnpm_diagnostics::eprintln!("pnpm: failed to exec {}: {error}", program.display());
    if error.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 }
}

#[cfg(windows)]
fn exec_command(program: &Path, mut command: Command) -> i32 {
    // `.cmd`/`.bat` targets go to `Command::new` directly: the standard
    // library spawns them through `cmd.exe` itself with the
    // CVE-2024-24576 argument escaping, and rejects arguments it cannot
    // pass safely, a hand-rolled `cmd /c` would reintroduce that bug.
    match command.status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            pnpm_diagnostics::eprintln!("pnpm: failed to run {}: {error}", program.display());
            if error.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 }
        }
    }
}

#[cfg(target_family = "wasm")]
fn exec_command(program: &Path, mut command: Command) -> i32 {
    match pnpm_executor::spawn_child(&mut command, None).and_then(|mut child| child.wait()) {
        Ok(status) => pnpm_executor::exit_like(pnpm_executor::ScriptExit::Process(status)),
        Err(error) => {
            pnpm_diagnostics::eprintln!("pnpm: failed to run {}: {error}", program.display());
            if error.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 }
        }
    }
}

#[cfg(test)]
mod tests;
