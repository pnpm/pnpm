//! Store slots a project-local virtual store links to.
//!
//! A project-local install places its runtimes in the global virtual
//! store, and the slot of a package that pins a runtime links to it. The
//! walk reaches those slots through the project's links, wherever its
//! virtual store is, and reads only each slot's `node_modules`, never the
//! packages themselves.

use super::{
    FsReadLink,
    Marks,
    link_target,
    walk_symlinks_to_store,
};
use crate::prune::PruneError;
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs,
    io::ErrorKind,
    path::{
        Path,
        PathBuf,
    },
};

/// The runtimes a project-local install places in the global virtual
/// store, by the directory their slots are under.
const RUNTIMES: [&str; 3] = ["node", "bun", "deno"];

/// Whether the store holds a runtime slot, without which no project-local
/// slot links into the store.
pub(super) fn store_has_runtimes(canonical_links: &Path) -> bool {
    RUNTIMES
        .iter()
        .any(|runtime| {
            canonical_links
                .join("@")
                .join(runtime)
                .is_dir()
        })
}

/// The `node_modules` of the slot that holds the package at `target`:
/// `<slot>/node_modules/<name>` or `<slot>/node_modules/@scope/<name>`.
pub(super) fn slot_modules_of(target: &Path) -> Option<PathBuf> {
    let mut modules = target.parent()?;
    if modules
        .file_name()
        .map(OsStr::to_string_lossy)
        .is_some_and(|name| name.starts_with('@'))
    {
        modules = modules.parent()?;
    }
    (modules.file_name() == Some(OsStr::new("node_modules")) && modules.parent().is_some()).then(
        || modules.to_path_buf(),
    )
}

/// Follow every project-local slot [`Marks::reach`] queued, and the ones
/// their links lead to.
pub(super) fn follow<Sys: FsReadLink>(
    canonical_links: &Path,
    marks: &mut Marks,
) -> Result<(), PruneError> {
    let mut followed = HashSet::new();
    while let Some(modules) = marks.local_slots.as_mut().and_then(Vec::pop) {
        let Some(modules) = first_visit(modules, &mut followed) else { continue };
        for link in dependency_entries(&modules)? {
            let Some(target) = link_target::<Sys>(&link)? else { continue };
            if let Some(slot_modules) = marks.reach(&target, canonical_links) {
                walk_symlinks_to_store::<Sys>(&slot_modules, canonical_links, marks)?;
            }
        }
    }
    Ok(())
}

/// The real path of `modules`, or `None` when `followed` already has it.
fn first_visit(modules: PathBuf, followed: &mut HashSet<PathBuf>) -> Option<PathBuf> {
    if followed.contains(&modules) {
        return None;
    }
    // The target of a dangling link is not canonical, so a dependency cycle
    // would spell the same directory differently on every lap.
    let modules = dunce::canonicalize(&modules).unwrap_or(modules);
    followed.insert(modules.clone()).then_some(modules)
}

/// The dependency entries of a slot's `node_modules`, the ones under a
/// scope directory included.
fn dependency_entries(slot_modules: &Path) -> Result<Vec<PathBuf>, PruneError> {
    let mut entries = Vec::new();
    for entry in read_dir_paths(slot_modules)? {
        let is_scope = entry
            .file_name()
            .map(OsStr::to_string_lossy)
            .is_some_and(|name| name.starts_with('@'));
        if is_scope {
            entries.extend(read_dir_paths(&entry)?);
        } else {
            entries.push(entry);
        }
    }
    Ok(entries)
}

/// The entries of `dir`, none when it is missing or not a directory.
fn read_dir_paths(dir: &Path) -> Result<Vec<PathBuf>, PruneError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(Vec::new());
        }
        Err(error) => return Err(PruneError::ReadMarkDir { path: dir.to_path_buf(), error }),
    };
    entries
        .map(|entry| {
            entry
                .map(|entry| entry.path())
                .map_err(|error| PruneError::ReadMarkDir { path: dir.to_path_buf(), error })
        })
        .collect()
}
