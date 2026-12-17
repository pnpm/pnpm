use super::{
    Record,
    Registration,
    Relayed,
    SharedGroupChild,
    relay_behind,
};
use crate::process::Command;
use std::{
    collections::BTreeMap,
    os::unix::process::ExitStatusExt as _,
    process::{
        self,
        Stdio,
    },
    thread::sleep,
    time::Duration,
};
use tempfile::TempDir;

#[test]
fn a_record_reads_back_as_it_was_written() {
    let record = Record { pid: 4_194_304, signal: libc::SIGHUP };

    assert_eq!(Record::decode(record.encode()), record);
}

/// A `SIGTERM` ends a shell that stays its command's parent at once, and
/// the command never hears of it. Relayed behind the shell, the signal
/// reaches the command, and the wait covers the command's shutdown.
#[test]
fn a_signal_reaches_what_the_child_started_in_the_shared_group() {
    // The command gives up on its own, so a failure cannot leave it looping.
    const COMMAND: &str = r#"trap ': > "$TERMINATED"; exit 0' TERM; : > "$READY"; i=0; while [ "$i" -lt 600 ]; do sleep 0.05; i=$((i + 1)); done"#;
    let dir = TempDir::new().expect("create a temporary directory");
    let ready = dir.path().join("ready");
    let terminated = dir.path().join("terminated");
    let mut command = Command::new("sh");
    command
        .arg("-c")
        // The trailing command keeps the outer shell from replacing itself
        // with the inner one.
        .arg(r#"sh -c "$COMMAND"; :"#)
        .env("COMMAND", COMMAND)
        .env("TERMINATED", &terminated)
        .env("READY", &ready)
        .stdin(Stdio::null());
    let mut child = command.spawn().expect("spawn the child");
    let registration = SharedGroupChild::register(child.id());
    while !ready.exists() {
        assert!(
            child
                .try_wait()
                .expect("poll the child")
                .is_none(),
            "the child exited before it was ready for a signal",
        );
        sleep(Duration::from_millis(5));
    }
    let group = pnpm_ffi_signal::process_group_of(process::id()).expect("the test is running");

    relay_behind(child.id(), libc::SIGTERM, group);
    let status = child.wait().expect("wait for the child");
    registration.reaped();
    registration.wait_for_relayed();

    assert_eq!(status.signal(), Some(libc::SIGTERM), "the shell has no handler for the signal");
    assert!(terminated.exists(), "the command behind the shell should have handled the signal");
}

/// A registration outlives its reaped child while what was signalled behind
/// it shuts down, and the next child may get the freed pid. A signal for
/// that pid is the running child's.
#[test]
fn a_pid_names_the_child_that_still_holds_it() {
    let registered = |reaped| Relayed { pid: 4321, reaped, descendants: Vec::new() };
    let children = BTreeMap::from([(1, registered(true)), (2, registered(false))]);

    assert_eq!(Registration::of(&children, 4321), Some(Registration { id: 2, reaped: false }));
    assert_eq!(Registration::of(&children, 1234), None);
}
