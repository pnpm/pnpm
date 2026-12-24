//! Empty files next to a virtual store slot's `node_modules` that record a
//! fact about the slot.

use crate::VirtualStoreLayout;
use pnpm_lockfile::PackageKey;
use std::{
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

#[derive(Clone, Copy)]
pub(crate) enum SlotMarker {
    /// See [`crate::shared_slot_files`].
    SharedFiles,
    /// The slot of a patched package was imported and its patch is not
    /// applied yet. The marker outlives an interrupted install, whose slot
    /// the current lockfile may still record as complete.
    Unpatched,
}

impl SlotMarker {
    fn path(self, layout: &VirtualStoreLayout, key: &PackageKey) -> PathBuf {
        layout
            .slot_dir(key)
            .join(match self {
                SlotMarker::SharedFiles => ".pnpm-shared-files",
                SlotMarker::Unpatched => ".pnpm-unpatched",
            })
    }

    /// Mark the slot of `key`, creating its directory when it is missing.
    pub(crate) fn set(self, layout: &VirtualStoreLayout, key: &PackageKey) -> io::Result<()> {
        // The import rejects a slot outside the virtual store before writing.
        if !layout.is_slot_contained(key) {
            return Ok(());
        }
        fs::create_dir_all(layout.slot_dir(key))?;
        create_marker(&self.path(layout, key))
    }

    pub(crate) fn is_set(self, layout: &VirtualStoreLayout, key: &PackageKey) -> io::Result<bool> {
        match fs::symlink_metadata(self.path(layout, key)) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn clear(self, layout: &VirtualStoreLayout, key: &PackageKey) -> io::Result<()> {
        if !layout.is_slot_contained(key) {
            return Ok(());
        }
        match fs::remove_file(self.path(layout, key)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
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

#[cfg(test)]
mod tests;
