//! The marker of a project-local virtual store slot whose package files may
//! be hard links shared outside the package: its build was not approved when they
//! were imported, or they were restored from the side-effects cache. Every
//! later build of the slot detaches those files first; a build of an unmarked
//! slot skips that walk, since its files were imported private. The mark stays
//! until the slot is removed, so a concurrent import that publishes shared
//! files after a walk cannot be left unmarked.

use crate::{
    VirtualStoreLayout,
    slot_marker::SlotMarker,
};
use pnpm_config::PackageImportMethod;
use pnpm_lockfile::PackageKey;
use std::io;

/// Mark the slot of `key` before its files are imported, so an interrupted
/// import leaves the slot marked. A `method` that always gives private files
/// needs no mark.
pub(crate) fn mark_for_import(
    layout: &VirtualStoreLayout,
    key: &PackageKey,
    method: PackageImportMethod,
) -> io::Result<()> {
    match method {
        PackageImportMethod::Copy
        | PackageImportMethod::Clone
        | PackageImportMethod::CloneOrCopy => Ok(()),
        PackageImportMethod::Auto | PackageImportMethod::Hardlink => {
            SlotMarker::SharedFiles.set(layout, key)
        }
    }
}

pub(crate) fn is_marked(layout: &VirtualStoreLayout, key: &PackageKey) -> io::Result<bool> {
    SlotMarker::SharedFiles.is_set(layout, key)
}
