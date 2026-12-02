use std::{
    fs,
    io,
    path::Path,
    sync::atomic::{
        AtomicU64,
        Ordering,
    },
};

/// Publish `src` at `dest` without pulling an executable out from under a
/// concurrent process. A hard link avoids copying on the common same-filesystem
/// path; an atomic rename publishes either form only after it is complete.
pub fn replace_executable(src: &Path, dest: &Path) -> std::io::Result<()> {
    if same_file::is_same_file(src, dest).unwrap_or(false) {
        return Ok(());
    }
    // `fs::hard_link` links a symlink itself, not its target. A `src` reached
    // through a relative symlink, such as Homebrew's `bin/pnpm`, would dangle
    // at `dest`.
    let src = &dunce::canonicalize(src)?;
    let staged = staging_path(dest);
    let publish = || {
        // A hard link shares the source's inode, so it is only usable
        // when the source already carries the executable bits, a chmod
        // through the link would mutate the source (the running
        // executable, or a store entry, possibly in a read-only store).
        // A non-executable source is copied instead, and only the fresh
        // copy gets its mode set.
        #[cfg(unix)]
        let src_is_executable = {
            use std::os::unix::fs::PermissionsExt as _;
            fs::metadata(src).is_ok_and(|metadata| metadata.permissions().mode() & 0o111 == 0o111)
        };
        #[cfg(not(unix))]
        let src_is_executable = true;
        if !(src_is_executable && fs::hard_link(src, &staged).is_ok()) {
            let mut source = fs::File::open(src)?;
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staged)?;
            io::copy(&mut source, &mut output)?;
            pnpm_fs::sync_file(&output)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
            }
        }
        swap_into_place(&staged, dest)
    };
    publish()
        .inspect_err(|_| {
            let _ = fs::remove_file(&staged);
        })
}

/// [`replace_executable`] without the copy. Where `src` cannot be hard linked,
/// the error of the link is returned and `dest` is left as it was.
pub fn hard_link_executable(src: &Path, dest: &Path) -> io::Result<()> {
    if same_file::is_same_file(src, dest).unwrap_or(false) {
        return Ok(());
    }
    let src = &dunce::canonicalize(src)?;
    let staged = staging_path(dest);
    fs::hard_link(src, &staged)?;
    swap_into_place(&staged, dest)
        .inspect_err(|_| {
            let _ = fs::remove_file(&staged);
        })
}

fn staging_path(dest: &Path) -> std::path::PathBuf {
    // Process id alone is not unique enough: bin linking runs on rayon,
    // so two in-process publishes of the same destination must not share
    // a staging path.
    static STAGED_SEQ: AtomicU64 = AtomicU64::new(0);
    let file_name = dest
        .file_name()
        .unwrap_or(dest.as_os_str())
        .to_string_lossy()
        .into_owned();
    dest.with_file_name(format!(
        ".{file_name}.{}.{}.pacquet-tmp",
        pnpm_fs::process_id(),
        STAGED_SEQ.fetch_add(1, Ordering::Relaxed),
    ))
}

fn swap_into_place(staged: &Path, dest: &Path) -> std::io::Result<()> {
    const ATTEMPTS: usize = 10;
    const BACKOFF: std::time::Duration = std::time::Duration::from_millis(25);

    for attempt in 1..ATTEMPTS {
        match fs::rename(staged, dest) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(error),
            Err(_) => std::thread::sleep(BACKOFF * u32::try_from(attempt).unwrap_or(1)),
        }
    }
    fs::rename(staged, dest)
}

#[cfg(all(test, unix))]
mod tests;

#[cfg(target_os = "wasi")]
pub fn replace_script(contents: &[u8], destination: &Path) -> io::Result<()> {
    let staged = staging_path(destination);
    let publish = || {
        use std::io::Write;
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)?;
        output.write_all(contents)?;
        pnpm_fs::file_mode::make_file_executable(&output)?;
        pnpm_fs::sync_file(&output)?;
        drop(output);
        swap_into_place(&staged, destination)
    };
    publish()
        .inspect_err(|_| {
            let _ = fs::remove_file(&staged);
        })
}
