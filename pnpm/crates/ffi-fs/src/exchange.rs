//! Atomic exchanges and exclusive renames.

use std::{
    io,
    path::Path,
};

/// Swap the entries at `first` and `second` in one step, so that neither
/// path is ever absent and each names one of the two trees throughout.
///
/// Fails with [`io::ErrorKind::Unsupported`] on a platform, kernel, or
/// filesystem without the operation, which is the signal for a caller to
/// fall back to a pair of ordinary renames.
pub fn exchange_dirents(first: &Path, second: &Path) -> io::Result<()> {
    platform::exchange(first, second)
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
pub use platform::rename_at_exclusive;

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
mod platform {
    use std::{
        ffi::{
            CStr,
            CString,
            OsStr,
        },
        fs::File,
        io,
        os::{
            fd::AsRawFd as _,
            unix::ffi::OsStrExt as _,
        },
        path::Path,
    };

    pub(super) fn exchange(first: &Path, second: &Path) -> io::Result<()> {
        let first = path_name(first)?;
        let second = path_name(second)?;
        rename(&first, &second, Operation::Exchange)
    }

    /// Rename a child of `parent` only if the destination does not exist.
    pub fn rename_at_exclusive(parent: &File, from: &OsStr, to: &OsStr) -> io::Result<()> {
        use crate::dir_handle::entry_name;

        rename(&entry_name(from)?, &entry_name(to)?, Operation::Create(parent))
    }

    #[derive(Clone, Copy)]
    enum Operation<'a> {
        Exchange,
        Create(&'a File),
    }

    fn rename(first: &CStr, second: &CStr, operation: Operation<'_>) -> io::Result<()> {
        if rename_with_flags(first, second, operation) == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        // A kernel or filesystem without the operation reports it as an
        // invalid argument or an unsupported flag, neither of which a
        // well-formed request can otherwise produce here.
        match error.raw_os_error() {
            Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP) => {
                Err(io::Error::new(io::ErrorKind::Unsupported, error))
            }
            _ => Err(error),
        }
    }

    /// The raw syscall rather than the `renameat2` wrapper, which not every
    /// C library this is built against exports.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn rename_with_flags(first: &CStr, second: &CStr, operation: Operation<'_>) -> libc::c_long {
        let (directory, flags) = match operation {
            Operation::Exchange => (libc::AT_FDCWD, libc::RENAME_EXCHANGE),
            Operation::Create(parent) => (parent.as_raw_fd(), libc::RENAME_NOREPLACE),
        };
        // SAFETY: both strings are NUL-terminated and borrowed for the call.
        // SYS_renameat2 takes two directory descriptor and path pairs and a
        // flag word. Each descriptor is AT_FDCWD or kept open by the borrowed
        // parent. The kernel reads both paths and retains neither pointer.
        unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                directory,
                first.as_ptr(),
                directory,
                second.as_ptr(),
                flags,
            )
        }
    }

    #[cfg(target_os = "macos")]
    fn rename_with_flags(first: &CStr, second: &CStr, operation: Operation<'_>) -> libc::c_int {
        let (directory, flags) = match operation {
            Operation::Exchange => (libc::AT_FDCWD, libc::RENAME_SWAP),
            Operation::Create(parent) => (parent.as_raw_fd(), libc::RENAME_EXCL),
        };
        // SAFETY: both paths are NUL-terminated and live through the call.
        // Each descriptor is AT_FDCWD or kept open by the borrowed parent.
        // renameatx_np takes the flags by value and retains neither pointer.
        unsafe { libc::renameatx_np(directory, first.as_ptr(), directory, second.as_ptr(), flags) }
    }

    fn path_name(path: &Path) -> io::Result<CString> {
        CString::new(path.as_os_str().as_bytes())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
mod platform {
    use std::{
        io,
        path::Path,
    };

    pub(super) fn exchange(_first: &Path, _second: &Path) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}
