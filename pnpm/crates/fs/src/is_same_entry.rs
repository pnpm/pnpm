use std::{
    io,
    path::Path,
};

/// Whether `left` and `right` name the same file.
///
/// A symlink at either path is compared as itself rather than followed, and
/// neither file is opened for reading, so an unreadable file or a FIFO is
/// identified without failing or blocking.
#[cfg(unix)]
pub fn is_same_entry(left: &Path, right: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt as _;
    let left = std::fs::symlink_metadata(left)?;
    let right = std::fs::symlink_metadata(right)?;
    Ok(left.dev() == right.dev() && left.ino() == right.ino())
}

/// See the Unix variant.
#[cfg(windows)]
pub fn is_same_entry(left: &Path, right: &Path) -> io::Result<bool> {
    let left = pnpm_ffi_fs::entry_information(left)?;
    let right = pnpm_ffi_fs::entry_information(right)?;
    Ok(left.volume_serial == right.volume_serial && left.index == right.index)
}

/// See the Unix variant.
#[cfg(target_os = "wasi")]
pub fn is_same_entry(left: &Path, right: &Path) -> io::Result<bool> {
    Ok(crate::wasi_fs::path_identity(left)? == crate::wasi_fs::path_identity(right)?)
}
