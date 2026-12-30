#[cfg(target_os = "macos")]
use std::{
    ffi::{
        CStr,
        CString,
    },
    os::unix::ffi::OsStrExt as _,
    path::Path,
};
use std::{
    fs::File,
    io,
    os::fd::AsRawFd as _,
    ptr,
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

/// Whether the file has a POSIX access ACL beyond its mode bits.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn has_file_access_acl(file: &File) -> io::Result<bool> {
    let name = c"system.posix_acl_access";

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

/// Whether the file has an extended security descriptor, including inherited ACLs.
#[cfg(target_os = "macos")]
pub fn has_file_access_acl(file: &File) -> io::Result<bool> {
    let mut attributes = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_EXTENDED_SECURITY,
        volattr: 0,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let mut size = 0u32;
    // SAFETY: the file keeps the descriptor open. The initialized attribute list
    // and the writable size word are live and disjoint for the call. The kernel
    // writes at most the supplied buffer size and retains neither pointer.
    let result = unsafe {
        libc::fgetattrlist(
            file.as_raw_fd(),
            (&raw mut attributes).cast(),
            (&raw mut size).cast(),
            size_of_val(&size),
            libc::FSOPT_REPORT_FULLSIZE,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    // Without an ACL the reply contains just the size word and an empty reference.
    Ok(size as usize > size_of::<u32>() + size_of::<libc::attrreference_t>())
}
