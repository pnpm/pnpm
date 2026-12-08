//! The marker of a project-local virtual store slot whose package files may
//! be hard links shared outside the package, because its build was denied
//! when they were imported. A later build of the slot detaches those files
//! first; a build of an unmarked slot skips that walk, since its files were
//! imported private.

use crate::VirtualStoreLayout;
use pnpm_lockfile::PackageKey;
use std::{
    fs,
    io,
    path::PathBuf,
};

const MARKER: &str = ".pnpm-shared-files";

/// Mark the slot of `key` before its files are imported, so an interrupted
/// import leaves the slot marked.
pub(crate) fn mark(layout: &VirtualStoreLayout, key: &PackageKey) -> io::Result<()> {
    // The import rejects a slot outside the virtual store before writing.
    if !layout.is_slot_contained(key) {
        return Ok(());
    }
    let slot = layout.slot_dir(key);
    fs::create_dir_all(&slot)?;
    fs::File::create(slot.join(MARKER)).map(drop)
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

fn marker_path(layout: &VirtualStoreLayout, key: &PackageKey) -> PathBuf {
    layout.slot_dir(key).join(MARKER)
}
