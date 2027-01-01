use std::{
    io,
    path::Path,
};

/// Point every absolute link in `directory` that leads into `source` at the
/// same path in `target`. Relative links are left alone.
pub(crate) fn rewrite_links(directory: &Path, source: &Path, target: &Path) -> io::Result<()> {
    let source = without_verbatim_disk(source);
    for entry in walkdir::WalkDir::new(directory).follow_links(false) {
        let entry = entry.map_err(io::Error::from)?;
        if !entry.file_type().is_symlink() {
            continue;
        }
        let destination = pnpm_fs::read_symlink_dir(entry.path())?;
        let Ok(relative) = without_verbatim_disk(&destination).strip_prefix(source) else {
            continue;
        };
        let replacement = target.join(relative);
        #[cfg(windows)]
        let is_directory = {
            use walkdir::os::windows::FileTypeExt;
            entry.file_type().is_symlink_dir()
        };
        #[cfg(not(windows))]
        let is_directory = false;
        pnpm_fs::remove_dirent(entry.path())?;
        if is_directory {
            pnpm_fs::symlink_dir_with_contents(&replacement, &replacement, entry.path())?;
        } else {
            pnpm_fs::create_symlink(&replacement, entry.path())?;
        }
    }
    Ok(())
}

/// `path` without the `\\?\` in front of its drive letter, which a junction's
/// target reads back with on Windows. `dunce::simplified` keeps it on a path
/// that is too long for the plain form, which does not matter for comparing.
fn without_verbatim_disk(path: &Path) -> &Path {
    path.to_str()
        .and_then(|path| path.strip_prefix(r"\\?\"))
        .filter(|path| path.as_bytes().get(1) == Some(&b':'))
        .map_or(path, Path::new)
}

#[cfg(test)]
mod tests;
