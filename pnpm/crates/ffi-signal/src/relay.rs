//! Sending a signal to a child or to a child's process group.

use std::os::fd::{
    AsRawFd,
    BorrowedFd,
};

/// What a signal is aimed at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// One process, by its id.
    Process(u32),
    /// Every process in the group a child leads, by that child's id.
    Group(u32),
}

/// Send `signal` to `target`.
///
/// Best-effort: a target that exited concurrently is not an error for any
/// caller, because there is nothing left to signal.
///
/// Async-signal-safe, which is what separates it from
/// [`try_signal_target`]: it builds no value, so a signal handler can run
/// it.
pub fn signal_target(target: Target, signal: i32) {
    let Some(target) = raw_target(target) else { return };
    send(target, signal);
}

/// Send `signal` to `target`, reporting what came of it.
///
/// [`signal_target`] for a caller with nothing to do with the outcome. A
/// caller that logs or surfaces it takes this one, which reads the failure
/// where the call left it rather than leaving the caller to find it.
///
/// A target that exited concurrently fails with `ESRCH`, which is not a
/// problem for any caller: there is nothing left to signal.
pub fn try_signal_target(target: Target, signal: i32) -> std::io::Result<()> {
    let Some(target) = raw_target(target) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the target's id is not one this platform can signal",
        ));
    };
    if send(target, signal) { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Send `signal` to the already-converted `target`, reporting whether the
/// kernel took it.
///
/// The one place the call is written, so a caller reading the failure
/// through `std::io::Error::last_os_error` sees this call's own: nothing
/// runs between the two.
fn send(target: libc::pid_t, signal: i32) -> bool {
    // SAFETY: `kill` takes both arguments by value and writes no memory. A
    // target that no longer exists is reported with `ESRCH` rather than
    // reaching an unrelated process, because the caller passes the id of a
    // child it has not yet reaped, whose id the kernel therefore cannot
    // have reused.
    unsafe { libc::kill(target, signal) == 0 }
}

/// Whether `target` still exists.
///
/// A target the caller may not signal exists all the same: the kernel
/// reports `EPERM` for it rather than `ESRCH`, and reading that as absent
/// would make a probe answer "gone" for a process that is running.
///
/// Async-signal-safe.
#[must_use]
pub fn target_exists(target: Target) -> bool {
    let Some(target) = raw_target(target) else { return false };
    // SAFETY: `kill` with signal `0` only probes for the target's
    // existence, delivering nothing. It takes both arguments by value and
    // writes no memory.
    unsafe {
        libc::kill(target, 0) == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}

/// Whether the group led by `leader` still holds a process that has not
/// exited.
///
/// Children of this process that have exited are reaped first, so a zombie
/// pnpm itself could reap does not keep the group looking alive. A zombie
/// another process adopted does, since only its parent can reap it.
///
/// Async-signal-safe.
#[must_use]
pub fn group_has_members(leader: u32) -> bool {
    let Some(group) = raw_target(Target::Group(leader)) else { return false };
    // SAFETY: `waitpid` with `WNOHANG` never blocks, and a null status
    // pointer is the documented way to discard the exit status. `kill` with
    // signal `0` only probes for the target's existence. Both take their
    // arguments by value and write no memory.
    unsafe {
        while libc::waitpid(group, std::ptr::null_mut(), libc::WNOHANG) > 0 {}
        libc::kill(group, 0) == 0
            || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }
}

/// Wait for the child `pid` names to exit, and reap it.
///
/// Reports whether it was reaped. Only a child of the calling process can
/// be: anything else reads as not reaped.
#[must_use]
pub fn reap(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else { return false };
    // SAFETY: a null status pointer is the documented way to discard the
    // exit status, and the other two arguments are taken by value. The call
    // writes no memory.
    unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) == pid }
}

/// The process group `pid` belongs to, or `None` once no such process
/// exists.
#[must_use]
pub fn process_group_of(pid: u32) -> Option<i32> {
    let pid = i32::try_from(pid).ok()?;
    // SAFETY: `getpgid` takes the id by value and writes no memory. It
    // reports `-1` rather than a group for a process that does not exist.
    let group = unsafe { libc::getpgid(pid) };
    (group >= 0).then_some(group)
}

/// Whether this process's group is the foreground group of its controlling
/// terminal: the group a `Ctrl+C` there interrupts as a whole.
///
/// Async-signal-safe: `open`, `tcgetpgrp`, `getpgrp` and `close` all are.
#[must_use]
pub fn holds_the_terminal() -> bool {
    let Some(terminal) = ControllingTerminal::open() else { return false };
    // SAFETY: `terminal.0` is the descriptor the open returned and is still
    // open, since only the guard's drop closes it. `tcgetpgrp` and
    // `getpgrp` write no memory and take their arguments by value.
    unsafe { libc::tcgetpgrp(terminal.0) == libc::getpgrp() }
}

/// Whether `stream` is this process's controlling terminal, the one
/// terminal whose reads stop a process outside its foreground group.
#[must_use]
pub fn is_controlling_terminal(stream: BorrowedFd<'_>) -> bool {
    // SAFETY: the descriptor is borrowed, so it is open for the call.
    // `tcgetpgrp` takes it by value and writes no memory. It reports `-1`
    // for anything but the caller's controlling terminal.
    let has_foreground_group = unsafe { libc::tcgetpgrp(stream.as_raw_fd()) >= 0 };
    has_foreground_group && !is_pseudo_terminal_master(stream)
}

/// Linux and macOS answer `tcgetpgrp` for the master side of a
/// pseudo-terminal, whoever controls its slave side.
#[cfg(target_os = "linux")]
fn is_pseudo_terminal_master(stream: BorrowedFd<'_>) -> bool {
    let mut slave_name = [0; 64];
    // SAFETY: the descriptor is borrowed, so it is open for the call, and
    // `ptsname_r` writes at most the given length into the local buffer.
    // It succeeds only for a master.
    unsafe { libc::ptsname_r(stream.as_raw_fd(), slave_name.as_mut_ptr(), slave_name.len()) == 0 }
}

#[cfg(target_vendor = "apple")]
fn is_pseudo_terminal_master(stream: BorrowedFd<'_>) -> bool {
    /// `TIOCPTYGNAME` of `<sys/ttycom.h>`, which the `libc` crate does not
    /// define: `_IOC(IOC_OUT, 't', 83, 128)`.
    const SLAVE_NAME_REQUEST: libc::c_ulong = 0x4080_7453;
    let mut slave_name = [0_u8; 128];
    // SAFETY: the descriptor is borrowed, so it is open for the call. The
    // request writes at most the 128 bytes its number encodes, which is the
    // size of the local buffer. It succeeds only for a master.
    unsafe { libc::ioctl(stream.as_raw_fd(), SLAVE_NAME_REQUEST, slave_name.as_mut_ptr()) == 0 }
}

#[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
fn is_pseudo_terminal_master(_: BorrowedFd<'_>) -> bool {
    false
}

/// Whether this process has a controlling terminal.
///
/// Without one, only `kill` can signal pnpm, and nothing signals its
/// children but pnpm.
///
/// Async-signal-safe.
#[must_use]
pub fn has_controlling_terminal() -> bool {
    ControllingTerminal::open().is_some()
}

/// An open descriptor on `/dev/tty`, closed when dropped.
///
/// Opening it succeeds only for a process that has a controlling terminal,
/// which is what both queries above rest on.
struct ControllingTerminal(libc::c_int);

impl ControllingTerminal {
    fn open() -> Option<Self> {
        // SAFETY: the path is a NUL-terminated literal borrowed for the
        // call. The flags create nothing, so `open` reads no variadic mode
        // argument and none is passed.
        let descriptor = unsafe {
            libc::open(c"/dev/tty".as_ptr(), libc::O_RDONLY | libc::O_NOCTTY | libc::O_CLOEXEC)
        };
        (descriptor >= 0).then_some(Self(descriptor))
    }
}

impl Drop for ControllingTerminal {
    fn drop(&mut self) {
        // SAFETY: `self.0` is the descriptor the open returned, owned by
        // this guard, and a guard is dropped once, so the descriptor is
        // closed exactly once.
        unsafe {
            libc::close(self.0);
        }
    }
}

fn raw_target(target: Target) -> Option<libc::pid_t> {
    match target {
        Target::Process(pid) => i32::try_from(pid).ok(),
        Target::Group(leader) => i32::try_from(leader).ok().map(|leader| -leader),
    }
}

#[cfg(test)]
mod tests;
