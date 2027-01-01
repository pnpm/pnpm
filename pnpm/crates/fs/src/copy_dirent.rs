use std::{
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// Copy whatever occupies `src` to `dst` without following links: a
/// symlink is recreated pointing at the same target, a directory is
/// created with the source's permissions and its contents copied
/// recursively, and a regular file is copied byte for byte.
///
/// Recreating links instead of following them is what makes the copy
/// usable on trees that point into the store or the virtual store: a
/// `node_modules/` is mostly symlinks, and following one would turn a
/// link into a second copy of the package it names.
///
/// Anything else (a fifo, a socket, a device node) is refused rather
/// than copied. None of them carry package content, and opening a fifo
/// to read it blocks until someone writes, which would hang the caller
/// for good.
pub fn copy_dirent(src: &Path, dst: &Path) -> io::Result<()> {
    Destination::in_place(dst).copy_entry(src, dst, &fs::symlink_metadata(src)?)
}

/// [`copy_dirent`] to `staged`, for a caller that then renames the copy to
/// `published`.
///
/// A junction holds an absolute path, so a relative link that Windows
/// recreates as one has to resolve from where the copy ends up.
pub fn copy_dirent_staged(src: &Path, staged: &Path, published: &Path) -> io::Result<()> {
    Destination { published, ..Destination::in_place(staged) }.copy_entry(
        src,
        staged,
        &fs::symlink_metadata(src)?,
    )
}

/// Copy every entry of the directory `src` into the existing directory
/// `dst`, each with [`copy_dirent`]'s treatment.
pub fn copy_dir_contents(src: &Path, dst: &Path) -> io::Result<()> {
    Destination::in_place(dst).copy_dir_contents(src, dst)
}

/// Creates a directory link, with the parameters of
/// [`crate::symlink_dir_with_contents`].
type LinkDir = fn(&Path, &Path, &Path) -> io::Result<()>;

/// The root of a copy: where it is written, and the path it is used from.
struct Destination<'a> {
    written: &'a Path,
    published: &'a Path,
    link_dir: LinkDir,
}

impl<'a> Destination<'a> {
    fn in_place(dst: &'a Path) -> Self {
        Self { written: dst, published: dst, link_dir: crate::symlink_dir_with_contents }
    }

    fn copy_dir_contents(&self, src: &Path, dst: &Path) -> io::Result<()> {
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            self.copy_entry(&entry.path(), &dst.join(entry.file_name()), &entry.metadata()?)?;
        }
        Ok(())
    }

    fn copy_entry(&self, src: &Path, dst: &Path, metadata: &fs::Metadata) -> io::Result<()> {
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            return self.copy_symlink(src, dst, file_type);
        }
        if !file_type.is_dir() {
            return copy_regular_file(src, dst, file_type);
        }
        fs::create_dir_all(dst)?;
        self.copy_dir_contents(src, dst)?;
        // After the contents, so a source directory the owner cannot
        // write to is still populated before it turns read-only.
        #[cfg(not(target_os = "wasi"))]
        return crate::CopyPermissions::of_metadata(metadata).apply_to_path(dst);
        #[cfg(target_os = "wasi")]
        return crate::copy_permissions(src)?.apply_to_path(dst);
    }

    /// Recreate `src`'s link at `dst`. Windows types its links at creation
    /// time, so a directory link has to be recreated as one; the target is
    /// not read either way, so a dangling link survives the copy as a
    /// dangling link.
    fn copy_symlink(&self, src: &Path, dst: &Path, file_type: fs::FileType) -> io::Result<()> {
        let contents = fs::read_link(src)?;
        #[cfg(windows)]
        let is_dir = std::os::windows::fs::FileTypeExt::is_symlink_dir(&file_type);
        #[cfg(not(windows))]
        let is_dir = {
            let _ = file_type;
            false
        };
        if is_dir {
            (self.link_dir)(&self.resolve_link(dst, &contents), &contents, dst)
        } else {
            create_symlink(&contents, dst)
        }
    }

    /// The path that `contents` names once the link written at `dst` is used
    /// from its published location.
    fn resolve_link(&self, dst: &Path, contents: &Path) -> PathBuf {
        let relative = dst.strip_prefix(self.written).expect("the copy stays under its root");
        let link = self.published.join(relative);
        let parent = link.parent().unwrap_or_else(|| Path::new(""));
        crate::lexical_normalize(&parent.join(contents))
    }
}

fn copy_regular_file(src: &Path, dst: &Path, file_type: fs::FileType) -> io::Result<()> {
    if !file_type.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("cannot copy {}: it is neither a file, a directory, nor a link", src.display()),
        ));
    }
    #[cfg(not(target_os = "wasi"))]
    {
        fs::copy(src, dst).map(drop)
    }
    #[cfg(target_os = "wasi")]
    {
        crate::copy_file_atomic(src, dst)
    }
}

/// Create a symlink at `dst` holding `target`. On Windows it is a file
/// symlink; [`crate::symlink_dir_with_contents`] creates a directory link.
pub fn create_symlink(target: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(
            crate::to_native_separators(target),
            crate::to_native_separators(dst),
        )
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, dst)
    }
    #[cfg(target_os = "wasi")]
    {
        crate::wasi_fs::symlink(target, dst)
    }
}

#[cfg(test)]
mod tests;
