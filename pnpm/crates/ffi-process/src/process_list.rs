//! Walking the Windows process list.
//!
//! A snapshot is the only way to ask what a process's parent is or what
//! image it runs, which is what tells a `cmd` stuck on its
//! "Terminate batch job (Y/N)?" prompt apart from a script still shutting
//! down.

use std::os::windows::io::{
    AsRawHandle as _,
    FromRawHandle as _,
    OwnedHandle,
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle,
        FILETIME,
        INVALID_HANDLE_VALUE,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot,
            PROCESSENTRY32W,
            Process32FirstW,
            Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{
            GetProcessTimes,
            OpenProcess,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
};

/// The `dwSize` that [`Process32FirstW()`] and [`Process32NextW()`] require of
/// an entry.
#[expect(clippy::cast_possible_truncation, reason = "a Win32 structure is far below 4 GiB")]
const ENTRY_SIZE: u32 = size_of::<PROCESSENTRY32W>() as u32;

/// Whether the process `pid` names runs the image `image`, matched without
/// regard to case.
///
/// `None` when the process list cannot be read.
#[must_use]
pub fn runs_image(pid: u32, image: &str) -> Option<bool> {
    any_process(|entry| entry.th32ProcessID == pid && image_is(&entry.szExeFile, image))
}

/// Whether any process names `pid` as its parent, other than one running
/// `ignoring`.
///
/// `ignoring` is for the console host Windows starts for a console process
/// that has no console to share, which is a child in the list but not one
/// the caller is waiting on. `None` when the process list cannot be read.
///
/// Windows keeps a parent's id in the list after the parent exits and
/// reuses the id, so a process older than the one `pid` names now is an
/// earlier holder's child and is not counted. One whose age cannot be read
/// is counted.
///
/// Creation times are wall-clock times, so a child started after the clock
/// was set back past its parent's start is not counted either.
#[must_use]
pub fn has_children(pid: u32, ignoring: &str) -> Option<bool> {
    let parent_created = creation_time(pid);
    any_process(|entry| {
        is_child(entry, pid, ignoring, |child| predates(creation_time(child), parent_created))
    })
}

/// Whether `entry` is a child of the process `pid` names now, given whether
/// a process `is_older` than that one.
fn is_child(
    entry: &PROCESSENTRY32W,
    pid: u32,
    ignoring: &str,
    is_older: impl FnOnce(u32) -> bool,
) -> bool {
    entry.th32ParentProcessID == pid
        && !image_is(&entry.szExeFile, ignoring)
        && !is_older(entry.th32ProcessID)
}

/// Whether both creation times are known and `created` is the earlier one.
fn predates(created: Option<u64>, parent_created: Option<u64>) -> bool {
    created
        .zip(parent_created)
        .is_some_and(|(created, parent_created)| created < parent_created)
}

/// When the process `pid` names was created, in 100-nanosecond intervals,
/// or `None` when it is gone or refuses the query.
fn creation_time(pid: u32) -> Option<u64> {
    // SAFETY: the access mask and the id are taken by value, and a handle
    // the call returns is this call's to own.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    // SAFETY: the handle is non-null and newly opened, so no other owner
    // exists to close it.
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    let [mut created, mut exited, mut kernel, mut user] =
        [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
    // SAFETY: the handle is open for the call, owned by `process`, and was
    // opened with the query access this needs. The outputs are four
    // distinct, fully initialized stack locals that outlive the call.
    let queried = unsafe {
        GetProcessTimes(
            process.as_raw_handle(),
            &raw mut created,
            &raw mut exited,
            &raw mut kernel,
            &raw mut user,
        )
    };
    (queried != 0).then(|| {
        (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)
    })
}

/// Whether any process in a snapshot `matches`, or `None` when the snapshot
/// cannot be taken or read.
fn any_process(mut matches: impl FnMut(&PROCESSENTRY32W) -> bool) -> Option<bool> {
    let snapshot = Snapshot::take()?;
    // SAFETY: `PROCESSENTRY32W` holds nothing but integers and a character
    // array, so an all-zero value is a valid one to read into.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = ENTRY_SIZE;
    // SAFETY: the snapshot handle is open for the whole walk, owned by the
    // guard, and the pointer is to a fully initialized stack local of
    // exactly the structure the calls write, whose `dwSize` is set as they
    // require, and which outlives them.
    unsafe {
        let mut more = Process32FirstW(snapshot.0, &raw mut entry) != 0;
        while more {
            if matches(&entry) {
                return Some(true);
            }
            more = Process32NextW(snapshot.0, &raw mut entry) != 0;
        }
    }
    Some(false)
}

/// An open process snapshot, closed when dropped.
struct Snapshot(windows_sys::Win32::Foundation::HANDLE);

impl Snapshot {
    fn take() -> Option<Self> {
        // SAFETY: both arguments are taken by value, and a handle the call
        // returns is this call's to own.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        (snapshot != INVALID_HANDLE_VALUE).then_some(Self(snapshot))
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        // SAFETY: `self.0` is the handle the snapshot returned, owned by
        // this guard, and a guard is dropped once, so it closes once.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// Whether a NUL-terminated image name is `name`, ignoring case.
fn image_is(exe_file: &[u16], name: &str) -> bool {
    let length = exe_file
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(exe_file.len());
    String::from_utf16_lossy(&exe_file[..length]).eq_ignore_ascii_case(name)
}

#[cfg(test)]
mod tests;
