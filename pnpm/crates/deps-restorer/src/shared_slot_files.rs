//! The marker of a project-local virtual store slot whose package files may
//! be hard links shared outside the package: its build was denied when they
//! were imported, or they were restored from the side-effects cache. A later
//! build of the slot detaches those files first; a build of an unmarked slot
//! skips that walk, since its files were imported private.

use crate::{
    BuildLayout,
    VirtualStoreLayout,
};
use pnpm_config::PackageImportMethod;
use pnpm_lockfile::PackageKey;
use std::{
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

const MARKER: &str = ".pnpm-shared-files";

/// Whether `directories` builds packages in project-local virtual store slots.
pub(crate) fn applies_to(directories: &BuildLayout<'_>) -> bool {
    directories.pkg_roots_by_key.is_none() && !directories.layout.enable_global_virtual_store()
}

/// Mark the slot of `key` before its files are imported, so an interrupted
/// import leaves the slot marked.
pub(crate) fn mark(layout: &VirtualStoreLayout, key: &PackageKey) -> io::Result<()> {
    // The import rejects a slot outside the virtual store before writing.
    if !layout.is_slot_contained(key) {
        return Ok(());
    }
    let slot = layout.slot_dir(key);
    fs::create_dir_all(&slot)?;
    create_marker(&slot.join(MARKER))
}

/// [`mark`] the slot of `key` unless `method` always gives private files.
pub(crate) fn mark_for_import(
    layout: &VirtualStoreLayout,
    key: &PackageKey,
    method: PackageImportMethod,
) -> io::Result<()> {
    match method {
        PackageImportMethod::Copy
        | PackageImportMethod::Clone
        | PackageImportMethod::CloneOrCopy => Ok(()),
        PackageImportMethod::Auto | PackageImportMethod::Hardlink => mark(layout, key),
    }
}

pub(crate) fn is_marked(layout: &VirtualStoreLayout, key: &PackageKey) -> io::Result<bool> {
    match fs::symlink_metadata(marker_path(layout, key)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Remove the mark once the slot's shared files are detached.
pub(crate) fn unmark(layout: &VirtualStoreLayout, key: &PackageKey) -> io::Result<()> {
    match fs::remove_file(marker_path(layout, key)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

// An exclusive create neither follows nor truncates a link planted at the marker path.
fn create_marker(marker: &Path) -> io::Result<()> {
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker)
    {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if fs::symlink_metadata(marker)?.is_file() {
                Ok(())
            } else {
                Err(io::Error::new(io::ErrorKind::InvalidData, "expected a regular marker file"))
            }
        }
        Err(error) => Err(error),
    }
}

fn marker_path(layout: &VirtualStoreLayout, key: &PackageKey) -> PathBuf {
    layout.slot_dir(key).join(MARKER)
}

#[cfg(test)]
mod tests;
