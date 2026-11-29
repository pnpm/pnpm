use super::{
    PatchCommitError,
    diff_common::remove_ds_store_diff_blocks,
};
use std::{
    collections::BTreeMap,
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

const MAX_DIFF_OUTPUT_BYTES: usize = 128 * 1024 * 1024;

#[cfg(any(target_family = "wasm", test))]
pub(super) fn diff_folders_with_diffy(
    folder_a: &Path,
    folder_b: &Path,
) -> Result<String, PatchCommitError> {
    let files_a = read_diff_files(folder_a)?;
    let files_b = read_diff_files(folder_b)?;
    let names: std::collections::BTreeSet<_> = files_a
        .keys()
        .chain(files_b.keys())
        .collect();
    let mut output = String::new();
    for name in names {
        let before = files_a.get(name);
        let after = files_b.get(name);
        if before == after {
            continue;
        }
        if before.is_some_and(|file| file.is_symlink) || after.is_some_and(|file| file.is_symlink) {
            return Err(PatchCommitError::UnsupportedFile {
                path: name.to_string_lossy().into_owned(),
                reason: "symbolic links cannot be patched in WebContainers",
            });
        }
        let path = name.to_string_lossy().into_owned();
        if path
            .chars()
            .any(|character| character.is_control() || character == '\\')
        {
            return Err(PatchCommitError::UnsupportedFile {
                path,
                reason: "file names containing control characters or backslashes cannot be patched in WebContainers",
            });
        }
        let patch = if matches!((before, after), (Some(before), Some(after)) if before.contents == after.contents)
        {
            String::new()
        } else {
            let before_text = diff_file_text(before, &path)?;
            let after_text = diff_file_text(after, &path)?;
            let mut options = diffy::DiffOptions::default();
            options
                .set_original_filename(if before.is_some() {
                    format!("a/{path}")
                } else {
                    "/dev/null".to_owned()
                })
                .set_modified_filename(if after.is_some() {
                    format!("b/{path}")
                } else {
                    "/dev/null".to_owned()
                });
            options.create_patch(before_text, after_text).to_string()
        };
        let mode_before = before.map(|file| file.mode);
        let mode_after = after.map(|file| file.mode);
        let mut file_diff = format!("diff --git a/{path} b/{path}\n");
        match (mode_before, mode_after) {
            (None, Some(mode)) => {
                file_diff.push_str("new file mode ");
                file_diff.push_str(mode);
                file_diff.push('\n');
            }
            (Some(mode), None) => {
                file_diff.push_str("deleted file mode ");
                file_diff.push_str(mode);
                file_diff.push('\n');
            }
            (Some(before_mode), Some(after_mode)) if before_mode != after_mode => {
                file_diff.push_str("old mode ");
                file_diff.push_str(before_mode);
                file_diff.push_str("\nnew mode ");
                file_diff.push_str(after_mode);
                file_diff.push('\n');
            }
            _ => {}
        }
        file_diff.push_str(&patch);
        let next_len = output
            .len()
            .checked_add(file_diff.len())
            .ok_or(PatchCommitError::DiffOutputTooLarge {
                stream: "stdout",
                limit: MAX_DIFF_OUTPUT_BYTES as u64,
            })?;
        if next_len > MAX_DIFF_OUTPUT_BYTES {
            return Err(PatchCommitError::DiffOutputTooLarge {
                stream: "stdout",
                limit: MAX_DIFF_OUTPUT_BYTES as u64,
            });
        }
        output.push_str(&file_diff);
    }
    Ok(remove_ds_store_diff_blocks(&output))
}

#[cfg(any(target_family = "wasm", test))]
fn diff_file_text<'a>(file: Option<&'a DiffFile>, path: &str) -> Result<&'a str, PatchCommitError> {
    let Some(file) = file else {
        return Ok("");
    };
    if file.contents.contains(&0) {
        return Err(PatchCommitError::UnsupportedFile {
            path: path.to_owned(),
            reason: "binary files cannot be patched in WebContainers",
        });
    }
    std::str::from_utf8(&file.contents)
        .map_err(|_| PatchCommitError::UnsupportedFile {
            path: path.to_owned(),
            reason: "binary files cannot be patched in WebContainers",
        })
}

#[derive(Debug, PartialEq, Eq)]
#[cfg(any(target_family = "wasm", test))]
struct DiffFile {
    contents: Vec<u8>,
    is_symlink: bool,
    mode: &'static str,
}

#[cfg(any(target_family = "wasm", test))]
fn read_diff_files(root: &Path) -> Result<BTreeMap<PathBuf, DiffFile>, PatchCommitError> {
    let mut files = BTreeMap::new();
    let mut total_bytes = 0_u64;
    read_diff_files_from(root, root, &mut files, &mut total_bytes)?;
    Ok(files)
}

#[cfg(any(target_family = "wasm", test))]
fn read_diff_files_from(
    root: &Path,
    dir: &Path,
    files: &mut BTreeMap<PathBuf, DiffFile>,
    total_bytes: &mut u64,
) -> Result<(), PatchCommitError> {
    let entries = fs::read_dir(dir)
        .map_err(|source| PatchCommitError::ReadDir { dir: dir.to_path_buf(), source })?;
    for entry in entries {
        let entry =
            entry.map_err(|source| PatchCommitError::ReadDir { dir: dir.to_path_buf(), source })?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)
            .map_err(|source| PatchCommitError::ReadDir { dir: path.clone(), source })?;
        if metadata.is_dir() {
            read_diff_files_from(root, &path, files, total_bytes)?;
            continue;
        }
        let is_symlink = metadata.file_type().is_symlink();
        if !metadata.is_file() && !is_symlink {
            continue;
        }
        *total_bytes = total_bytes.saturating_add(metadata.len());
        if *total_bytes > MAX_DIFF_OUTPUT_BYTES as u64 {
            return Err(PatchCommitError::UnsupportedFile {
                path: path.to_string_lossy().into_owned(),
                reason: "packages larger than 128 MiB cannot be patched in WebContainers",
            });
        }
        let contents = if is_symlink {
            fs::read_link(&path)
                .map_err(|source| PatchCommitError::ReadDir { dir: path.clone(), source })?
                .to_string_lossy()
                .as_bytes()
                .to_vec()
        } else {
            fs::read(&path)
                .map_err(|source| PatchCommitError::ReadDir { dir: path.clone(), source })?
        };
        let executable = !is_symlink
            && is_executable(&path, &metadata)
                .map_err(|source| PatchCommitError::ReadDir { dir: path.clone(), source })?;
        let mode = if is_symlink {
            "120000"
        } else if executable {
            "100755"
        } else {
            "100644"
        };
        files.insert(
            path.strip_prefix(root)
                .expect("diff file is below its root")
                .to_path_buf(),
            DiffFile { contents, is_symlink, mode },
        );
    }
    Ok(())
}

#[cfg(all(any(target_family = "wasm", test), unix))]
fn is_executable(_path: &Path, metadata: &fs::Metadata) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt as _;
    Ok(metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(all(target_family = "wasm", not(unix)))]
fn is_executable(path: &Path, _metadata: &fs::Metadata) -> io::Result<bool> {
    pnpm_fs::copy_permissions(path).map(|permissions| permissions.mode() & 0o111 != 0)
}

#[cfg(all(test, not(unix), not(target_family = "wasm")))]
fn is_executable(_path: &Path, _metadata: &fs::Metadata) -> io::Result<bool> {
    Ok(false)
}
