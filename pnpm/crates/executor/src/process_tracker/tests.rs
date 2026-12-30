use super::{
    ProcessTracker,
    RunningExecution,
    group_is_running,
    group_watchdog::GroupWatch,
    process_table::{
        is_running_in_group,
        is_unsettled,
    },
    spawn_child,
};
use crate::process::Command;
use std::{
    fs,
    io::{
        BufRead,
        BufReader,
        Read,
    },
    os::unix::fs::symlink,
    path::Path,
    process::{
        self,
        Child,
        Stdio,
    },
    sync::mpsc,
    thread::{
        self,
        sleep,
    },
    time::{
        Duration,
        Instant,
    },
};
use tempfile::TempDir;

/// A foreground tracker keeps a child in the test's own process group
/// while the test holds a terminal, so the terminal's signals reach it.
/// Without a terminal, as on CI, the child gets a group of its own for
/// relayed signals to address. Either way cancellation still ends it.
#[test]
fn foreground_children_share_the_terminal_process_group_only_at_a_terminal() {
    let tracker = ProcessTracker::foreground();
    let mut command = Command::new("sleep");
    command.arg("30");
    let mut child = spawn_child(&mut command, Some(&tracker)).expect("spawn child");
    let child_pid = i32::try_from(child.child_mut().id()).expect("child PID fits i32");

    let group_of = |pid: u32| pnpm_ffi_signal::process_group_of(pid).expect("the process is live");
    let (parent_group, child_group) =
        (group_of(std::process::id()), group_of(child.child_mut().id()));
    if crate::interrupt::has_controlling_terminal() {
        assert_eq!(child_group, parent_group, "at a terminal the child shares the group");
    } else {
        assert_eq!(child_group, child_pid, "without a terminal the child leads its own group");
    }

    tracker.cancel();
    assert!(
        !child
            .wait()
            .expect("wait for cancelled child")
            .success(),
    );
}

/// Every child in a group of its own is watched by the same watchdog.
#[test]
fn one_watchdog_watches_every_process_group() {
    let tracker = ProcessTracker::default();
    let mut children: Vec<_> = (0..3)
        .map(|_| {
            let mut command = Command::new("sleep");
            command.arg("30");
            spawn_child(&mut command, Some(&tracker)).expect("spawn child")
        })
        .collect();

    let watchdogs = watchdogs();

    tracker.cancel();
    for child in &mut children {
        let _ = child.wait();
    }
    assert_eq!(watchdogs.len(), 1, "one watchdog should watch all three groups");
}

#[test]
fn a_watchdog_started_ahead_of_its_groups_watches_them() {
    let mut watch = GroupWatch::new();
    assert!(watch.start().expect("start the watchdog"), "`sh` is available");
    assert!(watch.start().expect("start the watchdog again"), "`sh` is available");
    let mut leader = spawn_group_leader();
    assert!(watch.watch(leader.id()).expect("watch the group"), "`sh` is available");
    assert_eq!(watchdogs().len(), 1, "a running watchdog should not be started again");

    drop(watch);

    assert!(
        exits_within(&mut leader, Duration::from_secs(10)),
        "the group should have been killed once its watchdog lost pnpm",
    );
}

#[test]
fn starting_replaces_a_watchdog_that_died() {
    let mut watch = GroupWatch::new();
    assert!(watch.start().expect("start the watchdog"), "`sh` is available");
    let [dead] = watchdogs()[..] else { panic!("expected one watchdog") };
    let target = u32::try_from(dead).expect("a process id is not negative");
    pnpm_ffi_signal::signal_target(pnpm_ffi_signal::Target::Process(target), libc::SIGKILL);
    // Waited for without being reaped, so `start` still owns the status.
    pnpm_testing_utils::process_liveness::wait_for_exit_without_reaping(dead);

    assert!(watch.start().expect("restart the watchdog"), "`sh` is available");
    let replacements = watchdogs();
    assert_eq!(replacements.len(), 1, "a replacement should be running: {replacements:?}");
    assert_ne!(replacements[0], dead);
}

/// Under an ignored `SIGCHLD` the kernel reaps a child itself, and its pid
/// is free for another process. Waiting through a pidfd reports such a
/// child as exited, and never waits on whatever got its pid.
#[cfg(target_os = "linux")]
#[test]
fn a_pidfd_reports_a_child_exited_once_reaped_anywhere() {
    use pnpm_ffi_signal::{
        Pin,
        PinnedTarget,
        Reaping,
        Waiting,
    };

    let mut running = spawn_group_leader();
    let Pin::Target(pinned) = PinnedTarget::pin(running.id()) else { panic!("pin the child") };
    assert_eq!(pinned.exited(Waiting::Poll, Reaping::Leave), Some(false));
    assert_eq!(pinned.exited(Waiting::Poll, Reaping::Take), Some(false));

    assert!(pinned.signal(libc::SIGKILL).is_ok(), "a running child takes a signal");
    assert_eq!(pinned.exited(Waiting::UntilExit, Reaping::Leave), Some(true));
    let _ = running.wait();
    assert_eq!(pinned.exited(Waiting::Poll, Reaping::Take), Some(true), "reaped elsewhere");
    assert!(pinned.signal(libc::SIGKILL).is_err(), "a reaped child takes no signal");
}

/// Dropping the watch closes the watchdog's pipe the way pnpm's death does.
/// Every group still watched is killed, past one that has exited already,
/// and a released group is left alone.
#[test]
fn a_watch_dropped_kills_every_group_still_watched() {
    let mut watch = GroupWatch::new();
    let mut exited = spawn_group_leader();
    let mut released = spawn_group_leader();
    let mut leaders = [spawn_group_leader(), spawn_group_leader()];
    for leader in [&exited, &released, &leaders[0], &leaders[1]] {
        assert!(watch.watch(leader.id()).expect("watch the group"), "`sh` is available");
    }
    let _ = exited.kill();
    let _ = exited.wait();
    watch.release(released.id());

    drop(watch);

    for leader in &mut leaders {
        assert!(
            exits_within(leader, Duration::from_secs(10)),
            "the group should have been killed once its watchdog lost pnpm",
        );
    }
    assert!(
        !exits_within(&mut released, Duration::from_millis(500)),
        "the released group should still be running",
    );
    let _ = released.kill();
    let _ = released.wait();
}

/// A watchdog that died is replaced on the next watch, and its
/// replacement takes over the groups it was watching.
#[test]
fn a_replaced_watchdog_takes_over_the_groups_of_the_one_that_died() {
    let mut watch = GroupWatch::new();
    let mut leaders = [spawn_group_leader(), spawn_group_leader()];
    assert!(
        watch
            .watch(leaders[0].id())
            .expect("watch the group"),
        "`sh` is available",
    );
    let [dead] = watchdogs()[..] else { panic!("expected one watchdog") };
    // The watchdog started above is this process's own child, so it can be
    // killed and reaped here before its pipe is written again.
    let dead = u32::try_from(dead).expect("the watchdog's pid fits u32");
    pnpm_ffi_signal::signal_target(pnpm_ffi_signal::Target::Process(dead), libc::SIGKILL);
    assert!(pnpm_ffi_signal::reap(dead), "reap the watchdog");

    assert!(
        watch
            .watch(leaders[1].id())
            .expect("watch the group"),
        "`sh` is available",
    );
    drop(watch);

    for leader in &mut leaders {
        assert!(
            exits_within(leader, Duration::from_secs(10)),
            "the replacement watchdog should have killed the group",
        );
    }
}

#[test]
fn cancellation_leaves_untracked_children_alone() {
    let tracker = ProcessTracker::foreground();
    let mut command = Command::new("sleep");
    command.arg("30");
    let mut tracked = spawn_child(&mut command, Some(&tracker)).expect("spawn tracked child");

    let mut untracked = Command::new("sleep")
        .arg("30")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn untracked child");

    tracker.cancel();

    assert!(
        !tracked
            .wait()
            .expect("wait for cancelled child")
            .success(),
        "tracked child should be terminated by cancellation",
    );
    assert!(
        !exits_within(&mut untracked, Duration::from_millis(500)),
        "untracked child should remain running after tracker cancellation",
    );

    let _ = untracked.kill();
    let _ = untracked.wait();
}

/// A child registers only once its spawn returns, but it runs from the
/// moment it is spawned. A cancellation in between finds a script that is
/// already running, so it gets `SIGTERM` like the rest, not a `SIGKILL`.
#[test]
fn a_child_registered_after_the_cancellation_is_asked_to_stop() {
    let dir = TempDir::new().expect("create a temporary directory");
    let ready = dir.path().join("ready");
    let terminated = dir.path().join("terminated");
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(r#"trap ': > "$TERMINATED"; exit 0' TERM; : > "$READY"; while :; do sleep 0.05; done"#)
        .env("TERMINATED", &terminated)
        .env("READY", &ready)
        .stdin(Stdio::null())
        .process_group(0);
    let mut child = command.spawn().expect("spawn the child");
    wait_for_marker(&mut child, &ready);
    let mut child = KillGroupOnDrop(child);
    let tracker = ProcessTracker::default();

    tracker.cancel();
    let registration = tracker.register(RunningExecution::Process {
        pid: child.0.id(),
        separate_process_group: true,
    });

    assert!(
        exits_within(&mut child.0, Duration::from_secs(10)),
        "the late registration should have stopped the child",
    );
    assert!(terminated.exists(), "the child should have been asked to stop with SIGTERM");
    drop(registration);
}

/// The root shares the test's process group, so only the descendant scan
/// can reach the `sleep` it started. The `sleep` holds the root's stdout,
/// so the pipe reaches EOF only once both are gone.
#[test]
fn cancellation_terminates_descendants_of_tracked_children() {
    let tracker = ProcessTracker::foreground();
    let mut root = Command::new("sh")
        .args(["-c", "sleep 30 & echo ready; wait"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn tracked root");
    let registration = tracker.register(RunningExecution::Process {
        pid: root.id(),
        separate_process_group: false,
    });
    let mut stdout = BufReader::new(root.stdout.take().expect("root stdout is piped"));
    let mut ready = String::new();
    stdout.read_line(&mut ready).expect("read the ready line");
    assert_eq!(ready.trim(), "ready");

    tracker.cancel();
    drop(registration);

    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = stdout.read_to_end(&mut Vec::new());
        let _ = sender.send(());
    });
    assert!(
        receiver
            .recv_timeout(Duration::from_secs(10))
            .is_ok(),
        "the tracked root's descendant should have been terminated",
    );
    let _ = root.wait();
}

/// The kernel counts a zombie among its group's members until the zombie is
/// reaped, so the group stays real for the probe. Only the process table
/// shows that nothing in it is still running, also for a command the kernel
/// cut short in the middle of a character.
#[test]
fn a_group_holding_only_zombies_is_not_running() {
    let mut leader = spawn_group_leader();
    let group = group_of(&leader);
    let table = process_table(&[
        (group, b"sleep \xE3\x81", b'Z', group),
        (group + 1, b"node (dev) x", b'Z', group),
        (group + 2, b"sh", b'S', group + 2),
    ]);
    let unreadable = (group + 3).to_string();
    fs::create_dir(table.path().join(unreadable))
        .expect("list a process whose stat cannot be read");
    let only_thread = table
        .path()
        .join(group.to_string())
        .join("task")
        .join(group.to_string());
    fs::create_dir_all(only_thread).expect("list the zombie's own thread");

    let running = group_is_running(group, Some(table.path()));

    let _ = leader.kill();
    let _ = leader.wait();
    assert!(!running, "only zombies are left in the group");
}

/// A command may hold `)` followed by what reads as the fields of a zombie
/// of the group, and, cut short in the middle of a character, bytes that
/// are not UTF-8. Neither hides a live member.
#[test]
fn a_live_member_keeps_the_group_running() {
    let mut leader = spawn_group_leader();
    let group = group_of(&leader);
    let mut command = format!("node) Z 1 {group} {group} (").into_bytes();
    command.extend_from_slice(b"\xE3\x81");
    let table = process_table(&[(group, &command, b'S', group)]);

    let running = group_is_running(group, Some(table.path()));

    let _ = leader.kill();
    let _ = leader.wait();
    assert!(running, "the group holds a live member");
}

/// A process whose main thread exited reads as a zombie while its other
/// threads keep it running, and only its `task` directory lists them.
#[test]
fn a_member_whose_other_threads_run_keeps_the_group_running() {
    let mut leader = spawn_group_leader();
    let group = group_of(&leader);
    let table = process_table(&[(group, b"node", b'Z', group)]);
    let threads = table
        .path()
        .join(group.to_string())
        .join("task");
    for thread in [group, group + 1] {
        fs::create_dir_all(threads.join(thread.to_string())).expect("list a thread");
    }

    let running = group_is_running(group, Some(table.path()));

    let _ = leader.kill();
    let _ = leader.wait();
    assert!(running, "a thread of the member is still running");
}

/// A process whose `stat` cannot be read, as another user's under
/// `hidepid=1`, may still be running, so it counts while the kernel has it
/// in the group, even next to a zombie of the group.
#[test]
fn a_member_whose_stat_cannot_be_read_keeps_the_group_running() {
    let mut leader = spawn_group_leader();
    let group = group_of(&leader);
    let table = process_table(&[(group + 1, b"sh", b'Z', group)]);
    let unreadable = group.to_string();
    fs::create_dir(table.path().join(unreadable)).expect("list the leader without its stat");

    let running = group_is_running(group, Some(table.path()));

    let _ = leader.kill();
    let _ = leader.wait();
    assert!(running, "nothing shows that the leader has exited");
}

/// A table that cannot be listed cannot tell a zombie from a live member,
/// so it leaves the answer to the kernel's count.
#[test]
fn a_process_table_that_cannot_be_listed_leaves_the_group_running() {
    let mut leader = spawn_group_leader();
    let root = tempfile::tempdir().expect("create a directory");

    let running = group_is_running(group_of(&leader), Some(&root.path().join("proc")));

    let _ = leader.kill();
    let _ = leader.wait();
    assert!(running, "the kernel still counts the group's leader");
}

/// A process that `hidepid=invisible` hides, as another user's, is not
/// listed at all, so a table that shows no member of the group cannot tell
/// such a process from none.
#[test]
fn a_process_table_that_shows_no_member_leaves_the_group_running() {
    let mut leader = spawn_group_leader();
    let group = group_of(&leader);
    let table = process_table(&[(group + 1, b"sh", b'S', group + 1)]);

    let running = group_is_running(group, Some(table.path()));

    let _ = leader.kill();
    let _ = leader.wait();
    assert!(running, "the kernel still counts the group's leader");
}

/// A member may start another process and exit between the listing and the
/// read of its own entry, and that reading misses the new process, so a
/// second reading that shows other zombies keeps the wait going.
#[test]
fn readings_that_differ_leave_the_group_running() {
    let mut readings = [Some(vec![7]), Some(vec![8, 7])].into_iter();

    let running = is_unsettled(|| readings.next().flatten());

    assert!(running, "the second reading shows a zombie the first one missed");
}

/// Only the table of pnpm's own pid namespace has pnpm as its `self`. An
/// empty directory in place of `/proc` has no `self`, and another
/// namespace's table numbers the processes and their groups differently,
/// so neither can rule a member out.
#[test]
fn a_process_table_of_another_namespace_leaves_the_group_running() {
    let mut leader = spawn_group_leader();
    let group = group_of(&leader);
    let empty = tempfile::tempdir().expect("create a directory");
    let foreign = process_table(&[(group, b"sleep", b'Z', group)]);
    let own = foreign.path().join("self");
    fs::remove_file(&own).expect("unlink the table's `self`");
    symlink((process::id() + 1).to_string(), own).expect("make another process the `self`");

    let running = [empty.path(), foreign.path()].map(|table| group_is_running(group, Some(table)));

    let _ = leader.kill();
    let _ = leader.wait();
    assert_eq!(running, [true, true], "the kernel still counts the group's leader");
}

/// A process that exited under a parent that never reaps it stays in its
/// group as a zombie, and one that left the group is no longer the group's
/// to wait for. Neither holds up the wait for a relayed signal.
#[test]
fn only_a_live_member_of_the_group_is_running_in_it() {
    const GROUP: i32 = 4000;
    let table = process_table(&[
        (4001, b"node", b'S', GROUP),
        (4002, b"node", b'Z', GROUP),
        (4003, b"node", b'S', 4003),
    ]);

    let running = [4001, 4002, 4003].map(|pid| is_running_in_group(table.path(), pid, GROUP));

    assert_eq!(running, [true, false, false]);
}

fn group_of(leader: &Child) -> i32 {
    i32::try_from(leader.id()).expect("the pid fits in a pid_t")
}

/// A process table laid out as Linux lays out `/proc` for this process,
/// its `self`, listing each `(pid, command, state, group)`. A `stat` line
/// is the kernel's: the pid, the command in parentheses, the state, the
/// parent, and the process group.
fn process_table(processes: &[(i32, &[u8], u8, i32)]) -> TempDir {
    let table = tempfile::tempdir().expect("create the process table");
    symlink(process::id().to_string(), table.path().join("self"))
        .expect("make this process the `self`");
    for &(pid, command, state, group) in processes {
        let entry = table.path().join(pid.to_string());
        fs::create_dir(&entry).expect("create a process entry");
        let mut stat = format!("{pid} (").into_bytes();
        stat.extend_from_slice(command);
        stat.extend_from_slice(format!(") {} 1 {group} {group}\n", char::from(state)).as_bytes());
        fs::write(entry.join("stat"), stat).expect("write the process's stat");
    }
    table
}

/// A `sleep` leading a process group of its own, as a child of
/// [`spawn_child`] does.
fn spawn_group_leader() -> Child {
    let mut command = Command::new("sleep");
    command
        .arg("30")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    command.spawn().expect("spawn the group leader")
}

/// The pids of the watchdogs this process started and has not reaped.
fn watchdogs() -> Vec<i32> {
    let output = Command::new("/bin/ps")
        .args(["-A", "-o", "pid=", "-o", "ppid=", "-o", "args="])
        .output()
        .expect("run ps");
    let own = process::id().to_string();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let (pid, parent) = (fields.next()?, fields.next()?);
            let is_watchdog = parent == own && line.contains("trap '' INT TERM HUP");
            is_watchdog.then(|| pid.parse().expect("ps lists numeric pids"))
        })
        .collect()
}

/// A signal pnpm takes while a child is being spawned reaches no child:
/// the handler passes it on to the children that have joined the relay,
/// and this one has not. Nothing else would end that child, so pnpm would
/// wait for it for as long as it ran. pnpm outliving the signal is the
/// other half of the same contract: a handler that finds nothing to wait
/// for ends pnpm, which here would end the test.
#[test]
fn a_signal_taken_while_a_child_is_spawned_reaches_it_once_it_joins() {
    let directory = TempDir::new().expect("create a temporary directory");
    let trapped = directory.path().join("trapped");
    // Claimed before the spawn, as `spawn_child` claims it, which is also
    // what arms the handler.
    let mut spawning = crate::interrupt::spawning_child();
    let mut child =
        KillGroupOnDrop(trap_interrupt_and_hold(&trapped).spawn().expect("spawn the child"));
    spawning.spawned();
    // The marker says the child traps the signal, so the child is ready
    // for it and only the relay is not.
    wait_for_marker(&mut child.0, &trapped);

    take_interrupt();
    let relay = spawning.relay_to_child(child.0.id(), true);
    spawning.joined(&relay);

    assert!(
        exits_within(&mut child.0, Duration::from_secs(30)),
        "the child must be given the signal once it joins the relay",
    );
    let status = child.0.wait().expect("wait for the child");
    dbg!(status);
    assert_eq!(status.code(), Some(42), "the child must end through the signal it traps");
}

/// A signal can also arrive before the child exists at all, which is most
/// of the gap: the spawn itself, and the watchdog's first `sh` behind it.
/// The claim covers that too, and the child it creates is still given the
/// signal rather than being left running by the spawn that made it.
#[test]
fn a_signal_taken_before_a_child_exists_reaches_it_once_it_joins() {
    let directory = TempDir::new().expect("create a temporary directory");
    let trapped = directory.path().join("trapped");
    let mut spawning = crate::interrupt::spawning_child();
    take_interrupt();
    let mut child =
        KillGroupOnDrop(trap_interrupt_and_hold(&trapped).spawn().expect("spawn the child"));
    spawning.spawned();
    wait_for_marker(&mut child.0, &trapped);

    let relay = spawning.relay_to_child(child.0.id(), true);
    spawning.joined(&relay);

    assert!(
        exits_within(&mut child.0, Duration::from_secs(30)),
        "the child must be given the signal once it joins the relay",
    );
    let status = child.0.wait().expect("wait for the child");
    dbg!(status);
    assert_eq!(status.code(), Some(42), "the child must end through the signal it traps");
}

/// A child that misses two interrupts owes the escalation as well as the
/// interrupt: the handler gives a registered child `SIGTERM` on the
/// second, and a child that joined late must not be gentler for having
/// been spawned while they arrived. The gap spans the spawn and the
/// watchdog behind it, so two presses of `Ctrl+C` fit inside it.
#[test]
fn two_signals_taken_while_a_child_is_spawned_both_reach_it() {
    let directory = TempDir::new().expect("create a temporary directory");
    let (received, ready) = (directory.path().join("received"), directory.path().join("ready"));
    let mut spawning = crate::interrupt::spawning_child();
    let mut child =
        KillGroupOnDrop(record_signals(&received, &ready).spawn().expect("spawn the child"));
    spawning.spawned();
    wait_for_marker(&mut child.0, &ready.with_extension("int"));
    wait_for_marker(&mut child.0, &ready.with_extension("term"));

    take_interrupt();
    take_interrupt();
    let relay = spawning.relay_to_child(child.0.id(), true);
    spawning.joined(&relay);

    let seen = wait_for_signals(&received, ["INT", "TERM"]);
    assert!(seen.contains("INT"), "the child missed INT, having received {seen:?}");
    assert!(seen.contains("TERM"), "the child missed TERM, having received {seen:?}");
}

/// A handler that counted its signal before the child joined, and walks
/// the relay only after the join passed that signal on, finds nothing
/// left to relay. Relaying it again would escalate one interrupt to
/// `SIGTERM`.
#[test]
fn a_signal_the_join_passed_on_is_not_relayed_again_by_its_handler() {
    let directory = TempDir::new().expect("create a temporary directory");
    let (received, ready) = (directory.path().join("received"), directory.path().join("ready"));
    let mut spawning = crate::interrupt::spawning_child();
    let mut child =
        KillGroupOnDrop(record_signals(&received, &ready).spawn().expect("spawn the child"));
    spawning.spawned();
    wait_for_marker(&mut child.0, &ready.with_extension("int"));
    wait_for_marker(&mut child.0, &ready.with_extension("term"));

    let taken = crate::interrupt::count_signal(libc::SIGINT);
    let relay = spawning.relay_to_child(child.0.id(), true);
    spawning.joined(&relay);
    crate::interrupt::relay_counted(taken, libc::SIGINT);

    wait_for_signals(&received, ["INT"]);
    // A `SIGTERM` sent alongside would be recorded within this.
    sleep(Duration::from_millis(500));
    let seen = fs::read_to_string(&received).expect("read the signals the child recorded");
    assert_eq!(seen.trim(), "INT", "one interrupt reaches the child once");
}

/// A signal taken before the child was registered and one taken after it
/// are two interrupts, whichever of the handler and the join relays them.
/// Here the second handler gets there first, and still owes the child the
/// escalation.
#[test]
fn a_handler_that_runs_before_the_join_relays_what_the_child_missed() {
    let directory = TempDir::new().expect("create a temporary directory");
    let (received, ready) = (directory.path().join("received"), directory.path().join("ready"));
    let mut spawning = crate::interrupt::spawning_child();
    let mut child =
        KillGroupOnDrop(record_signals(&received, &ready).spawn().expect("spawn the child"));
    spawning.spawned();
    wait_for_marker(&mut child.0, &ready.with_extension("int"));
    wait_for_marker(&mut child.0, &ready.with_extension("term"));

    take_interrupt();
    let relay = spawning.relay_to_child(child.0.id(), true);
    take_interrupt();
    spawning.joined(&relay);

    let seen = wait_for_signals(&received, ["INT", "TERM"]);
    assert!(seen.contains("INT"), "the child missed INT, having received {seen:?}");
    assert!(seen.contains("TERM"), "the child missed TERM, having received {seen:?}");
}

/// A child in a process group of its own that appends each `INT` and
/// `TERM` it receives to `received`, and creates `ready` with the
/// extensions `int` and `term` once each trap is armed.
///
/// One shell per signal: bash runs only one trap for an `INT` and a `TERM`
/// that land together, and the relay sends them back to back. The `TERM`
/// recorder is started before the leader ignores `TERM`, and a background
/// job ignores `INT`, which it never needs to trap. Recording rather than
/// exiting gives a later signal something to arrive at. The `INT` recorder
/// holds as [`trap_interrupt_and_hold`] does.
fn record_signals(received: &Path, ready: &Path) -> Command {
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(concat!(
            r#"sh -c "trap 'echo TERM >> \"\$RECEIVED\"' TERM; : > \"\$TERM_READY\"; while :; do sleep 0.05; done" & "#,
            r#"trap 'echo INT >> "$RECEIVED"' INT; trap '' TERM; "#,
            r#": > "$INT_READY"; while :; do sleep 0.05 & wait $!; done"#,
        ))
        .env("RECEIVED", received)
        .env("INT_READY", ready.with_extension("int"))
        .env("TERM_READY", ready.with_extension("term"))
        .process_group(0);
    command
}

/// A child that traps `SIGINT` to exit 42, marks `trapped` once the trap
/// is armed, and then holds.
///
/// It leads a process group of its own, which is the child a terminal's
/// signals never reach and the child a parallel run spawns.
///
/// It holds in `wait`, because bash 3.2, the `sh` of macOS, can drop a
/// `SIGINT` that arrives as a foreground command exits.
fn trap_interrupt_and_hold(trapped: &Path) -> Command {
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(format!(
            "trap 'exit 42' INT; : > '{trapped}.tmp'; mv '{trapped}.tmp' '{trapped}'; while :; do sleep 0.05 & wait $!; done",
            trapped = trapped.display(),
        ))
        .process_group(0);
    command
}

/// Take `SIGINT` as the handler the claim armed takes it, without asking
/// the kernel to deliver it to this process.
fn take_interrupt() {
    crate::interrupt::take_signal(libc::SIGINT);
}

/// A child whose process group is killed once the test is done with it,
/// so no path out leaves a fixture looping: not the assertion that fails,
/// and not the unwind past it.
struct KillGroupOnDrop(Child);

impl Drop for KillGroupOnDrop {
    fn drop(&mut self) {
        let exited = self.0
            .try_wait()
            .expect("poll the child")
            .is_some();
        // A pid the kernel has already given back names another process
        // by now, so only a child still running is addressed.
        if exited {
            return;
        }
        pnpm_ffi_signal::signal_target(pnpm_ffi_signal::Target::Group(self.0.id()), libc::SIGKILL);
        let _ = self.0.wait();
    }
}

/// Block until the child creates `marker`, the file a fixture writes once
/// it is ready for a signal.
///
/// A child that exits without writing it fails the test there, rather than
/// leaving the test polling for a marker nothing will write.
fn wait_for_marker(child: &mut Child, marker: &Path) {
    while !marker.exists()
        && child
            .try_wait()
            .expect("poll the child")
            .is_none()
    {
        sleep(Duration::from_millis(5));
    }
    assert!(marker.exists(), "the child exited before it was ready for a signal");
}

/// Read `path` until it names every signal in `wanted`, and return what
/// it held last.
///
/// The child records a signal when it handles one, which it does on its
/// own schedule. The deadline is what turns a signal that never arrives
/// into an assertion naming it.
fn wait_for_signals<const COUNT: usize>(path: &Path, wanted: [&str; COUNT]) -> String {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut seen = String::new();
    while Instant::now() < deadline
        && !wanted
            .iter()
            .all(|signal| seen.contains(signal))
    {
        sleep(Duration::from_millis(20));
        seen = fs::read_to_string(path).unwrap_or_default();
    }
    seen
}

fn exits_within(child: &mut Child, deadline: Duration) -> bool {
    let deadline = Instant::now() + deadline;
    while Instant::now() < deadline {
        if child
            .try_wait()
            .expect("poll the child")
            .is_some()
        {
            return true;
        }
        sleep(Duration::from_millis(20));
    }
    false
}

/// After an interrupt, `SpawnedChild::wait` reaps the child and then waits
/// for the rest of its group. A cancellation in that wait still reaches the
/// group: the registration stays as the group alone, so a process the child
/// left there gets the bail's `SIGTERM` rather than keeping pnpm waiting.
#[test]
fn the_group_of_a_reaped_child_stays_cancellable_while_its_waiter_waits() {
    let tracker = ProcessTracker::default();
    let mut command = Command::new("sh");
    command
        .args(["-c", "sleep 30 </dev/null >/dev/null 2>&1 & echo $!"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = spawn_child(&mut command, Some(&tracker)).expect("spawn the child");
    let mut stdout = BufReader::new(
        child
            .child_mut()
            .stdout
            .take()
            .expect("stdout is piped"),
    );
    let mut line = String::new();
    stdout.read_line(&mut line).expect("read the sleeper's pid");
    let sleeper: i32 = line
        .trim()
        .parse()
        .expect("the shell printed the sleeper's pid");
    // What `SpawnedChild::wait` does before it waits for the group.
    child
        .child_mut()
        .wait()
        .expect("reap the shell");
    child.registration
        .as_ref()
        .expect("the child is registered")
        .keep_group_only();

    tracker.cancel();

    assert!(
        is_gone_within(sleeper, Duration::from_secs(10)),
        "the cancellation should have reached the reaped child's group",
    );
}

/// Whether `pid` exits within `deadline`. Once the process is gone its pid can
/// be reused, so the answer is the probe that saw it gone, not a later one.
fn is_gone_within(pid: i32, deadline: Duration) -> bool {
    let deadline = Instant::now() + deadline;
    loop {
        if is_gone(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sleep(Duration::from_millis(20));
    }
}

/// Whether `pid` has exited, reaped or not.
fn is_gone(pid: i32) -> bool {
    !pnpm_testing_utils::process_liveness::is_running(pid)
}
