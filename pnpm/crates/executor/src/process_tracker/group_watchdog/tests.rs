use super::{
    WATCHDOG_SCRIPT,
    WatchdogAddress,
};
use crate::process::Command;
use std::{
    io::{
        BufRead,
        BufReader,
        Write as _,
    },
    os::unix::process::ExitStatusExt as _,
    process::Stdio,
    thread::sleep,
    time::Duration,
};

/// A pid that names a process other than pnpm's child, as the watchdog's
/// pid can once the kernel reaped it, is never addressed.
#[test]
fn a_pid_that_is_not_a_child_is_not_addressed() {
    let mut parent = Command::new("sh")
        .args(["-c", "sleep 30 & echo $!; wait"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn the parent of the process to address");
    let mut line = String::new();
    BufReader::new(parent.stdout.take().expect("piped stdout"))
        .read_line(&mut line)
        .expect("read the pid of the process to address");
    let grandchild: u32 = line.trim().parse().expect("a pid");

    let address = WatchdogAddress::of(grandchild);

    let _ = parent.kill();
    let _ = parent.wait();
    pnpm_ffi_signal::signal_target(pnpm_ffi_signal::Target::Process(grandchild), libc::SIGKILL);
    assert!(matches!(address, WatchdogAddress::Gone), "a grandchild should not be addressed");
}

/// A `TMOUT` inherited from the environment does not end the watch of a
/// group that outlives it ([pnpm/pnpm#19149](https://github.com/pnpm/pnpm/issues/19149)).
#[test]
fn an_inherited_tmout_does_not_end_the_watch() {
    let mut leader = Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .expect("spawn the group leader");
    let mut watchdog = Command::new("bash")
        .args(["-c", WATCHDOG_SCRIPT])
        .env("TMOUT", "1")
        .stdin(Stdio::piped())
        .process_group(0)
        .spawn()
        .expect("spawn the watchdog under bash");
    let mut lifeline = watchdog.stdin.take().expect("piped stdin");
    writeln!(lifeline, "+{}", leader.id()).expect("watch the group");

    sleep(Duration::from_millis(2500));
    let leader_running = leader
        .try_wait()
        .expect("poll the group leader")
        .is_none();
    let watchdog_running = watchdog
        .try_wait()
        .expect("poll the watchdog")
        .is_none();

    drop(lifeline);
    let _ = watchdog.wait();
    let killed_by_watchdog = leader
        .wait()
        .expect("wait for the group leader")
        .signal()
        == Some(libc::SIGKILL);
    assert!(leader_running, "the group should outlive `TMOUT`");
    assert!(watchdog_running, "the watchdog should outlive `TMOUT`");
    assert!(killed_by_watchdog, "the watchdog should still kill the group at end of input");
}
