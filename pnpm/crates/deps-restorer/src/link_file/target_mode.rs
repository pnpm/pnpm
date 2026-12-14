//! The mode a file materialized into `node_modules` carries.

use pnpm_fs::StoreFile;
#[cfg(unix)]
use std::fs;
use std::{
    io,
    path::Path,
};

/// The permissions the copy tier gives a copy of `source_file`: the
/// store-entry mode for a store entry, or the source's own permissions.
pub(super) fn desired_permissions(source_file: &Path) -> io::Result<pnpm_fs::CopyPermissions> {
    #[cfg(any(unix, target_os = "wasi"))]
    if let Some(mode) = desired_mode(source_file) {
        return Ok(pnpm_fs::CopyPermissions::from_mode(mode.mode()));
    }
    pnpm_fs::copy_permissions(source_file)
}

/// The mode the materialized file should carry: what a fresh store
/// write under the current process umask would give this CAS entry
/// (pnpm/pnpm#3807).
///
/// `None` for a file of a local-directory dependency, which keeps the
/// mode its project gives it (see [`pnpm_fs::file_mode::is_cas_file_path`]).
#[cfg(any(unix, target_os = "wasi"))]
fn desired_mode(source_file: &Path) -> Option<pnpm_fs::FileMode> {
    pnpm_fs::file_mode::is_cas_file_path(source_file)
        .then(|| {
            pnpm_fs::file_mode::store_entry_mode(
                pnpm_fs::file_mode::cas_path_is_executable(source_file),
                pnpm_fs::file_mode::current_umask(),
            )
        })
}

/// Whether `source`'s on-disk mode is linkable where [`desired_mode`] is
/// wanted (see [`pnpm_fs::file_mode::store_inode_mode_is_linkable`]). A
/// mode that is not cannot be fixed on a store inode, so the hardlink tiers
/// copy instead; a reflink that copied the same mode onto the target is
/// aligned instead.
///
/// Uses the mode the install already read for this file and reads it from
/// disk only when there is none (see [`StoreFile::mode_or_read`]).
///
/// Another process changing a store entry's mode during an install (a
/// `chmod` of the store, a backup restore, a concurrent install linking
/// bins) is a usage error this does not guard against. No stat closes that
/// window: the mode can change between a stat and the `linkat`, and after
/// the link the change reaches `node_modules` through the shared inode.
#[cfg(any(unix, target_os = "wasi"))]
pub(super) fn source_has_desired_mode(source: &StoreFile) -> io::Result<bool> {
    let Some(desired) = desired_mode(&source.path) else { return Ok(true) };
    let mode = source.mode_or_read(source_mode)?;
    Ok(pnpm_fs::file_mode::store_inode_mode_is_linkable(mode, desired))
}

/// The mode the store entry at `source_file` carries right now. WASI reports
/// it through the host rather than through metadata.
#[cfg(unix)]
fn source_mode(source_file: &Path) -> io::Result<pnpm_fs::FileMode> {
    Ok(pnpm_fs::FileMode::from_permissions(&fs::metadata(source_file)?.permissions()))
}

#[cfg(target_os = "wasi")]
fn source_mode(source_file: &Path) -> io::Result<pnpm_fs::FileMode> {
    Ok(pnpm_fs::FileMode::from_mode(pnpm_fs::copy_permissions(source_file)?.mode()))
}

/// Align a materialized `target_link` with the mode a fresh store write
/// under the current umask would give `source_file`. A reflink carries the
/// source's mode onto the target (`clonefile` copies its attributes and the
/// reflink tier sets them explicitly) so an entry the store wrote under a
/// wider umask keeps that wider mode in `node_modules` until it is aligned
/// here (pnpm/pnpm#3807).
#[cfg(any(unix, target_os = "wasi"))]
pub(super) fn align_target_mode(source_file: &Path, target_link: &Path) -> io::Result<()> {
    match desired_mode(source_file) {
        Some(mode) => pnpm_fs::file_mode::set_path_permissions(target_link, mode),
        None => Ok(()),
    }
}

/// [`align_target_mode`] for a target that a reflink of `source` just
/// created. The reflink gave the target the source's mode, so the target
/// is left alone when this install already read that mode as the desired
/// one. Skipping the check saves an `open`, `fstat`, and `close` per file.
#[cfg(any(unix, target_os = "wasi"))]
pub(super) fn align_reflinked_target_mode(
    source: &StoreFile,
    target_link: &Path,
) -> io::Result<()> {
    let Some(desired) = desired_mode(&source.path) else { return Ok(()) };
    if source.mode() == Some(desired) {
        return Ok(());
    }
    pnpm_fs::file_mode::set_path_permissions(target_link, desired)
}

#[cfg(not(any(unix, target_os = "wasi")))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the Unix and WASI twins read the source's mode, which can fail"
)]
pub(super) fn source_has_desired_mode(_source: &StoreFile) -> io::Result<bool> {
    Ok(true)
}

#[cfg(not(any(unix, target_os = "wasi")))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the Unix and WASI twins set the target's mode, which can fail"
)]
pub(super) fn align_target_mode(_source_file: &Path, _target_link: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(not(any(unix, target_os = "wasi")))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the Unix and WASI twins set the target's mode, which can fail"
)]
pub(super) fn align_reflinked_target_mode(
    _source: &StoreFile,
    _target_link: &Path,
) -> io::Result<()> {
    Ok(())
}
