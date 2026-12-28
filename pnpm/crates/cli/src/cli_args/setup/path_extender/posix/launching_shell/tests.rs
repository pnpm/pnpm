#![allow(
    clippy::disallowed_methods,
    reason = "test setup starts processes the executor does not run"
)]
//! Real processes stand in for the shells: bash under the name `fish` is fish
//! as far as the process table tells.

use super::is_fish_or_launched_from_it;
use command_extra::CommandExtra;
use std::{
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
