use std::{
    borrow::Cow,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// Point every absolute link in `directory` that leads into `source` at the
/// same path in `target`. Relative links are left alone.
pub(crate) fn rewrite_links(directory: &Path, source: &Path, target: &Path) -> io::Result<()> {
    let source = without_verbatim_prefix(source);
    for entry in walkdir::WalkDir::new(directory).follow_links(false) {
        let entry = entry.map_err(io::Error::from)?;
        if !entry.file_type().is_symlink() {
            continue;
        }
        let destination = pnpm_fs::read_symlink_dir(entry.path())?;
        let destination = without_verbatim_prefix(&destination);
        let Ok(relative) = destination.strip_prefix(&source) else {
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

/// `path` without the verbatim prefix that reading a junction on Windows
/// leaves on a long target. `dunce::simplified` keeps the prefix there, because
/// its result has to be usable as a path. This one is only for comparing.
fn without_verbatim_prefix(path: &Path) -> Cow<'_, Path> {
    let Some(rest) = path
        .to_str()
        .and_then(|path| path.strip_prefix(r"\\?\"))
    else {
        return Cow::Borrowed(path);
    };
    if let Some(share) = rest.strip_prefix(r"UNC\") {
        return Cow::Owned(PathBuf::from(format!(r"\\{share}")));
    }
    let is_disk = rest.as_bytes().get(1) == Some(&b':');
    Cow::Borrowed(if is_disk { Path::new(rest) } else { path })
}

#[cfg(test)]
mod tests;
