use super::{
    PatchCommitError,
    safe_package_file_path,
};
use serde_json::{
    Map,
    Value,
};
use std::{
    collections::{
        BTreeSet,
        HashMap,
    },
    ffi::OsString,
    fs::{
        self,
        FileType,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// The files of the edited package to compare with the original, relative to
/// `edited`: those it would publish and those `original` already holds.
pub(super) fn files_to_compare(
    edited: &Path,
    original: &Path,
) -> Result<BTreeSet<PathBuf>, PatchCommitError> {
    let manifest = pnpm_package_manifest::safe_read_package_json_from_dir(edited)
        .map_err(|source| PatchCommitError::ReadManifest { dir: edited.to_path_buf(), source })?
        .unwrap_or_else(|| Value::Object(Map::default()));
    let mut files = pnpm_fs_packlist::packlist(edited, &manifest)
        .map_err(|source| PatchCommitError::Packlist { dir: edited.to_path_buf(), source })?
        .iter()
        .map(|file| safe_package_file_path(file))
        .collect::<Result<BTreeSet<_>, _>>()?;
    // A published package can hold files that its own `files` field leaves
    // out. Without them here, the diff would record each one as deleted.
    files.extend(files_in_both(edited, original)?);
    Ok(files)
}

fn files_in_both(edited: &Path, original: &Path) -> Result<Vec<PathBuf>, PatchCommitError> {
    let mut files = Vec::new();
    let mut pending_dirs = vec![PathBuf::new()];
    while let Some(dir) = pending_dirs.pop() {
        // Both sides are listed because on a case-insensitive filesystem, looking
        // a name up would also find a file renamed to another case.
        let original_entries = entry_types(&original.join(&dir))?;
        for (name, edited_type) in entry_types(&edited.join(&dir))? {
            let Some(original_type) = original_entries.get(&name) else {
                continue;
            };
            let path = dir.join(name);
            if edited_type.is_dir() && original_type.is_dir() {
                pending_dirs.push(path);
            } else if edited_type.is_file() && original_type.is_file() {
                files.push(path);
            }
        }
    }
    Ok(files)
}

fn entry_types(dir: &Path) -> Result<HashMap<OsString, FileType>, PatchCommitError> {
    let read_error = |source| PatchCommitError::ReadDir { dir: dir.to_path_buf(), source };
    fs::read_dir(dir)
        .map_err(read_error)?
        .map(|entry| {
            let entry = entry.map_err(read_error)?;
            Ok((entry.file_name(), entry.file_type().map_err(read_error)?))
        })
        .collect()
}

#[cfg(test)]
mod tests;
