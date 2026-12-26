//! Waiting for a script child that the terminal interrupted alongside pnpm.
//!
//! `Ctrl+C` raises `SIGINT` in every process of the terminal's foreground
//! group, so it reaches pnpm and the script pnpm started at the same
//! moment. Under the default disposition pnpm dies first and the shell
//! draws its prompt while the script is still shutting down, so whatever
//! the script writes next (or whatever the terminal answers a query the
//! script left open) lands on that prompt. pnpm instead relays the signal
//! to the children it started, waits for them, and ends the way they did.
//!
//! Every child spawned through [`crate::spawn_child`] registers here for
//! the length of its run. The relay escalates so a script cannot trap the
//! terminal: the first interrupt is passed on as it arrived, the second
//! becomes `SIGTERM`, and the third stops the waiting and lets the signal
//! take pnpm down.
//!
//! Windows has no signal to pass on: the console's control event reaches
//! every attached process at once. What a child needs ending there is the
//! case that never ends on its own, a `cmd` hosting a batch script, which
//! answers the event with a "Terminate batch job (Y/N)?" prompt and waits
//! on the answer forever. `cmd` asks only once the command it ran has
//! returned, so a `cmd` left without child processes of its own for a
//! grace after the interrupt is ended by pnpm, while one whose script is
//! still shutting down is waited for
//! ([pnpm/pnpm#14860](https://github.com/pnpm/pnpm/issues/14860)).
//!
//! A child that shares pnpm's process group has the terminal's interrupt
//! already, so pnpm does not pass that one on: a second `SIGINT` would
//! end a script that handles the signal once and then leaves the default
//! action in place, before its shutdown has finished
//! ([pnpm/pnpm#7374](https://github.com/pnpm/pnpm/issues/7374)). Only a
//! signal aimed at pnpm alone, as `kill` does, is relayed to that child,
//! and behind it to what it started, as `process_tracker/shared_group.rs`
//! describes.
//!
//! Without a controlling terminal, under a service manager or in a
//! container, `kill` is the only way a signal reaches pnpm, and the shell
//! running the script may not pass it on: a `sh` that stays the script's
//! parent dies from `SIGTERM` at once and holds a `SIGINT` until its child
//! exits, which it never does unsignalled. Each child then gets a process
//! group of its own, the relay signals the group, and pnpm waits until
//! nothing in the group is still running after a relayed signal, so the
//! script finishes shutting down before pnpm ends.

use crate::ScriptExit;
#[cfg(unix)]
use crate::process_tracker::relay_behind_shared_group_child;
use pnpm_signal_registry::SignalList;
#[cfg(unix)]
use std::sync::Once;
use std::sync::atomic::{
    AtomicI32,
    AtomicUsize,
    Ordering,
};

/// The number of interrupts pnpm relays to a child before it stops
/// waiting for that child. Once every child it reaches has had them, the
/// next interrupt ends pnpm instead.
const RELAYED_INTERRUPTS: usize = 2;

/// Counted up by the signal and console handlers, read through
/// [`interrupt_count`].
static INTERRUPTS: AtomicUsize = AtomicUsize::new(0);

/// The signal the handler took last, published before it counts it in
/// [`INTERRUPTS`], so a thread that sees the count change sees the signal
/// behind it.
#[cfg(unix)]
static LAST_SIGNAL: AtomicI32 = AtomicI32::new(0);

/// Children pnpm has spawned that have not joined the relay yet. The
/// handler passes a signal on to the children that have, so these are
/// children it cannot reach, and ending pnpm would leave them behind.
static SPAWNING_CHILDREN: AtomicUsize = AtomicUsize::new(0);

/// Signals pnpm took while it had a child being spawned, counted from the
/// first such child. A spawn in flight absorbs no more of them than a
/// child in the relay does, so spawning cannot hold the terminal.
static SPAWNING_INTERRUPTS: AtomicUsize = AtomicUsize::new(0);

/// Leave every console interrupt from now on to the running children.
///
/// For a process that only waits for one child that handles the console's
/// events itself, such as another pnpm. The console delivers each event to
/// that child too, so this process reports it handled and goes on waiting.
/// The relay then never ends the child: a pnpm ended from outside would skip
/// releasing its process-tree cleanup, which would end what its command left
/// running. A kill of this process still ends the child through the job.
#[cfg(windows)]
pub fn leave_interrupts_to_children() {
    windows::leave_interrupts_to_children();
}

/// How many interrupts and terminations have reached pnpm so far: signals
/// pnpm handles, or console control events on Windows. `pnpm run` reads
/// it before and after a script, so it can tell a script the user ended
/// from one that failed on its own after an earlier, handled interrupt.
/// The user ended the former, so its status is not a lifecycle failure to
/// report, and pnpm ends with it all the same (pnpm/pnpm#16579).
///
/// A signal the kernel has queued for pnpm but whose handler has not run
/// yet counts as arrived. `Ctrl+C` reaches pnpm and the script together,
/// and the kernel may hand pnpm's copy to a thread other than the one
/// that waits for the script, so the script's exit can be read before
/// that handler runs.
#[must_use]
pub fn interrupt_count() -> usize {
    // A handler that runs between the two reads has moved its signal from
    // pending to counted, so the sample is retaken until it is stable.
    loop {
        let handled = INTERRUPTS.load(Ordering::Relaxed);
        let pending = pending_interrupts();
        if INTERRUPTS.load(Ordering::Relaxed) == handled {
            return handled + pending;
        }
    }
}

/// How many of the interrupts [`install_handler`] handles are queued for
/// pnpm and not yet handled.
#[cfg(unix)]
fn pending_interrupts() -> usize {
    pnpm_ffi_signal::pending_count(&HANDLED_INTERRUPTS)
}

#[cfg(not(unix))]
fn pending_interrupts() -> usize {
    0
}

/// One running child: the process to signal, negated to address the whole
/// process group when the child leads one, or `0` when the entry is free.
///
/// Entries form a list the signal handler walks, so they are leaked rather
/// than freed, and the entry a finished child leaves behind is reused by
/// the next one. The handler then only reads atomics, which is
/// async-signal-safe, while the list itself has no fixed size: a table
/// with one would stop covering children once a wide `--parallel` run
/// filled it, and those children would survive the interrupt.
struct RelayEntry {
    target: AtomicI32,
    /// A handle that can end and await the child, opened at registration
    /// while the child is provably alive. The handle pins the process
    /// object, so the pid in `target` can never come to name a recycled
    /// process between this entry's release and a late termination.
    ///
    /// The lock guards the handle through its lifecycle: a termination
    /// holds it for the length of its call, a release for the target
    /// clear, and a claim for the handle's retirement. A handle is
    /// therefore dropped only when no termination can be using it. A lock
    /// is allowed here because Windows delivers a console event on a
    /// thread of its own rather than in a signal handler.
    #[cfg(windows)]
    handle: std::sync::Mutex<Option<pnpm_ffi_process::ProcessHandle>>,
    /// Interrupts relayed to the child holding this entry. Counting per
    /// child rather than per process is what gives a script that starts
    /// later its own plain first interrupt, while still escalating for
    /// one that sits through them.
    relays: AtomicUsize,
    /// [`INTERRUPTS`] up to which the child holding this entry has been
    /// relayed its interrupts. The handler and [`SpawningChild::joined`]
    /// each advance it before relaying what lies past it, so every
    /// interrupt reaches the child through exactly one of them.
    #[cfg(unix)]
    relayed_through: AtomicUsize,
    /// [`INTERRUPTS`] as it stood once the child existed. An interrupt
    /// counted up to it was taken before the child could share pnpm's
    /// process group.
    #[cfg(unix)]
    spawned_at: AtomicUsize,
}

/// Where a child's relay starts: the [`RelayEntry`] fields of the same
/// names, set before the entry is published.
#[cfg(unix)]
#[derive(Clone, Copy)]
struct Handover {
    relayed_through: usize,
    spawned_at: usize,
}

static RELAY_ENTRIES: SignalList<RelayEntry> = SignalList::new();

/// A claim in progress: the entry belongs to a spawn that has not
/// published its child yet. No process or process group is ever
/// `i32::MIN`, so it cannot collide with a real target.
const CLAIMING: i32 = i32::MIN;

/// A child's registration in the relay, released when dropped.
pub(crate) struct SignalRelay {
    entry: Option<&'static RelayEntry>,
}

impl SignalRelay {
    /// Whether pnpm has relayed a signal to this child.
    pub(crate) fn relayed(&self) -> bool {
        self.entry.is_some_and(|entry| entry.relays.load(Ordering::Relaxed) > 0)
    }
}

/// Relay to the child holding `entry` the interrupts counted up to
/// `taken` that it has not been relayed yet, `signal` being the last of
/// them, and report whether pnpm keeps waiting for that child after the
/// last of them.
///
/// The first interrupt is passed on as it arrived, unless
/// [`kernel_gave_it_to_the_child`]. The second becomes `SIGTERM`. Past
/// those, pnpm stops waiting.
#[cfg(unix)]
fn relay_through(entry: &RelayEntry, target: i32, taken: usize, signal: libc::c_int) -> bool {
    let Some(relayed) = advance_relayed_through(entry, taken) else {
        // Whoever advanced past `taken` relayed it.
        return entry.relays.load(Ordering::Relaxed) <= RELAYED_INTERRUPTS;
    };
    let count = taken - relayed;
    let first = entry.relays.fetch_add(count, Ordering::Relaxed);
    for step in first..first.saturating_add(count).min(RELAYED_INTERRUPTS) {
        let relayed_signal = if step > 0 {
            libc::SIGTERM
        } else if kernel_gave_it_to_the_child(
            relayed < entry.spawned_at.load(Ordering::Relaxed),
            target,
            signal,
            pnpm_ffi_signal::holds_the_terminal(),
        ) {
            continue;
        } else {
            signal
        };
        if !relay_behind_the_child(target, signal, relayed_signal) {
            pnpm_ffi_signal::signal_target(aimed_at(target), relayed_signal);
        }
    }
    // The last interrupt counted is the one being answered.
    first + count <= RELAYED_INTERRUPTS
}

/// Move `entry`'s `relayed_through` up to `taken`, and return where it
/// stood, or `None` when it already stood there or past it.
#[cfg(unix)]
fn advance_relayed_through(entry: &RelayEntry, taken: usize) -> Option<usize> {
    let mut relayed = entry.relayed_through.load(Ordering::Acquire);
    while relayed < taken {
        match entry.relayed_through.compare_exchange_weak(
            relayed,
            taken,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return Some(relayed),
            Err(current) => relayed = current,
        }
    }
    None
}

/// Whether the kernel has given `signal` to the child `target` names
/// without the relay, which it does for a child that was already in
/// pnpm's own process group when the terminal signalled that group.
///
/// `missed_the_child` says pnpm took the signal before the child existed,
/// so no group the child is in carried it. A negative `target` is a group
/// of the child's own, which the terminal never reaches.
#[cfg(unix)]
fn kernel_gave_it_to_the_child(
    missed_the_child: bool,
    target: i32,
    signal: libc::c_int,
    pnpm_holds_the_terminal: bool,
) -> bool {
    !missed_the_child && target > 0 && signal == libc::SIGINT && pnpm_holds_the_terminal
}

/// Hand `relayed_signal`, which answers `signal`, to
/// [`relay_behind_shared_group_child`] for a child that shares pnpm's process group,
/// and report whether it took it.
///
/// A signal [`terminal_sent_it`] is not handed over: the script behind the
/// child has had it from the terminal, and a second one would cut its
/// shutdown short.
///
/// Async-signal-safe.
#[cfg(unix)]
fn relay_behind_the_child(target: i32, signal: libc::c_int, relayed_signal: libc::c_int) -> bool {
    let Ok(pid) = u32::try_from(target) else { return false };
    !terminal_sent_it(signal, Terminal::of_pnpm())
        && relay_behind_shared_group_child(pid, relayed_signal)
}

/// What pnpm has of a controlling terminal when a signal arrives.
#[cfg(unix)]
#[derive(Clone, Copy)]
enum Terminal {
    /// pnpm's process group is the terminal's foreground group.
    Foreground,
    /// pnpm has a controlling terminal whose foreground group is another.
    Background,
    /// pnpm has no controlling terminal.
    Absent,
}

#[cfg(unix)]
impl Terminal {
    /// Async-signal-safe.
    fn of_pnpm() -> Self {
        if pnpm_ffi_signal::holds_the_terminal() {
            Self::Foreground
        } else if has_controlling_terminal() {
            Self::Background
        } else {
            Self::Absent
        }
    }
}

/// Whether `signal` is taken for one the terminal sent, which reaches its
/// whole foreground group and not pnpm alone.
///
/// A child that shares pnpm's process group had a terminal when it was
/// spawned (see [`crate::spawn_child`]), so a hangup without one comes
/// from the terminal that went away. `kill` cannot be told from the
/// terminal for the two signals a terminal sends, and no terminal sends
/// `SIGTERM`.
#[cfg(unix)]
fn terminal_sent_it(signal: libc::c_int, terminal: Terminal) -> bool {
    match terminal {
        Terminal::Foreground => matches!(signal, libc::SIGINT | libc::SIGHUP),
        Terminal::Background => false,
        Terminal::Absent => signal == libc::SIGHUP,
    }
}

/// A child pnpm has spawned that has not joined the relay yet.
///
/// pnpm waits for every child it spawns, so a signal that arrives before
/// the child joins must still reach it: nothing else would end that child,
/// and pnpm would wait for it for as long as it ran. The handler therefore
/// counts a child being spawned as one more to wait for, and
/// [`Self::joined`] passes on what the handler could not.
pub(crate) struct SpawningChild {
    /// [`INTERRUPTS`] as it stood before the child was spawned.
    #[cfg(unix)]
    before_spawn: usize,
    /// [`INTERRUPTS`] as it stood once the child existed.
    #[cfg(unix)]
    once_spawned: usize,
}

/// Account for a child pnpm is about to spawn, and take the signals that
/// would otherwise end pnpm with their default disposition.
///
/// Call it before the spawn: a signal taken from here on is one the
/// handler cannot pass on, and one pnpm must outlive, or the child would
/// be left behind by the very spawn that created it.
pub(crate) fn spawning_child() -> SpawningChild {
    install_handler();
    // Counted before the claim, never after: a signal the claim keeps pnpm
    // alive for has to be one `SpawningChild::joined` can still see. Taken
    // the other way round, a signal landing between the two would raise the
    // count the claim is about to read, leave the claim holding a snapshot
    // that already includes it, and so be relayed to nobody, while the claim
    // kept pnpm waiting for the child it went on to spawn. The `Acquire` load
    // keeps the claim below it.
    #[cfg(unix)]
    let taken = INTERRUPTS.load(Ordering::Acquire);
    if SPAWNING_CHILDREN.fetch_add(1, Ordering::Release) == 0 {
        SPAWNING_INTERRUPTS.store(0, Ordering::Release);
    }
    SpawningChild {
        #[cfg(unix)]
        before_spawn: taken,
        #[cfg(unix)]
        once_spawned: taken,
    }
}

impl SpawningChild {
    /// Record that the child now exists, so a signal counted from here on
    /// reached whatever process group the child is already in.
    #[cfg_attr(
        not(unix),
        expect(
            clippy::unused_self,
            clippy::needless_pass_by_ref_mut,
            reason = "only Unix relays what a spawn missed",
        )
    )]
    pub(crate) fn spawned(&mut self) {
        #[cfg(unix)]
        {
            self.once_spawned = INTERRUPTS.load(Ordering::Acquire);
        }
    }

    /// Relay the terminal signals pnpm receives to the spawned child `pid`
    /// until the returned guard is dropped. The handler relays only what
    /// [`Self::joined`] does not.
    ///
    /// `own_process_group` says the child leads a process group of its own
    /// (see [`crate::ProcessTracker`]); the whole group is then signalled,
    /// because the terminal's signals never reach it.
    #[cfg_attr(
        not(unix),
        expect(clippy::unused_self, reason = "only Unix relays what a spawn missed")
    )]
    pub(crate) fn relay_to_child(&self, pid: u32, own_process_group: bool) -> SignalRelay {
        register(
            pid,
            own_process_group,
            #[cfg(unix)]
            Handover { relayed_through: self.before_spawn, spawned_at: self.once_spawned },
        )
    }

    /// Hand the child over to `relay`, passing on whatever pnpm took while
    /// it was being spawned that the handler has not.
    #[cfg(unix)]
    pub(crate) fn joined(self, relay: &SignalRelay) {
        if let Some(entry) = relay.entry {
            // `SeqCst` pairs with the count in `count_signal`: a signal
            // whose walk missed the entry published above is seen here.
            let taken = INTERRUPTS.load(Ordering::SeqCst);
            relay_through(
                entry,
                entry.target.load(Ordering::Acquire),
                taken,
                LAST_SIGNAL.load(Ordering::Relaxed),
            );
        }
        // The spawn ends only once the child has what it missed.
        drop(self);
    }

    /// The console delivers its event to every process attached to it, so a
    /// child that joined the relay late has the event already.
    #[cfg(not(unix))]
    pub(crate) fn joined(self, _relay: &SignalRelay) {
        drop(self);
    }
}

impl Drop for SpawningChild {
    fn drop(&mut self) {
        SPAWNING_CHILDREN.fetch_sub(1, Ordering::Release);
    }
}

impl Drop for SignalRelay {
    fn drop(&mut self) {
        if let Some(entry) = self.entry {
            #[cfg(windows)]
            let _handle = entry.handle.lock().expect("relay handle lock is not poisoned");
            entry.target.store(0, Ordering::Release);
        }
    }
}

/// Claim a relay entry for `pid`, starting it at `handover`.
fn register(pid: u32, own_process_group: bool, #[cfg(unix)] handover: Handover) -> SignalRelay {
    install_handler();
    let Ok(pid) = i32::try_from(pid) else {
        return SignalRelay { entry: None };
    };
    let target = if own_process_group { -pid } else { pid };
    #[cfg(windows)]
    let handle = open_child_handle(pid);
    SignalRelay {
        entry: Some(claim_entry(
            target,
            #[cfg(unix)]
            handover,
            #[cfg(windows)]
            handle,
        )),
    }
}

/// Open a handle to end and await the child while it is provably alive:
/// pnpm still holds its own handle for a child it just spawned, so the
/// process object (and its pid) cannot have been recycled.
///
/// `None` only means the child cannot be ended through a handle later,
/// which the termination path skips.
#[cfg(windows)]
fn open_child_handle(pid: i32) -> Option<pnpm_ffi_process::ProcessHandle> {
    pnpm_ffi_process::ProcessHandle::open(u32::try_from(pid).ok()?)
}

/// Take the first free entry for `target`, or extend the list with one.
fn claim_entry(
    target: i32,
    #[cfg(unix)] handover: Handover,
    #[cfg(windows)] handle: Option<pnpm_ffi_process::ProcessHandle>,
) -> &'static RelayEntry {
    #[cfg(windows)]
    let handle = std::cell::Cell::new(handle);
    RELAY_ENTRIES.claim_or_push(
        |entry| {
            // The plain read first keeps a scan past occupied entries to
            // shared loads: a failing `compare_exchange` would still take
            // each line exclusively, which is what a wide parallel run
            // would pay for on every spawn.
            if entry.target.load(Ordering::Relaxed) != 0
                || entry.target
                    .compare_exchange(0, CLAIMING, Ordering::AcqRel, Ordering::Relaxed)
                    .is_err()
            {
                return false;
            }
            // The entry is this thread's alone now, so the count can be
            // cleared before the child is published. Clearing it before
            // taking the entry would let a thread that lost the race wipe
            // the escalation of whichever child won it.
            entry.relays.store(0, Ordering::Relaxed);
            #[cfg(unix)]
            {
                entry.relayed_through.store(handover.relayed_through, Ordering::Relaxed);
                entry.spawned_at.store(handover.spawned_at, Ordering::Relaxed);
            }
            // The handle the previous child left is dropped only now, with
            // the entry unpublished and the lock held, so no termination
            // can be using it.
            #[cfg(windows)]
            {
                *entry.handle.lock().expect("relay handle lock is not poisoned") = handle.take();
            }
            // `SeqCst` pairs with the count in `count_signal`: a signal
            // counted after the claim read its handover is seen by the walk.
            entry.target.store(target, Ordering::SeqCst);
            true
        },
        || RelayEntry {
            target: AtomicI32::new(target),
            #[cfg(windows)]
            handle: std::sync::Mutex::new(handle.take()),
            relays: AtomicUsize::new(0),
            #[cfg(unix)]
            relayed_through: AtomicUsize::new(handover.relayed_through),
            #[cfg(unix)]
            spawned_at: AtomicUsize::new(handover.spawned_at),
        },
    )
}

/// Call `visit` with every registered child and report whether there was
/// one. The walk allocates nothing, so a signal handler can run it.
fn visit_targets(mut visit: impl FnMut(&'static RelayEntry, i32)) -> bool {
    let mut visited = false;
    RELAY_ENTRIES.for_each(|entry| {
        let target = entry.target.load(Ordering::SeqCst);
        if target != 0 && target != CLAIMING {
            visited = true;
            visit(entry, target);
        }
    });
    visited
}

/// End pnpm the way `exit` ended.
///
/// A child killed by a signal makes pnpm re-raise that signal on itself,
/// so the shell reports an interrupted command rather than a plain
/// non-zero exit. Anything else exits with the child's code. Either way
/// pnpm ends on its own, so what the script left running outlives it.
#[cfg(unix)]
pub fn exit_like(exit: ScriptExit) -> ! {
    use std::os::unix::process::ExitStatusExt;

    if let ScriptExit::Process(status) = exit
        && let Some(signal) = status.signal()
    {
        crate::before_exit();
        pnpm_fs::die_from_signal(signal);
    }
    crate::exit(exit.code().unwrap_or(1));
}

/// End pnpm the way `exit` ended. Windows has no signals, so that is the
/// script's exit code.
#[cfg(not(unix))]
pub fn exit_like(exit: ScriptExit) -> ! {
    #[cfg(target_family = "wasm")]
    if let ScriptExit::Process(status) = exit
        && let Some(signal) = status.signal()
    {
        crate::exit(128 + signal);
    }
    crate::exit(exit.code().unwrap_or(1));
}

/// The interrupts pnpm handles, which are also the ones
/// [`pending_interrupts`] counts: a queued delivery only matters where
/// pnpm would handle it.
#[cfg(unix)]
const HANDLED_INTERRUPTS: [pnpm_ffi_signal::Interrupt; 3] = [
    pnpm_ffi_signal::Interrupt::Interrupt,
    pnpm_ffi_signal::Interrupt::Terminate,
    pnpm_ffi_signal::Interrupt::Hangup,
];

#[cfg(unix)]
fn install_handler() {
    pnpm_fs::install_temp_file_cleanup();
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        pnpm_ffi_signal::install(&HANDLED_INTERRUPTS, relay_signal);
    });
}

/// Pass the interrupt on to the running children, or end pnpm when there is
/// no longer anything to wait for.
///
/// Everything it calls is async-signal-safe: atomic loads and updates,
/// `kill`, `signal`, `raise`, and `_exit`. The disposition it replaced is
/// not passed on: a relay that keeps pnpm running must not let the default
/// end it, and one that decides pnpm dies goes through
/// `die_from_signal`, which ends the process itself.
#[cfg(unix)]
fn relay_signal(interrupt: pnpm_ffi_signal::Interrupt, _replaced: pnpm_ffi_signal::Replaced<'_>) {
    take_signal(signal_number(interrupt));
}

/// Count and relay `signal` as the installed handler does.
///
/// A test that raised the signal for real would have the kernel deliver
/// it process-wide: to the test runner's own process, and through
/// [`visit_targets`] to the children of every test sharing that process.
/// The kernel's part is to call the handler, so a test calls this and
/// leaves both alone.
#[cfg(unix)]
pub(crate) fn take_signal(signal: libc::c_int) {
    relay_counted(count_signal(signal), signal);
}

/// Count `signal` in [`INTERRUPTS`] and return the count it made.
#[cfg(unix)]
pub(crate) fn count_signal(signal: libc::c_int) -> usize {
    LAST_SIGNAL.store(signal, Ordering::Relaxed);
    // `SeqCst`, as the publication in `claim_entry` and the load in
    // `SpawningChild::joined` are: a child published while this signal is
    // in flight is either seen by the walk in `relay_counted` or sees
    // this count when it joins.
    INTERRUPTS.fetch_add(1, Ordering::SeqCst) + 1
}

/// The rest of [`take_signal`] for the signal [`count_signal`] counted as
/// `taken`.
#[cfg(unix)]
pub(crate) fn relay_counted(taken: usize, signal: libc::c_int) {
    let spawning = SPAWNING_CHILDREN.load(Ordering::Acquire) > 0
        && SPAWNING_INTERRUPTS.fetch_add(1, Ordering::Relaxed) < RELAYED_INTERRUPTS;
    let mut still_listening = spawning;
    let registered = visit_targets(|entry, target| {
        still_listening |= relay_to(entry, target, taken, signal);
    });
    // Nothing left to wait for, or every child has had its interrupt and
    // its `SIGTERM` and sat through both.
    if !(registered || spawning) || !still_listening {
        pnpm_fs::die_from_signal(signal);
    }
}

#[cfg(unix)]
fn signal_number(interrupt: pnpm_ffi_signal::Interrupt) -> libc::c_int {
    match interrupt {
        pnpm_ffi_signal::Interrupt::Interrupt => libc::SIGINT,
        pnpm_ffi_signal::Interrupt::Terminate => libc::SIGTERM,
        pnpm_ffi_signal::Interrupt::Hangup => libc::SIGHUP,
    }
}

/// [`relay_through`] for the handler, which read `target` from `entry`
/// during its walk.
#[cfg(unix)]
fn relay_to(entry: &RelayEntry, target: i32, taken: usize, signal: libc::c_int) -> bool {
    // pnpm reaps a child before releasing its entry, so an entry that
    // has turned over since the walk read it names a process pnpm no
    // longer owns. Leave it alone, and leave the child that took the
    // entry its own first interrupt.
    if entry.target.load(Ordering::Acquire) != target {
        return false;
    }
    relay_through(entry, target, taken, signal)
}

/// What a relay entry's `target` names. A negative target names the
/// process group the child leads, which is the form [`register`]
/// stores for a child that leads one.
#[cfg(unix)]
fn aimed_at(target: i32) -> pnpm_ffi_signal::Target {
    if target < 0 {
        pnpm_ffi_signal::Target::Group(target.unsigned_abs())
    } else {
        pnpm_ffi_signal::Target::Process(target.unsigned_abs())
    }
}

/// Whether pnpm has a controlling terminal. Without one, only `kill` can
/// signal pnpm, and nothing signals its children but pnpm.
///
/// Async-signal-safe.
#[cfg(unix)]
pub(crate) fn has_controlling_terminal() -> bool {
    pnpm_ffi_signal::has_controlling_terminal()
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::install_handler;

#[cfg(target_family = "wasm")]
mod wasm;

#[cfg(all(test, unix))]
mod tests;
#[cfg(target_family = "wasm")]
use wasm::install_handler;

#[cfg(not(any(unix, windows, target_family = "wasm")))]
fn install_handler() {}
