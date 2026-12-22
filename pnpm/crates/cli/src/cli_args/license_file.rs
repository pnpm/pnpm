use std::{
    io::Read,
    path::Path,
};

pub(crate) const MAX_LICENSE_FILE_SIZE: usize = 1024 * 1024;

#[cfg(not(target_os = "wasi"))]
pub(crate) fn open_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(path)
}

#[cfg(target_os = "wasi")]
pub(crate) fn open_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    pnpm_fs::open_file_without_following(path)
}

/// The license file's contents, or `None` when the path is not a regular
/// file, exceeds `max_bytes`, or cannot be read. A symlink is not followed
/// and a FIFO does not block on open.
pub(crate) fn read_license_file_bounded(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    let file = open_no_follow(path).ok()?;
    let metadata = file
        .metadata()
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    let len = usize::try_from(metadata.len())
        .ok()
        .filter(|len| *len <= max_bytes)?;
    let mut contents = Vec::with_capacity(len);
    file.take((max_bytes + 1) as u64)
        .read_to_end(&mut contents)
        .ok()?;
    (contents.len() <= max_bytes).then_some(contents)
}
