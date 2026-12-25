//! Per-capability dependency-injection traits and the production
//! [`Host`] provider, following the convention in
//! `pnpm/CODE_STYLE_GUIDE.md`.

use crate::remove_dirent;
use std::{
    fs,
    io,
    path::Path,
};

/// Move a filesystem entry from `src` to `dst`, as [`fs::rename`].
///
/// The seam exists for [`fn@crate::rename_even_across_devices`], whose
/// fallback runs only when the kernel reports the two paths as being
/// on different filesystems, a condition no test can stage portably
/// on a single volume.
pub trait FsRename {
    fn rename(src: &Path, dst: &Path) -> io::Result<()>;
}

/// Remove a filesystem entry, as [`fn@crate::remove_dirent`].
///
/// The seam exists for [`fn@crate::rename_even_across_devices`], whose
/// contract turns on what happens when this fails after the move is
/// already committed, a state the real filesystem only reaches
/// through platform-specific permission tricks.
pub trait FsRemoveDirent {
    fn remove_dirent(path: &Path) -> io::Result<()>;
}

/// Remove a directory tree, as [`fs::remove_dir_all`].
///
/// The seam exists for [`crate::DirLock`], whose release has to finish a
/// removal that emptied the directory and then failed on the directory
/// itself, which a temp dir on a healthy disk never does.
pub trait FsRemoveDirAll {
    fn remove_dir_all(path: &Path) -> io::Result<()>;
}

/// Create a file that must not exist yet, as [`fs::File::create_new`].
///
/// The seam exists for [`crate::DirLock`], which gives back a lock whose
/// records cannot be written. Permission bits do not stage that for root.
pub trait FsCreateNew {
    fn create_new(path: &Path) -> io::Result<fs::File>;
}

/// Clone a filesystem entry using copy-on-write, as [`reflink_copy::reflink`].
/// The destination must not exist. Restricted containers may deny cloning
/// while allowing ordinary copies, including pnpm/pnpm#14722.
pub trait FsReflink {
    fn reflink(source: &Path, target: &Path) -> io::Result<()>;
}

/// Create a hard link from `source` to `target`, as [`fs::hard_link`].
///
/// The seam exists so tests can hand callers the errors only some
/// filesystems return (`EPERM` from a FUSE mount that has no
/// hardlinks, `EXDEV` from a target on another mount) which a temp
/// dir on a single volume cannot reproduce.
pub trait FsHardLink {
    fn hard_link(source: &Path, target: &Path) -> io::Result<()>;
}

/// Copy the contents of an open `source` into an open `target`, as
/// [`io::copy`].
///
/// The seam exists so tests can fail the copy tier, which every import
/// ladder ends at and which a temp dir on a healthy disk never fails. It
/// sits below [`fn@crate::copy_file_exclusive_with`], so a failure
/// injected here still runs through the exclusive creation of the target
/// and the removal of the partial file.
pub trait FsCopyContents {
    fn copy_contents(source: &mut fs::File, target: &mut fs::File) -> io::Result<u64>;
}

pub struct Host;

impl FsReflink for Host {
    fn reflink(source: &Path, target: &Path) -> io::Result<()> {
        reflink_copy::reflink(source, target)
    }
}

impl FsHardLink for Host {
    fn hard_link(source: &Path, target: &Path) -> io::Result<()> {
        fs::hard_link(source, target)
    }
}

impl FsCopyContents for Host {
    fn copy_contents(source: &mut fs::File, target: &mut fs::File) -> io::Result<u64> {
        io::copy(source, target)
    }
}

impl FsRename for Host {
    fn rename(src: &Path, dst: &Path) -> io::Result<()> {
        fs::rename(src, dst)
    }
}

impl FsCreateNew for Host {
    fn create_new(path: &Path) -> io::Result<fs::File> {
        fs::File::create_new(path)
    }
}

impl FsRemoveDirAll for Host {
    fn remove_dir_all(path: &Path) -> io::Result<()> {
        fs::remove_dir_all(path)
    }
}

impl FsRemoveDirent for Host {
    fn remove_dirent(path: &Path) -> io::Result<()> {
        remove_dirent(path)
    }
}
