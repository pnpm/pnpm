//! Signalling a Unix task, and finding the descendants a signal to its
//! process group does not reach.

#[cfg(target_os = "linux")]
pub(super) mod linux;

use super::{
    RunningExecution,
    Stop,
};
use crate::process::Command;
use std::{
    collections::HashMap,
    io::Read,
    process::Stdio,
    sync::mpsc,
    time::{
        Duration,
        Instant,
    },
};

impl Stop {
    fn signal(self) -> libc::c_int {
        match self {
            Self::Graceful => libc::SIGTERM,
            Self::Forced => libc::SIGKILL,
        }
    }
}

impl RunningExecution {
    /// What a signal for this execution addresses: the process group the
    /// child leads, or the child alone.
    pub(super) fn signal_target(&self) -> Option<i32> {
        match self {
            Self::Process { pid, separate_process_group } => {
                let pid = i32::try_from(*pid).ok()?;
                Some(if *separate_process_group { -pid } else { pid })
            }
            Self::Group { leader } => i32::try_from(*leader).ok().map(|leader| -leader),
            #[cfg(feature = "shell-emulator")]
            Self::Emulated(_) => None,
        }
    }
}

pub(super) fn terminate_process(pid: u32, separate_process_group: bool, stop: Stop) {
    let execution = RunningExecution::Process { pid, separate_process_group };
    if let Some(target) = execution.signal_target() {
        signal(target, stop);
    }
}

/// Signal `target`: a negative target signals the process group
/// [`super::spawn_child`] created, a positive one a child or a descendant
/// pnpm listed.
pub(super) fn signal(target: i32, stop: Stop) {
    send(target, stop.signal());
}

/// Send `signal` to `target`, which [`signal`] describes.
pub(super) fn send(target: i32, signal: libc::c_int) {
    let outcome = pnpm_ffi_signal::try_signal_target(kill_target(target), signal);
    tracing::debug!(
        target: "pnpm::process_tracker",
        target_pid = target,
        signal,
        sent = outcome.is_ok(),
        error = outcome.err().map(tracing::field::display),
        "signal",
    );
}

/// Signal the group a reaped child led, while it still has a member.
pub(super) fn signal_group(leader: u32, stop: Stop) {
    if let Ok(leader) = i32::try_from(leader)
        && group_has_member(-leader)
    {
        signal(-leader, stop);
    }
}

/// Whether the process group `target` names (negative) still has a member.
/// While it does, its id cannot be handed to another process or group, so
/// a signal to it reaches only the group pnpm created.
pub(super) fn group_has_member(target: i32) -> bool {
    pnpm_ffi_signal::target_exists(kill_target(target))
}

/// Whether `pid` is in a process group that one of `targets` signals.
pub(super) fn in_signalled_group(pid: i32, targets: &[i32]) -> bool {
    u32::try_from(pid)
        .ok()
        .and_then(pnpm_ffi_signal::process_group_of)
        .is_some_and(|group| group > 0 && targets.contains(&-group))
}

/// Read a signed target the way `kill` reads one: a negative number is the
/// process group that the matching positive number leads.
fn kill_target(target: i32) -> pnpm_ffi_signal::Target {
    if target < 0 {
        pnpm_ffi_signal::Target::Group(target.unsigned_abs())
    } else {
        pnpm_ffi_signal::Target::Process(target.unsigned_abs())
    }
}

/// A descendant of a task, found through the parent links of a process
/// listing.
///
/// Its pid may be reused by another process between the listing and a
/// signal, so on Linux the descendant is pinned through a pidfd as soon as it
/// is found, and kept only if it still has the parent the listing named. A
/// pidfd keeps its pid from being reused, and a signal sent through it
/// reaches that process or none. Other Unix systems have no such handle, and
/// signal the pid right after the listing.
pub(super) struct Descendant {
    pid: i32,
    #[cfg(target_os = "linux")]
    pinned: Option<pnpm_ffi_signal::PinnedTarget>,
}

impl Descendant {
    /// The descendant `pid` that the listing gave `parent`, or `None` once it
    /// is no longer that process.
    fn find(pid: u32, parent: u32) -> Option<Self> {
        let signed = i32::try_from(pid).ok()?;
        #[cfg(target_os = "linux")]
        {
            let pinned = match pnpm_ffi_signal::PinnedTarget::pin(pid) {
                pnpm_ffi_signal::Pin::Target(pinned) => Some(pinned),
                // Nothing pinned, so the id is signalled as it is and
                // there is no reuse the check below could catch.
                pnpm_ffi_signal::Pin::Unsupported => None,
                // A kernel that pins but refused this one leaves no way to
                // tell the process from a stranger reusing its id.
                pnpm_ffi_signal::Pin::Refused | pnpm_ffi_signal::Pin::Gone => return None,
            };
            // With the process pinned its id cannot be reused, so the parent
            // `/proc` gives it now is the one the pinned process has.
            if pinned.is_some() && linux::parent_of(signed)? != parent {
                return None;
            }
            Some(Self { pid: signed, pinned })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = parent;
            Some(Self { pid: signed })
        }
    }

    pub(super) fn pid(&self) -> i32 {
        self.pid
    }

    pub(super) fn signal(&self, stop: Stop) {
        self.send(stop.signal());
    }

    /// Send `signal`, through the pidfd when the descendant is pinned.
    pub(super) fn send(&self, signal: libc::c_int) {
        #[cfg(target_os = "linux")]
        if let Some(pinned) = &self.pinned {
            let outcome = pinned.signal(signal);
            tracing::debug!(
                target: "pnpm::process_tracker",
                pid = self.pid,
                signal,
                sent = outcome.is_ok(),
                error = outcome.err().map(tracing::field::display),
                "signal a descendant through its pidfd",
            );
            return;
        }
        send(self.pid, signal);
    }

    /// Whether the descendant is still in `group`, the process group it was
    /// found in, and has not exited. One pnpm adopted, as a container's
    /// PID 1 does, is reaped here once it has.
    ///
    /// Without a pidfd the id may have passed to another process, which is
    /// taken for the descendant only while it is in `group`.
    pub(super) fn is_running(&self, group: i32) -> bool {
        let Ok(pid) = u32::try_from(self.pid) else { return false };
        #[cfg(target_os = "linux")]
        if let Some(pinned) = &self.pinned {
            let _ = pinned.exited(pnpm_ffi_signal::Waiting::Poll, pnpm_ffi_signal::Reaping::Take);
            // Once the descendant is reaped its id may name another
            // process, which the process table would show running.
            let gone = pinned
                .signal(0)
                .is_err_and(|error| error.raw_os_error() == Some(libc::ESRCH));
            if gone {
                return false;
            }
        }
        super::process_table::is_running_in_group(std::path::Path::new("/proc"), pid, group)
    }
}

pub(super) fn descendant_processes(roots: &[u32]) -> Vec<Descendant> {
    if roots.is_empty() {
        return Vec::new();
    }
    let Some(listing) = process_listing() else {
        return Vec::new();
    };
    ProcessListing::parse(&listing).descendants(roots.to_vec(), |_| true)
}

/// The descendants of `child` that a signal to a process group of the
/// child's own would reach, for a child that shares `group` with pnpm
/// instead: those still in `group`, down to and including any pnpm, which
/// relays what it receives to what it started.
pub(super) fn descendants_sharing_group(child: u32, group: i32) -> Vec<Descendant> {
    let Some(listing) = process_listing() else {
        return Vec::new();
    };
    let listing = ProcessListing::parse(&listing);
    if listing.runs_pnpm(child) {
        return Vec::new();
    }
    let mut descendants = listing.descendants(vec![child], |pid| {
        pnpm_ffi_signal::process_group_of(pid) == Some(group)
    });
    // Whatever the walk found below a pnpm is that pnpm's to signal.
    descendants.retain(|descendant| {
        u32::try_from(descendant.pid()).is_ok_and(|pid| !listing.is_below_pnpm(pid, child))
    });
    descendants
}

/// The parent links and command names of a `pid ppid comm` listing.
#[derive(Default)]
struct ProcessListing {
    children: HashMap<u32, Vec<u32>>,
    parents: HashMap<u32, u32>,
    pnpm: Vec<u32>,
}

impl ProcessListing {
    fn parse(listing: &str) -> Self {
        let mut parsed = Self::default();
        for line in listing.lines() {
            let Some((pid, parent, command)) = split_listing_line(line) else {
                continue;
            };
            let (Ok(pid), Ok(parent)) = (pid.parse(), parent.parse()) else {
                continue;
            };
            parsed.children
                .entry(parent)
                .or_default()
                .push(pid);
            parsed.parents.insert(pid, parent);
            if names_pnpm(command) {
                parsed.pnpm.push(pid);
            }
        }
        parsed
    }

    /// The descendants of `roots` reached through processes `follow`
    /// accepts. One it rejects is left out together with what it started.
    fn descendants(&self, roots: Vec<u32>, follow: impl Fn(u32) -> bool) -> Vec<Descendant> {
        let mut descendants = Vec::new();
        let mut stack = roots;
        while let Some(parent) = stack.pop() {
            let found = self.children
                .get(&parent)
                .into_iter()
                .flatten()
                .filter(|&&pid| follow(pid));
            for &pid in found {
                stack.push(pid);
                descendants.extend(Descendant::find(pid, parent));
            }
        }
        descendants
    }

    fn runs_pnpm(&self, pid: u32) -> bool {
        self.pnpm.contains(&pid)
    }

    /// Whether a pnpm sits between `descendant` and `root`.
    fn is_below_pnpm(&self, descendant: u32, root: u32) -> bool {
        let mut ancestor = Some(descendant);
        // A listing is a tree, but one read while ids are reused may not
        // be, so the climb is no longer than the listing.
        for _ in 0..self.parents.len() {
            ancestor = ancestor.and_then(|pid| self.parents.get(&pid).copied());
            match ancestor {
                Some(pid) if pid != root && self.runs_pnpm(pid) => return true,
                Some(pid) if pid != root => {}
                _ => return false,
            }
        }
        false
    }
}

/// The pid, the parent's pid and the command of one line of a listing. The
/// command is the rest of the line, since a path may hold spaces.
fn split_listing_line(line: &str) -> Option<(&str, &str, &str)> {
    let (pid, rest) = line.trim_start().split_once(char::is_whitespace)?;
    let rest = rest.trim_start();
    let (parent, command) = rest
        .split_once(char::is_whitespace)
        .unwrap_or((rest, ""));
    Some((pid, parent, command.trim()))
}

/// Whether `command`, the `comm` column of a listing, is the pnpm CLI under
/// one of the names it is installed as. A pnpm under another name is walked
/// through, and its script gets the signal from both. macOS lists the executable's path
/// and Linux its file name.
fn names_pnpm(command: &str) -> bool {
    let name = command
        .rsplit('/')
        .next()
        .unwrap_or(command);
    ["pnpm", "pnpm-native", "pn", "pnpx", "pnx"].contains(&name)
}

/// How long `ps` gets before [`process_listing`] gives up on it.
///
/// The listing is the only way cancellation reaches a descendant of a
/// child that shares pnpm's process group, so giving up on it leaves that
/// descendant running. The deadline turns a `ps` that hangs into a
/// reported miss rather than a hang of pnpm's own, and is far longer than
/// any listing takes so a loaded machine never reaches it.
const PROCESS_LISTING_DEADLINE: Duration = Duration::from_secs(10);

/// Run `ps` and read its whole listing. A `ps` that does not answer
/// before [`PROCESS_LISTING_DEADLINE`] is killed and its output
/// discarded, because a partial listing would name the wrong parents.
///
/// `None` says the listing could not be read, which is not the same as a
/// tree with nothing in it: the descendants it would have named are left
/// running, and a trace record says so.
fn process_listing() -> Option<String> {
    let mut command = Command::new("/bin/ps");
    command
        .args(["-A", "-o", "pid=", "-o", "ppid=", "-o", "comm="])
        .stdout(Stdio::piped());
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let (send_listing, listing) = mpsc::channel();
    std::thread::spawn(move || {
        let mut listing = String::new();
        let read = stdout.read_to_string(&mut listing).map(|_| listing);
        let _ = send_listing.send(read);
    });
    let started = Instant::now();
    let exited = exits_before(&mut child, PROCESS_LISTING_DEADLINE);
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
    }
    // Reading the pipe is left to the thread that holds it: whatever else
    // inherited it can keep it open for as long as it lives, after `ps`
    // has exited too.
    let listing = exited
        .then(|| listing.recv_timeout(PROCESS_LISTING_DEADLINE.saturating_sub(started.elapsed())))
        .and_then(Result::ok);
    if listing.is_none() {
        tracing::warn!(
            "the process listing did not arrive, so a process a stopped script started may still be running",
        );
    }
    listing?.ok()
}

/// Poll a child until it exits or `deadline` passes, reporting whether it
/// exited.
fn exits_before(child: &mut crate::process::Child, deadline: Duration) -> bool {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if started.elapsed() >= deadline => return false,
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => return false,
        }
    }
}

#[cfg(test)]
mod tests;
