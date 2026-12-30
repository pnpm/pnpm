use std::path::Path;

#[cfg(all(unix, not(target_os = "wasi")))]
const NO_FOLLOW_FLAGS: i32 = libc::O_NOFOLLOW | libc::O_NONBLOCK;

#[cfg(windows)]
const NO_FOLLOW_FLAGS: u32 = windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

/// Open `path` for reading without following a symbolic link at its final
/// component and without blocking on a FIFO.
#[cfg(not(target_os = "wasi"))]
pub(crate) async fn open_no_follow_async(path: &Path) -> std::io::Result<tokio::fs::File> {
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(NO_FOLLOW_FLAGS);
    #[cfg(windows)]
    options.custom_flags(NO_FOLLOW_FLAGS);
    options.open(path).await
}

#[cfg(target_os = "wasi")]
pub(crate) async fn open_no_follow_async(path: &Path) -> std::io::Result<tokio::fs::File> {
    let file = pnpm_fs::open_file_without_following(path)?;
    Ok(tokio::fs::File::from_std(file))
}

#[cfg(not(target_os = "wasi"))]
pub(crate) fn open_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(NO_FOLLOW_FLAGS);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(NO_FOLLOW_FLAGS);
    }
    options.open(path)
}

#[cfg(target_os = "wasi")]
pub(crate) fn open_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    pnpm_fs::open_file_without_following(path)
}
