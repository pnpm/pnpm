use super::PatchCommitError;
#[cfg(any(unix, target_family = "wasm"))]
use std::io;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    fmt,
    fs,
    io::Read as _,
    path::{
        Path,
        PathBuf,
    },
};

#[cfg(all(test, not(unix), not(target_family = "wasm")))]
#[path = "diff_wasm/windows_test.rs"]
mod windows_test;

#[cfg(test)]
mod tests;

const MAX_DIFF_OUTPUT_BYTES: usize = 128 * 1024 * 1024;
const MAX_DIFF_ENTRIES: usize = 100_000;
pub(super) const MAX_DIFF_LINES: usize = 100_000;

#[cfg(any(target_family = "wasm", test))]
pub(super) fn diff_folders_with_diffy(
    folder_a: &Path,
    folder_b: &Path,
) -> Result<String, PatchCommitError> {
    let before = read_diff_files(folder_a)?;
    let after = read_diff_files(folder_b)?;
    reject_directory_to_file_replacements(&before, &after)?;
    let names: BTreeSet<_> = before.files
        .keys()
        .chain(after.files.keys())
        .collect();
    let mut output = String::new();
    for name in names {
        append_changed_file_diff(&mut output, name, before.files.get(name), after.files.get(name))?;
    }
    Ok(output)
}

#[cfg(any(target_family = "wasm", test))]
fn reject_directory_to_file_replacements(
    before: &DiffSnapshot,
    after: &DiffSnapshot,
) -> Result<(), PatchCommitError> {
    if let Some((path, _)) = after.files
        .iter()
        .find(|(path, file)| !file.is_symlink && before.directories.contains(*path))
    {
        return Err(PatchCommitError::UnsupportedFile {
            path: path.to_string_lossy().into_owned(),
            reason: "files cannot replace directories in WebContainers",
        });
    }
    Ok(())
}

#[cfg(any(target_family = "wasm", test))]
fn append_changed_file_diff(
    output: &mut String,
    name: &Path,
    before: Option<&DiffFile>,
    after: Option<&DiffFile>,
) -> Result<(), PatchCommitError> {
    let contents_changed = match (before, after) {
        (Some(before), Some(after)) => {
            !same_text_ignoring_cr_at_eol(&before.contents, &after.contents)
        }
        (Some(_), None) | (None, Some(_)) => true,
        (None, None) => false,
    };
    let same_kind_and_mode = match (before, after) {
        (Some(before), Some(after)) => {
            before.is_symlink == after.is_symlink && before.mode == after.mode
        }
        _ => false,
    };
    if !contents_changed && same_kind_and_mode {
        return Ok(());
    }
    if contents_changed {
        for file in [before, after].into_iter().flatten() {
            if let Ok(text) = std::str::from_utf8(&file.contents)
                && text.split_inclusive('\n').count() > MAX_DIFF_LINES
            {
                return Err(PatchCommitError::UnsupportedFile {
                    path: name.to_string_lossy().into_owned(),
                    reason: "files with more than 100000 lines cannot be patched in WebContainers",
                });
            }
        }
    }
    let path = name.to_string_lossy();
    #[cfg(windows)]
    let path = path.replace('\\', "/");
    validate_diff_path(&path, before, after)?;
    append_diff_within_limit(output, &format!("diff --git a/{path} b/{path}\n"))?;
    let mut modes = String::new();
    append_file_modes(&mut modes, before, after);
    append_diff_within_limit(output, &modes)?;
    if !contents_changed {
        return Ok(());
    }
    file_patch(output, before, after, &path)
}

/// Matches the `--ignore-cr-at-eol` comparison of the native `git diff`.
#[cfg(any(target_family = "wasm", test))]
fn same_text_ignoring_cr_at_eol(before: &[u8], after: &[u8]) -> bool {
    before
        .split_inclusive(|byte| *byte == b'\n')
        .map(line_without_cr_at_eol)
        .eq(after
            .split_inclusive(|byte| *byte == b'\n')
            .map(line_without_cr_at_eol))
}

#[cfg(any(target_family = "wasm", test))]
fn line_without_cr_at_eol(line: &[u8]) -> (&[u8], bool) {
    let (line, has_newline) = line
        .strip_suffix(b"\n")
        .map_or((line, false), |line| (line, true));
    (line.strip_suffix(b"\r").unwrap_or(line), has_newline)
}

#[cfg(any(target_family = "wasm", test))]
fn validate_diff_path(
    path: &str,
    before: Option<&DiffFile>,
    after: Option<&DiffFile>,
) -> Result<(), PatchCommitError> {
    if before.is_some_and(|file| file.is_symlink) || after.is_some_and(|file| file.is_symlink) {
        return Err(PatchCommitError::UnsupportedFile {
            path: path.to_owned(),
            reason: "symbolic links cannot be patched in WebContainers",
        });
    }
    if path
        .chars()
        .any(|character| character.is_control() || character == '\\')
    {
        return Err(PatchCommitError::UnsupportedFile {
            path: path.to_owned(),
            reason: "file names containing control characters or backslashes cannot be patched in WebContainers",
        });
    }
    Ok(())
}

#[cfg(any(target_family = "wasm", test))]
fn append_file_modes(output: &mut String, before: Option<&DiffFile>, after: Option<&DiffFile>) {
    match (before.map(|file| file.mode), after.map(|file| file.mode)) {
        (None, Some(mode)) => append_mode_line(output, "new file mode ", mode),
        (Some(mode), None) => append_mode_line(output, "deleted file mode ", mode),
        (Some(before_mode), Some(after_mode)) if before_mode != after_mode => {
            append_mode_line(output, "old mode ", before_mode);
            append_mode_line(output, "new mode ", after_mode);
        }
        _ => {}
    }
}

#[cfg(any(target_family = "wasm", test))]
fn append_mode_line(output: &mut String, label: &str, mode: &str) {
    output.push_str(label);
    output.push_str(mode);
    output.push('\n');
}

#[cfg(any(target_family = "wasm", test))]
fn file_patch(
    output: &mut String,
    before: Option<&DiffFile>,
    after: Option<&DiffFile>,
    path: &str,
) -> Result<(), PatchCommitError> {
    let before_text = diff_file_text(before, path)?;
    let after_text = diff_file_text(after, path)?;
    let mut options = diffy::DiffOptions::default();
    options
        .set_original_filename(diff_filename("a", before, path))
        .set_modified_filename(diff_filename("b", after, path));
    let patch = options.create_patch(before_text, after_text);
    fmt::write(
        &mut DiffOutputWriter { output, limit: MAX_DIFF_OUTPUT_BYTES },
        format_args!("{patch}"),
    )
    .map_err(|_| PatchCommitError::DiffOutputTooLarge {
        stream: "stdout",
        limit: MAX_DIFF_OUTPUT_BYTES as u64,
    })
}

#[cfg(any(target_family = "wasm", test))]
fn diff_filename(prefix: &str, file: Option<&DiffFile>, path: &str) -> String {
    if file.is_some() { format!("{prefix}/{path}") } else { "/dev/null".to_owned() }
}

#[cfg(any(target_family = "wasm", test))]
fn append_diff_within_limit(output: &mut String, file_diff: &str) -> Result<(), PatchCommitError> {
    let next_len = output
        .len()
        .checked_add(file_diff.len())
        .filter(|length| *length <= MAX_DIFF_OUTPUT_BYTES)
        .ok_or(PatchCommitError::DiffOutputTooLarge {
            stream: "stdout",
            limit: MAX_DIFF_OUTPUT_BYTES as u64,
        })?;
    output.reserve(next_len - output.len());
    output.push_str(file_diff);
    Ok(())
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

#[derive(Default)]
#[cfg(any(target_family = "wasm", test))]
struct DiffSnapshot {
    files: BTreeMap<PathBuf, DiffFile>,
    directories: BTreeSet<PathBuf>,
}

#[cfg(any(target_family = "wasm", test))]
fn read_diff_files(root: &Path) -> Result<DiffSnapshot, PatchCommitError> {
    let mut snapshot = DiffSnapshot::default();
    let mut total_bytes = 0_u64;
    let mut total_entries = 0;
    let mut pending_dirs = vec![root.to_path_buf()];
    while let Some(dir) = pending_dirs.pop() {
        let entries = fs::read_dir(&dir)
            .map_err(|source| PatchCommitError::ReadDir { dir: dir.clone(), source })?;
        for entry in entries {
            let entry =
                entry.map_err(|source| PatchCommitError::ReadDir { dir: dir.clone(), source })?;
            let path = entry.path();
            enforce_entry_limit(&path, &mut total_entries)?;
            let metadata = entry_metadata(&path)?;
            if metadata.is_dir() {
                snapshot.directories.insert(
                    path.strip_prefix(root)
                        .expect("diff directory is below its root")
                        .to_path_buf(),
                );
                pending_dirs.push(path);
            } else if path
                .file_name()
                .is_some_and(|name| name != ".DS_Store")
            {
                read_diff_file(root, &path, &metadata, &mut snapshot.files, &mut total_bytes)?;
            }
        }
    }
    Ok(snapshot)
}

#[cfg(any(target_family = "wasm", test))]
fn enforce_entry_limit(path: &Path, total_entries: &mut usize) -> Result<(), PatchCommitError> {
    *total_entries = total_entries.saturating_add(1);
    if *total_entries > MAX_DIFF_ENTRIES {
        return Err(PatchCommitError::UnsupportedFile {
            path: path.to_string_lossy().into_owned(),
            reason: "packages with more than 100000 files and directories cannot be patched in WebContainers",
        });
    }
    Ok(())
}

#[cfg(any(target_family = "wasm", test))]
fn entry_metadata(path: &Path) -> Result<fs::Metadata, PatchCommitError> {
    fs::symlink_metadata(path)
        .map_err(|source| PatchCommitError::ReadDir { dir: path.to_path_buf(), source })
}

#[cfg(any(target_family = "wasm", test))]
fn read_diff_file(
    root: &Path,
    path: &Path,
    metadata: &fs::Metadata,
    files: &mut BTreeMap<PathBuf, DiffFile>,
    total_bytes: &mut u64,
) -> Result<(), PatchCommitError> {
    let is_symlink = metadata.file_type().is_symlink();
    if !metadata.is_file() && !is_symlink {
        return Ok(());
    }
    let remaining_bytes = (MAX_DIFF_OUTPUT_BYTES as u64).saturating_sub(*total_bytes);
    let contents = diff_file_contents(path, is_symlink, remaining_bytes)?;
    enforce_snapshot_limit(path, contents.len() as u64, total_bytes)?;
    let mode = diff_file_mode(path, metadata, is_symlink)?;
    files.insert(
        path.strip_prefix(root)
            .expect("diff file is below its root")
            .to_path_buf(),
        DiffFile { contents, is_symlink, mode },
    );
    Ok(())
}

#[cfg(any(target_family = "wasm", test))]
fn enforce_snapshot_limit(
    path: &Path,
    file_bytes: u64,
    total_bytes: &mut u64,
) -> Result<(), PatchCommitError> {
    *total_bytes = total_bytes.saturating_add(file_bytes);
    if *total_bytes > MAX_DIFF_OUTPUT_BYTES as u64 {
        return Err(PatchCommitError::UnsupportedFile {
            path: path.to_string_lossy().into_owned(),
            reason: "packages larger than 128 MiB cannot be patched in WebContainers",
        });
    }
    Ok(())
}

#[cfg(any(target_family = "wasm", test))]
fn diff_file_contents(
    path: &Path,
    is_symlink: bool,
    remaining_bytes: u64,
) -> Result<Vec<u8>, PatchCommitError> {
    if is_symlink {
        return fs::read_link(path)
            .map(|target| {
                target
                    .to_string_lossy()
                    .as_bytes()
                    .to_vec()
            })
            .map_err(|source| PatchCommitError::ReadDir { dir: path.to_path_buf(), source });
    }
    let file = fs::File::open(path)
        .map_err(|source| PatchCommitError::ReadDir { dir: path.to_path_buf(), source })?;
    let mut contents = Vec::new();
    file.take(remaining_bytes + 1)
        .read_to_end(&mut contents)
        .map_err(|source| PatchCommitError::ReadDir { dir: path.to_path_buf(), source })?;
    if contents.len() as u64 > remaining_bytes {
        return Err(PatchCommitError::UnsupportedFile {
            path: path.to_string_lossy().into_owned(),
            reason: "packages larger than 128 MiB cannot be patched in WebContainers",
        });
    }
    Ok(contents)
}

#[cfg(any(target_family = "wasm", test))]
fn diff_file_mode(
    path: &Path,
    metadata: &fs::Metadata,
    is_symlink: bool,
) -> Result<&'static str, PatchCommitError> {
    if is_symlink {
        return Ok("120000");
    }
    #[cfg(all(test, not(unix), not(target_family = "wasm")))]
    let executable = windows_test::is_executable(path, metadata);
    #[cfg(not(all(test, not(unix), not(target_family = "wasm"))))]
    let executable = is_executable(path, metadata);
    let executable =
        executable.map_err(|source| PatchCommitError::ReadDir { dir: path.to_path_buf(), source })?;
    Ok(if executable { "100755" } else { "100644" })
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

#[cfg(any(target_family = "wasm", test))]
struct DiffOutputWriter<'a> {
    output: &'a mut String,
    limit: usize,
}

#[cfg(any(target_family = "wasm", test))]
impl fmt::Write for DiffOutputWriter<'_> {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let next_len = self.output
            .len()
            .checked_add(value.len())
            .filter(|length| *length <= self.limit)
            .ok_or(fmt::Error)?;
        self.output.reserve(next_len - self.output.len());
        self.output.push_str(value);
        Ok(())
    }
}
