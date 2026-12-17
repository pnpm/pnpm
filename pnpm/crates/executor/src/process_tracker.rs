use std::{
    collections::HashMap,
    io,
    sync::{
        Arc,
        Mutex,
    },
};
#[cfg(unix)]
use std::{
    os::fd::AsFd,
    path::Path,
};

#[cfg(all(feature = "shell-emulator", not(target_family = "wasm")))]
use tokio::sync::watch;

use crate::process::{
    Child,
    ChildStdin,
    Command,
    Stdio,
};
#[cfg(unix)]
pub(crate) use grace::finish_cancellations;
#[cfg(unix)]
pub(crate) use shared_group::relay as relay_behind_shared_group_child;
#[cfg(unix)]
use signal::terminate_process;
#[cfg(windows)]
use windows::terminate_process;

/// Tracks the processes started by one command so a bailing task can stop
/// other work that is still in flight.
///
/// A cancellation stops each task the way the contract in
/// `PROCESS_LIFETIME.md` sets out. On Unix the task's process group, or the
/// task and its descendants, get `SIGTERM`, and whatever is still running
/// after a grace of two seconds gets `SIGKILL`. Windows has no signal that
/// reaches a task without also reaching pnpm's console, so the Job Object
/// holding the task is terminated at once.
pub struct ProcessTracker {
    state: Arc<Mutex<TrackerState>>,
    separate_process_groups: bool,
}

impl Default for ProcessTracker {
    fn default() -> Self {
        Self { state: Arc::default(), separate_process_groups: true }
    }
}

#[derive(Default)]
struct TrackerState {
    cancelled: bool,
    next_id: usize,
    executions: HashMap<usize, RunningExecution>,
}

#[derive(Clone)]
enum RunningExecution {
    Process {
        pid: u32,
        separate_process_group: bool,
        #[cfg(windows)]
        job: Option<crate::job_control::TaskJob>,
    },
    /// The process group of a Unix child pnpm has reaped while it waits for
    /// the rest of the group. The leader's pid is free for reuse, so only the
    /// group is ever signalled, and only while it still has a member, which
    /// keeps its id from being reused.
    #[cfg(unix)]
    Group { leader: u32 },
    #[cfg(all(feature = "shell-emulator", not(target_family = "wasm")))]
    Emulated(watch::Sender<bool>),
}

impl RunningExecution {
    /// Ask the execution to stop: `SIGTERM` for a Unix process. Windows and
    /// WebAssembly have nothing gentler than ending it.
    fn stop(&self) {
        self.end(Stop::Graceful);
    }

    fn end(&self, stop: Stop) {
        match self {
            #[cfg(windows)]
            Self::Process { job: Some(job), .. } => {
                let _ = stop;
                job.terminate();
            }
            Self::Process { pid, separate_process_group, .. } => {
                terminate_process(*pid, *separate_process_group, stop);
            }
            #[cfg(unix)]
            Self::Group { leader } => signal::signal_group(*leader, stop),
            #[cfg(all(feature = "shell-emulator", not(target_family = "wasm")))]
            Self::Emulated(sender) => {
                let _ = sender.send(true);
            }
        }
    }
}

impl RunningExecution {
    /// What a trace names the execution by.
    fn describe(&self) -> String {
        match self {
            Self::Process { pid, separate_process_group, .. } => {
                format!("process {pid} (own group: {separate_process_group})")
            }
            #[cfg(unix)]
            Self::Group { leader } => format!("group {leader}"),
            #[cfg(all(feature = "shell-emulator", not(target_family = "wasm")))]
            Self::Emulated(_) => "emulated".to_owned(),
        }
    }
}

#[derive(Clone, Copy)]
enum Stop {
    Graceful,
    #[cfg_attr(
        not(unix),
        expect(dead_code, reason = "only Unix has a stop gentler than ending the task")
    )]
    Forced,
}

impl ProcessTracker {
    /// Track children without giving them a process group of their own.
    /// On Unix they stay in the terminal's foreground group, so terminal
    /// signals reach them directly and a child reading the terminal is
    /// not stopped as a background job; cancellation in exchange reaches
    /// each child and its scanned descendants, not a group at once. Only
    /// Unix spawns into a separate group, so on other platforms this
    /// matches [`ProcessTracker::default`]. Without a controlling
    /// terminal there is no foreground group to stay in, and every child
    /// gets its own group regardless (see [`spawn_child`]).
    #[must_use]
    pub fn foreground() -> Self {
        Self { state: Arc::default(), separate_process_groups: false }
    }

    /// Cancel every registered execution. Returns `true` only to the caller
    /// that initiated cancellation.
    ///
    /// On Unix every process of the executions gets `SIGTERM` now, and a
    /// thread of its own kills those still running once the grace has
    /// passed, so the caller does not wait it out. pnpm waits for that thread
    /// before it exits (see [`crate::before_exit`]).
    #[expect(
        clippy::missing_panics_doc,
        reason = "the tracker lock guards only map and flag updates, which do not panic"
    )]
    pub fn cancel(&self) -> bool {
        let executions = {
            let mut state = self.state.lock().expect("process tracker lock is not poisoned");
            if state.cancelled {
                return false;
            }
            state.cancelled = true;
            let executions = state.executions
                .iter()
                .map(|(&id, execution)| (id, execution.clone()))
                .collect::<Vec<_>>();
            tracing::debug!(
                target: "pnpm::process_tracker",
                executions = ?executions.iter().map(|(id, execution)| (id, execution.describe())).collect::<Vec<_>>(),
                "cancel",
            );
            executions
        };
        stop_executions(&self.state, executions);
        true
    }

    #[must_use]
    #[expect(
        clippy::missing_panics_doc,
        reason = "the tracker lock guards only map and flag updates, which do not panic"
    )]
    pub fn is_cancelled(&self) -> bool {
        self.state.lock().expect("process tracker lock is not poisoned").cancelled
    }

    #[cfg(all(feature = "shell-emulator", not(target_family = "wasm")))]
    pub(crate) fn track_emulated(&self) -> EmulatedCancellation<'_> {
        let (sender, receiver) = watch::channel(false);
        let registration = self.register(RunningExecution::Emulated(sender));
        EmulatedCancellation { receiver, _registration: registration }
    }

    /// Track `execution` until the returned registration drops.
    ///
    /// A child registers only once its spawn has returned, and it runs from
    /// the moment it is spawned. A cancellation in between finds a script
    /// that is already running, so the registration stops it the way the
    /// cancellation stopped the others.
    fn register(&self, execution: RunningExecution) -> Registration<'_> {
        let (id, cancelled) = {
            let mut state = self.state.lock().expect("process tracker lock is not poisoned");
            let id = state.next_id;
            state.next_id += 1;
            state.executions.insert(id, execution.clone());
            (id, state.cancelled)
        };
        tracing::debug!(
            target: "pnpm::process_tracker",
            id,
            execution = execution.describe(),
            cancelled,
            "register",
        );
        if cancelled {
            stop_executions(&self.state, vec![(id, execution)]);
        }
        Registration { tracker: self, id }
    }
}

#[cfg(unix)]
fn stop_executions(state: &Arc<Mutex<TrackerState>>, executions: Vec<(usize, RunningExecution)>) {
    grace::stop_gracefully(state, executions);
}

#[cfg(not(unix))]
fn stop_executions(_: &Arc<Mutex<TrackerState>>, executions: Vec<(usize, RunningExecution)>) {
    for (_, execution) in executions {
        execution.stop();
    }
}

/// Spawn a child and optionally register it for cancellation. The default
/// tracker gives each Unix child its own process group; a foreground tracker
/// preserves the caller's process group and discovers descendants at cancel.
/// Without a controlling terminal a Unix child gets its own group either
/// way: a relayed signal then reaches the script behind a shell that would
/// not pass it on, and [`SpawnedChild::wait`] outlasts that shell.
///
/// A Unix child that gets its own group and would inherit pnpm's
/// controlling terminal as standard input gets a pipe in its place. pnpm writes
/// nothing to the pipe and closes it once the child has exited.
///
/// Every child also joins the interrupt relay for as long as the returned
/// handle lives, so a terminal signal reaches it and pnpm waits for it. A
/// Unix child with a group of its own is watched as well, so the group ends
/// with pnpm should pnpm die before the child. One that shares pnpm's group
/// has signals relayed behind it instead, as `shared_group.rs` describes.
pub fn spawn_child<'tracker>(
    command: &mut Command,
    process_tracker: Option<&'tracker ProcessTracker>,
) -> io::Result<SpawnedChild<'tracker>> {
    let placement = place_in_process_group(command, process_tracker);
    let own_process_group = placement.leads_group();
    // The child joins the relay only once it exists, and the watchdog's
    // first `sh` widens the gap. What reaches pnpm from here on is relayed
    // by `SpawningChild::joined` rather than by the handler, which cannot
    // see a child that has not joined.
    let mut spawning = crate::interrupt::spawning_child();
    #[cfg(unix)]
    let group_watchdog::ChildWatch { mut child, watched } =
        spawn_watching_own_group(command, own_process_group)?;
    #[cfg(not(unix))]
    let mut child = command.spawn()?;
    spawning.spawned();
    let terminal_input_stand_in = match placement {
        GroupPlacement::OwnWithInputStandIn => child.stdin.take(),
        GroupPlacement::Shared | GroupPlacement::Own => None,
    };
    crate::job_control::assign_child(&child);
    // A task a bail may cancel gets a job of its own, so the cancellation
    // reaches everything the task started.
    #[cfg(windows)]
    let job = process_tracker.and_then(|_| crate::job_control::TaskJob::contain(&child));
    #[cfg(unix)]
    let shared_group =
        (!own_process_group).then(|| shared_group::SharedGroupChild::register(child.id()));
    let relay = spawning.relay_to_child(child.id(), own_process_group);
    spawning.joined(&relay);
    let registration = process_tracker.map(|tracker| {
        tracker.register(RunningExecution::Process {
            pid: child.id(),
            separate_process_group: own_process_group,
            #[cfg(windows)]
            job,
        })
    });
    Ok(SpawnedChild {
        child,
        terminal_input_stand_in,
        own_process_group,
        registration,
        relay,
        #[cfg(unix)]
        shared_group,
        #[cfg(unix)]
        watched,
    })
}

/// Spawn `command`, watched when it leads a process group of its own.
#[cfg(unix)]
fn spawn_watching_own_group(
    command: &mut Command,
    own_process_group: bool,
) -> io::Result<group_watchdog::ChildWatch> {
    if own_process_group {
        group_watchdog::spawn(command)
    } else {
        Ok(group_watchdog::ChildWatch { child: command.spawn()?, watched: false })
    }
}

#[derive(Clone, Copy)]
enum GroupPlacement {
    /// The child stays in pnpm's process group.
    Shared,
    /// The child leads a process group and keeps the command's standard
    /// input.
    Own,
    /// The child leads a process group and reads a pipe [`SpawnedChild`]
    /// holds open.
    OwnWithInputStandIn,
}

impl GroupPlacement {
    fn leads_group(self) -> bool {
        match self {
            Self::Shared => false,
            Self::Own | Self::OwnWithInputStandIn => true,
        }
    }
}

fn place_in_process_group(
    command: &mut Command,
    process_tracker: Option<&ProcessTracker>,
) -> GroupPlacement {
    let separate_process_group =
        process_tracker.is_some_and(|tracker| tracker.separate_process_groups)
            || spawns_without_terminal();
    if separate_process_group {
        prepare_command(command);
    }
    // Only Unix gives a child a process group of its own, and only then
    // must a relayed signal address that group rather than the child.
    if !(cfg!(unix) && separate_process_group) {
        return GroupPlacement::Shared;
    }
    // A group of its own is a background job of the controlling terminal,
    // which stops it with `SIGTTIN` the moment it reads that terminal.
    if inherits_controlling_terminal(command) {
        command.stdin(Stdio::piped());
        return GroupPlacement::OwnWithInputStandIn;
    }
    GroupPlacement::Own
}

/// Whether the child would get pnpm's controlling terminal as standard
/// input.
#[cfg(unix)]
fn inherits_controlling_terminal(command: &Command) -> bool {
    command.inherits_stdin() && pnpm_ffi_signal::is_controlling_terminal(io::stdin().as_fd())
}

#[cfg(not(unix))]
fn inherits_controlling_terminal(_: &Command) -> bool {
    false
}

#[cfg(unix)]
fn spawns_without_terminal() -> bool {
    !crate::interrupt::has_controlling_terminal()
}

#[cfg(not(unix))]
fn spawns_without_terminal() -> bool {
    false
}

pub struct SpawnedChild<'tracker> {
    child: Child,
    /// The write end of the pipe the child reads in place of the terminal.
    /// Open for as long as the child runs, so the child never reads end of
    /// input from it.
    terminal_input_stand_in: Option<ChildStdin>,
    own_process_group: bool,
    registration: Option<Registration<'tracker>>,
    relay: crate::interrupt::SignalRelay,
    /// Declared after `relay`, so the child leaves the relay before the
    /// registration its queued signals are looked up in goes.
    #[cfg(unix)]
    shared_group: Option<shared_group::SharedGroupChild>,
    #[cfg(unix)]
    watched: bool,
}

impl SpawnedChild<'_> {
    pub fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }

    /// Wait for the child, and after a relayed signal for everything the
    /// signal reached: its whole process group, or what
    /// `shared_group.rs` signalled behind a child that leads none. A shell
    /// that died from the signal may have left the script it started still
    /// shutting down. pnpm then stops watching the group, so whatever the
    /// child left running in it is not ended by pnpm's own exit.
    pub fn wait(&mut self) -> io::Result<crate::process::ExitStatus> {
        let status = self.child.wait()?;
        #[cfg(unix)]
        if let Some(shared_group) = &self.shared_group {
            shared_group.reaped();
        }
        self.terminal_input_stand_in = None;
        tracing::debug!(
            target: "pnpm::process_tracker",
            pid = self.child.id(),
            %status,
            relayed = self.relay.relayed(),
            "reaped",
        );
        // The pid is free for reuse from here on. A bail may still stop the
        // rest of the child's group, which the wait below sits on, but no
        // longer anything by the child's pid.
        if self.own_process_group && self.relay.relayed() {
            #[cfg(unix)]
            if let Some(registration) = &self.registration {
                registration.keep_group_only();
            }
            wait_for_process_group(self.child.id());
        }
        self.registration = None;
        #[cfg(unix)]
        if let Some(shared_group) = &self.shared_group
            && self.relay.relayed()
        {
            shared_group.wait_for_relayed();
        }
        #[cfg(unix)]
        if std::mem::take(&mut self.watched) {
            group_watchdog::release(self.child.id());
        }
        Ok(status)
    }
}

/// Block until no process of the group led by `leader` is still running.
#[cfg(unix)]
fn wait_for_process_group(leader: u32) {
    let Ok(leader) = i32::try_from(leader) else { return };
    let table = cfg!(target_os = "linux").then(|| Path::new("/proc"));
    drain::wait_until_drained(|| group_is_running(leader, table), std::thread::sleep);
}

#[cfg(not(unix))]
fn wait_for_process_group(_: u32) {}

/// Whether the group led by `leader` may still hold a process that has not
/// exited, once the members that are pnpm's own children are reaped.
///
/// A member that another process adopted stays in the group as a zombie
/// until that process reaps it, and the kernel still counts it. When pnpm
/// is a container's PID 1, the outer pnpm of a nested `pnpm run` adopts the
/// script while it waits for the inner pnpm to exit. `table`, laid out as
/// Linux lays out `/proc`, tells such zombies apart from the members that
/// are still shutting down.
#[cfg(unix)]
fn group_is_running(leader: i32, table: Option<&Path>) -> bool {
    u32::try_from(leader).is_ok_and(pnpm_ffi_signal::group_has_members)
        && table.is_none_or(|table| process_table::has_running_member(table, leader))
}

#[cfg(all(feature = "shell-emulator", not(target_family = "wasm")))]
pub(crate) struct EmulatedCancellation<'tracker> {
    receiver: watch::Receiver<bool>,
    _registration: Registration<'tracker>,
}

#[cfg(all(feature = "shell-emulator", not(target_family = "wasm")))]
impl EmulatedCancellation<'_> {
    pub(crate) fn to_receiver(&self) -> watch::Receiver<bool> {
        self.receiver.clone()
    }
}

struct Registration<'tracker> {
    tracker: &'tracker ProcessTracker,
    id: usize,
}

impl Registration<'_> {
    /// Turn the registered child, which its waiter has just reaped, into the
    /// group it led (see [`RunningExecution::Group`]).
    #[cfg(unix)]
    fn keep_group_only(&self) {
        let mut state = self.tracker.state.lock().expect("process tracker lock is not poisoned");
        if let Some(execution) = state.executions.get_mut(&self.id)
            && let RunningExecution::Process { pid, separate_process_group: true } = *execution
        {
            *execution = RunningExecution::Group { leader: pid };
        }
    }
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        let id = self.id;
        let mut state = self.tracker.state.lock().expect("process tracker lock is not poisoned");
        state.executions.remove(&id);
        tracing::debug!(target: "pnpm::process_tracker", id, "deregister");
    }
}

#[cfg(unix)]
fn prepare_command(command: &mut Command) {
    command.process_group(0);
}

#[cfg(not(unix))]
fn prepare_command(_: &mut Command) {}

#[cfg(target_family = "wasm")]
fn terminate_process(pid: u32, _separate_process_group: bool, _stop: Stop) {
    if let Err(error) = pnpm_process::kill(pid) {
        eprintln!("Failed to terminate child process {pid}: {error}");
    }
}

#[cfg(not(unix))]
pub(crate) fn finish_cancellations() {}

#[cfg(unix)]
mod drain;
#[cfg(unix)]
mod grace;
#[cfg(unix)]
mod group_watchdog;
#[cfg(unix)]
mod process_table;
#[cfg(unix)]
mod shared_group;
#[cfg(unix)]
mod signal;
#[cfg(windows)]
mod windows;

#[cfg(all(test, unix))]
mod tests;
