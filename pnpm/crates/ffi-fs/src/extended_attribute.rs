use std::{
    ffi::CStr,
    io,
    ptr,
};
#[cfg(target_os = "macos")]
use std::{
    ffi::CString,
    os::unix::ffi::OsStrExt as _,
    path::Path,
};

/// Query the presence of an extended attribute, following symbolic links.
#[cfg(target_os = "macos")]
pub fn has_extended_attribute(path: &Path, name: &CStr) -> io::Result<bool> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: both strings are NUL-terminated and live through the call.
    // A null buffer with size zero queries the length without writing data.
    let size = unsafe { libc::getxattr(path.as_ptr(), name.as_ptr(), ptr::null_mut(), 0, 0, 0) };
    if size >= 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ENOATTR) { Ok(false) } else { Err(error) }
}

/// Query an open file without racing a path replacement. A filesystem
/// without extended attribute support has no such attribute.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn has_file_extended_attribute(file: &std::fs::File, name: &CStr) -> io::Result<bool> {
    use std::os::fd::AsRawFd as _;

    // SAFETY: the borrowed file keeps the descriptor open, and the borrowed
    // CStr keeps the name NUL-terminated through the call. A zero buffer size
    // queries the length without writing through the null pointer.
    let size = unsafe { libc::fgetxattr(file.as_raw_fd(), name.as_ptr(), ptr::null_mut(), 0) };
    if size >= 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ENODATA | libc::ENOTSUP) => Ok(false),
        _ => Err(error),
    }
}
