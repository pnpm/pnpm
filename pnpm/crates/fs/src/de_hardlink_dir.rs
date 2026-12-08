use std::{
    fs,
    io,
    path::Path,
};

/// Make shared regular files writable and private without following child symlinks.
pub fn de_hardlink_dir(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_dir() {
            de_hardlink_dir(&path)?;
        } else if metadata.file_type().is_file() {
            de_hardlink_file(&path, &metadata)?;
        }
    }
    Ok(())
}

fn de_hardlink_file(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    if !crate::is_hardlinked(path, metadata) {
        return Ok(());
    }
    let permissions = crate::copy_permissions(path)?;
    #[cfg(all(unix, not(target_os = "wasi")))]
    let permissions = crate::CopyPermissions::from_mode(permissions.mode() | 0o200);
    #[cfg(target_os = "wasi")]
    let permissions = crate::CopyPermissions::from_mode(permissions.mode() | 0o200);
    crate::copy_file_atomic_with_permissions(path, path, &permissions)
}
