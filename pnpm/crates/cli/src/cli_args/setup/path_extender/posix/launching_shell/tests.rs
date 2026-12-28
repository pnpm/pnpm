#![allow(
    clippy::disallowed_methods,
    reason = "test setup starts processes the executor does not run"
)]
//! Real processes stand in for the shells: bash under the name `fish` is fish
//! as far as the process table tells.

use super::{
    super::{
        super::{
            AddDirToEnvPathOpts,
            AddingPosition,
        },
        add_dir_to_posix_env_path,
    },
    is_fish_or_launched_from_it,
};
use command_extra::CommandExtra;
use std::{
    env,
    fs,
    io::{
        BufRead,
        BufReader,
    },
    os::unix::fs::symlink,
    path::{
        Path,
        PathBuf,
    },
    process::{
        Command,
        Stdio,
    },
};

/// Prints its own pid, then waits for the test to close its stdin.
const REPORT_PID: &str = "echo $$; read -r _; :";

fn fake_fish(dir: &Path) -> PathBuf {
    let fish = dir.join("fish");
    symlink("/bin/bash", &fish).expect("link bash as fish");
    fish
}

/// Runs `program -c <script> <arg>`, where a process in `script` runs
/// [`REPORT_PID`], and checks the process tree from that process up.
fn detects_fish_from(program: &Path, script: &str) -> bool {
    let mut child = Command::new(program)
        .with_args(["-c", script, "shell", REPORT_PID])
        .with_stdin(Stdio::piped())
        .with_stdout(Stdio::piped())
        .spawn()
        .expect("spawn the shell");
    let mut pid = String::new();
    BufReader::new(child.stdout.take().expect("piped stdout"))
        .read_line(&mut pid)
        .expect("read the reported pid");
    let detected = is_fish_or_launched_from_it(
        pid.trim()
            .parse()
            .expect("parse the pid"),
    );
    drop(child.stdin.take());
    child.wait().expect("wait for the shell");
    detected
}

#[test]
fn fish_is_detected() {
    let dir = tempfile::tempdir().expect("create temp dir");
    assert!(detects_fish_from(&fake_fish(dir.path()), REPORT_PID));
}

#[test]
fn fish_is_detected_behind_sh() {
    let dir = tempfile::tempdir().expect("create temp dir");
    assert!(detects_fish_from(&fake_fish(dir.path()), r#"/bin/sh -c "$1"; :"#));
}

#[test]
fn another_shell_started_from_fish_is_not_fish() {
    let dir = tempfile::tempdir().expect("create temp dir");
    assert!(!detects_fish_from(&fake_fish(dir.path()), r#"/bin/bash -c "$1"; :"#));
}

#[test]
fn an_exited_process_is_not_fish() {
    let mut child = Command::new("/bin/sh")
        .with_args(["-c", ":"])
        .spawn()
        .expect("spawn sh");
    child.wait().expect("wait for sh");
    assert!(!is_fish_or_launched_from_it(child.id()));
}

const RUN_SETUP: &str = "PNPM_TEST_RUN_SETUP_UNDER_FISH";

const THIS_TEST: &str = "cli_args::setup::path_extender::posix::launching_shell::tests::setup_run_from_fish_changes_only_the_config_file_fish_loads";

/// Runs itself again under fish, because the parent process and the environment
/// belong to the whole process.
#[test]
fn setup_run_from_fish_changes_only_the_config_file_fish_loads() {
    if env::var_os(RUN_SETUP).is_some() {
        let opts = AddDirToEnvPathOpts {
            config_section_name: "pnpm",
            proxy_var_name: Some("PNPM_HOME"),
            proxy_var_sub_dir: Some("bin"),
            overwrite: false,
            position: AddingPosition::Start,
        };
        add_dir_to_posix_env_path(Path::new("/pnpm-home"), &opts).expect("update the config file");
        return;
    }
    let dir = tempfile::tempdir().expect("create temp dir");
    let home = dir.path().join("home");
    let xdg_config_home = dir.path().join("xdg");
    fs::create_dir(&home).expect("create the home dir");

    let output = Command::new(fake_fish(dir.path()))
        .with_args(["-c", r#""$1" --exact "$2"; exit $?"#, "shell"])
        .with_arg(env::current_exe().expect("path of the test binary"))
        .with_arg(THIS_TEST)
        .with_env(RUN_SETUP, "1")
        .with_env("HOME", &home)
        .with_env("XDG_CONFIG_HOME", &xdg_config_home)
        .with_env("SHELL", "/bin/zsh")
        .with_env("NU_VERSION", "0.118.0")
        .without_env("ZDOTDIR")
        .without_env("ZSH_VERSION")
        .without_env("BASH_VERSION")
        .without_env("FISH_VERSION")
        .output()
        .expect("run setup under fish");
    assert!(output.status.success(), "{output:?}");

    let config =
        fs::read_to_string(xdg_config_home.join("fish/config.fish")).expect("read config.fish");
    assert!(config.contains("set -gx PNPM_HOME '/pnpm-home'"), "{config}");
    assert_eq!(fs::read_dir(&home).expect("list the home dir").count(), 0);
}
