use super::ScriptExit;

#[test]
fn emulated_zero_is_success() {
    assert!(ScriptExit::Emulated(0).success());
    assert_eq!(ScriptExit::Emulated(0).code(), Some(0));
}

#[test]
fn emulated_non_zero_reports_its_code() {
    assert!(!ScriptExit::Emulated(3).success());
    assert_eq!(ScriptExit::Emulated(3).code(), Some(3));
}

/// The `ScriptFailed` lifecycle error interpolates the exit, so an
/// emulated run has to read like the `ExitStatus` a spawned shell gives.
#[test]
fn emulated_renders_like_an_exit_status() {
    assert_eq!(ScriptExit::Emulated(1).to_string(), "exit status: 1");
}

#[cfg(unix)]
#[test]
fn a_signalled_child_reports_the_signal_name() {
    use std::{
        os::unix::process::ExitStatusExt,
        process::ExitStatus,
    };

    let killed = ScriptExit::Process(ExitStatus::from_raw(libc::SIGKILL));
    assert_eq!(killed.code(), None);
    assert_eq!(killed.signal_name(), Some("SIGKILL"));
    assert_eq!(ScriptExit::Process(ExitStatus::from_raw(1 << 8)).signal_name(), None);
    assert_eq!(ScriptExit::Emulated(1).signal_name(), None);
}

#[cfg(unix)]
#[test]
fn reported_code_is_what_a_unix_shell_sees() {
    use std::{
        os::unix::process::ExitStatusExt,
        process::ExitStatus,
    };

    assert_eq!(ScriptExit::Emulated(0).reported_code(), 0);
    assert_eq!(ScriptExit::Emulated(3).reported_code(), 3);
    assert_eq!(ScriptExit::Emulated(256).reported_code(), 1);
    assert_eq!(ScriptExit::Emulated(-1).reported_code(), 255);
    let killed = ScriptExit::Process(ExitStatus::from_raw(libc::SIGKILL));
    assert_eq!(killed.reported_code(), 137);
}

#[cfg(unix)]
#[test]
fn a_signal_ranks_above_an_exit_with_the_same_reported_code() {
    use std::{
        os::unix::process::ExitStatusExt,
        process::ExitStatus,
    };

    let killed = ScriptExit::Process(ExitStatus::from_raw(libc::SIGKILL));
    let exited = ScriptExit::Process(ExitStatus::from_raw(137 << 8));
    assert!(killed.rank() > exited.rank());
    assert!(killed.rank() < ScriptExit::Emulated(200).rank());
}
