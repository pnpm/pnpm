//! Relaying a signal behind a child that shares pnpm's process group.
//!
//! A signal aimed at pnpm alone, as `kill` sends it, reaches nothing pnpm
//! started. A child that leads a process group has it relayed to that
//! group. A child that shares pnpm's group cannot be addressed that way,
//! because the group also holds whatever started pnpm, and signalling the
//! child alone ends a shell that stays the script's parent while the script
//! runs on without one
//! ([pnpm/pnpm#19198](https://github.com/pnpm/pnpm/issues/19198)).
//!
//! The signal therefore goes to the child and to what
//! [`descendants_sharing_group`] finds behind it. That takes a process
//! listing, which a signal handler cannot run, so the handler queues the
//! signal with [`relay`] for a thread that can.

use super::{
    drain,
    signal::{
        Descendant,
        descendants_sharing_group,
        send,
    },
};
use std::{
    collections::BTreeMap,
    io::{
        self,
        Read as _,
        Write as _,
    },
    sync::{
        Mutex,
        MutexGuard,
        OnceLock,
        PoisonError,
        atomic::{
            AtomicBool,
            AtomicUsize,
            Ordering,
        },
    },
    thread,
};

/// The registered children, by [`SharedGroupChild::id`]. A pid does not
/// name one: a registration outlives its child while what was signalled
/// behind it shuts down, and the freed pid may pass to the next child.
static CHILDREN: Mutex<BTreeMap<usize, Relayed>> = Mutex::new(BTreeMap::new());

static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

/// `None` when the queue or its thread could not be started, which leaves
/// a signal to reach the child alone.
static RELAY: OnceLock<Option<Relay>> = OnceLock::new();

/// Signals [`relay`] has queued, and those of them the thread is done with.
static QUEUED: AtomicUsize = AtomicUsize::new(0);
static RELAYED: AtomicUsize = AtomicUsize::new(0);

/// Set once the thread can no longer read its queue.
static STOPPED: AtomicBool = AtomicBool::new(false);

struct Relay {
    queue: io::PipeWriter,
    /// The process group pnpm is in.
    group: i32,
}

struct Relayed {
    pid: u32,
    /// Whether pnpm has reaped the child, which frees its pid.
    reaped: bool,
    /// What the relayed signals reached behind the child.
    descendants: Vec<Descendant>,
}

/// A child's registration for signals relayed behind it, released when
/// dropped.
pub(super) struct SharedGroupChild {
    id: usize,
}

impl SharedGroupChild {
    /// Register the child `pid`, which pnpm has spawned and not reaped.
    pub(super) fn register(pid: u32) -> Self {
        RELAY.get_or_init(start);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        children().insert(id, Relayed { pid, reaped: false, descendants: Vec::new() });
        Self { id }
    }

    /// Record that pnpm has reaped the child, so nothing is sent to its pid
    /// from here on.
    pub(super) fn reaped(&self) {
        if let Some(relayed) = children().get_mut(&self.id) {
            relayed.reaped = true;
        }
    }

    /// Block until the queued signals are relayed and nothing they reached
    /// behind the child is still running.
    pub(super) fn wait_for_relayed(&self) {
        let Some(Some(relay)) = RELAY.get() else { return };
        drain::wait_until_drained(
            || is_relaying() || self.has_running_descendant(relay.group),
            thread::sleep,
        );
    }

    fn has_running_descendant(&self, group: i32) -> bool {
        children()
            .get(&self.id)
            .is_some_and(|relayed| {
                relayed.descendants
                    .iter()
                    .any(|descendant| descendant.is_running(group))
            })
    }
}

impl Drop for SharedGroupChild {
    fn drop(&mut self) {
        children().remove(&self.id);
    }
}

/// Queue `signal` for the child `pid` and what it started in pnpm's process
/// group, reporting whether it was queued. A signal that was not is the
/// caller's to send.
///
/// Async-signal-safe: atomic loads and updates, and `write`.
pub(crate) fn relay(pid: u32, signal: libc::c_int) -> bool {
    let Some(Some(relay)) = RELAY.get() else { return false };
    if STOPPED.load(Ordering::Acquire) {
        return false;
    }
    QUEUED.fetch_add(1, Ordering::AcqRel);
    // One write no longer than `PIPE_BUF` is atomic, so records taken on
    // different threads do not interleave.
    let queued = (&relay.queue)
        .write(&Record { pid, signal }.encode())
        .is_ok_and(|written| written == Record::LENGTH);
    if !queued {
        QUEUED.fetch_sub(1, Ordering::AcqRel);
    }
    queued
}

/// One queued signal, as the bytes that cross the pipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Record {
    pid: u32,
    signal: libc::c_int,
}

impl Record {
    const LENGTH: usize = 8;

    fn encode(self) -> [u8; Self::LENGTH] {
        let mut bytes = [0; Self::LENGTH];
        let (pid, signal) = bytes.split_at_mut(4);
        pid.copy_from_slice(&self.pid.to_ne_bytes());
        signal.copy_from_slice(&self.signal.to_ne_bytes());
        bytes
    }

    fn decode(bytes: [u8; Self::LENGTH]) -> Self {
        let [p0, p1, p2, p3, s0, s1, s2, s3] = bytes;
        Self {
            pid: u32::from_ne_bytes([p0, p1, p2, p3]),
            signal: libc::c_int::from_ne_bytes([s0, s1, s2, s3]),
        }
    }
}

fn start() -> Option<Relay> {
    let group = pnpm_ffi_signal::process_group_of(std::process::id())?;
    // Where `pipe2` is missing, a child forked before the ends are marked
    // close-on-exec inherits them. That costs nothing: no reader waits for
    // either end to close.
    let (reader, queue) = io::pipe().ok()?;
    thread::Builder::new()
        .name("pnpm-signal-relay".to_string())
        .spawn(move || relay_queued(reader, group))
        .ok()?;
    Some(Relay { queue, group })
}

fn relay_queued(mut queue: io::PipeReader, group: i32) {
    let mut record = [0; Record::LENGTH];
    while queue.read_exact(&mut record).is_ok() {
        let Record { pid, signal } = Record::decode(record);
        relay_behind(pid, signal, group);
        RELAYED.fetch_add(1, Ordering::AcqRel);
    }
    STOPPED.store(true, Ordering::Release);
}

/// Whether a queued signal has not been relayed yet.
fn is_relaying() -> bool {
    !STOPPED.load(Ordering::Acquire)
        && QUEUED.load(Ordering::Acquire) != RELAYED.load(Ordering::Acquire)
}

/// Send `signal` to the child `pid` and to what it started in `group`. A
/// child pnpm has reaped can start nothing more, and what earlier signals
/// reached behind it is signalled again.
fn relay_behind(pid: u32, signal: libc::c_int, group: i32) {
    let Some(registration) = Registration::of(&children(), pid) else { return };
    // The listing runs unlocked, so the child's waiter is not held up.
    let found =
        if registration.reaped { Vec::new() } else { descendants_sharing_group(pid, group) };
    let mut children = children();
    let Some(relayed) = children.get_mut(&registration.id) else { return };
    if !relayed.reaped
        && let Ok(target) = i32::try_from(pid)
    {
        send(target, signal);
    }
    relayed.remember(found);
    relayed.descendants
        .iter()
        .filter(|descendant| descendant.is_running(group))
        .for_each(|descendant| descendant.send(signal));
}

/// A registration as a queued signal finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Registration {
    id: usize,
    /// [`Relayed::reaped`] when the signal was read.
    reaped: bool,
}

impl Registration {
    /// The registration the pid `pid` names. A child pnpm has not reaped
    /// holds the pid, so it comes before a reaped one that had it earlier.
    fn of(children: &BTreeMap<usize, Relayed>, pid: u32) -> Option<Self> {
        children
            .iter()
            .filter(|(_, relayed)| relayed.pid == pid)
            .map(|(&id, relayed)| Self { id, reaped: relayed.reaped })
            .min_by_key(|registration| registration.reaped)
    }
}

impl Relayed {
    /// Add the descendants in `found` that no earlier listing found.
    fn remember(&mut self, found: Vec<Descendant>) {
        for descendant in found {
            let known = self.descendants
                .iter()
                .any(|known| known.pid() == descendant.pid());
            if !known {
                self.descendants.push(descendant);
            }
        }
    }
}

fn children() -> MutexGuard<'static, BTreeMap<usize, Relayed>> {
    CHILDREN.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
