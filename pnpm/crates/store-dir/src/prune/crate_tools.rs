//! Remove unused `crate:` tool builds and old generations under
//! `<store_dir>/crate-tools/<key>/<generation>`.

use super::{
    PruneError,
    list_subdirs,
    remove_file,
    remove_slot_dir,
};
use crate::crate_slots::{
    CRATE_TOOL_CURRENT_FILE,
    CRATE_TOOL_USED_FILE,
    read_current_crate_tool_generation,
};
use std::{
    fs,
    io::ErrorKind,
    path::Path,
};

/// Remove every `<key>` directory under `crate_tools_dir` that has no
/// [`CRATE_TOOL_USED_FILE`] marker, and inside every kept `<key>` remove its
/// marker and every generation that [`CRATE_TOOL_CURRENT_FILE`] does not name.
/// Returns how many tool directories or old generations went.
pub(super) fn remove_unused_builds(crate_tools_dir: &Path) -> Result<usize, PruneError> {
    let mut removed = 0;
    for key in list_subdirs(crate_tools_dir)? {
        let tool_dir = crate_tools_dir.join(key);
        let used_marker = tool_dir.join(CRATE_TOOL_USED_FILE);
        match fs::metadata(&used_marker) {
            Ok(_) => {
                removed += remove_old_generations(&tool_dir)?;
                remove_file(&used_marker)?;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                remove_slot_dir(&tool_dir)?;
                removed += 1;
            }
            Err(error) => {
                return Err(PruneError::ReadSweepDir { path: used_marker, error });
            }
        }
    }
    Ok(removed)
}

fn remove_old_generations(tool_dir: &Path) -> Result<usize, PruneError> {
    let current = read_current_crate_tool_generation(tool_dir)
        .map_err(|error| PruneError::ReadSweepDir {
            path: tool_dir.join(CRATE_TOOL_CURRENT_FILE),
            error,
        })?;
    let mut removed = 0;
    for generation in list_subdirs(tool_dir)? {
        if current.as_ref() != Some(&generation) {
            remove_slot_dir(&tool_dir.join(generation))?;
            removed += 1;
        }
    }
    remove_stale_staged_pointers(tool_dir)?;
    Ok(removed)
}

/// Remove any `current-*` staging files that an interrupted build left behind.
/// Safe because the caller holds the store's prune lock.
fn remove_stale_staged_pointers(tool_dir: &Path) -> Result<(), PruneError> {
    let prefix = format!("{CRATE_TOOL_CURRENT_FILE}-");
    let entries = match fs::read_dir(tool_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(PruneError::ReadSweepDir { path: tool_dir.to_path_buf(), error });
        }
    };
    for entry in entries {
        let entry = entry.map_err(|error| PruneError::ReadSweepDir {
            path: tool_dir.to_path_buf(),
            error,
        })?;
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(&prefix)
            && entry.file_type().is_ok_and(|file_type| file_type.is_file())
        {
            remove_file(&entry.path())?;
        }
    }
    Ok(())
}
