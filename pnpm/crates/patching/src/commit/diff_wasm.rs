use super::PatchCommitError;
use snapshot::{
    DiffFile,
    DiffSnapshot,
    read_diff_files,
};
use std::{
    collections::BTreeSet,
    fmt,
    path::Path,
};

mod snapshot;

#[cfg(test)]
mod tests;

const MAX_DIFF_OUTPUT_BYTES: usize = 128 * 1024 * 1024;
const MAX_DIFF_SNAPSHOT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DIFF_WORK_CELLS: usize = 5_000_000;
pub(super) const MAX_DIFF_LINES: usize = 100_000;

#[cfg(any(target_family = "wasm", test))]
pub(super) fn diff_folders_with_diffy(
    folder_a: &Path,
    folder_b: &Path,
) -> Result<String, PatchCommitError> {
    let (before, after) = read_diff_snapshots(folder_a, folder_b, MAX_DIFF_SNAPSHOT_BYTES)?;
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
fn read_diff_snapshots(
    before_root: &Path,
    after_root: &Path,
    max_bytes: u64,
) -> Result<(DiffSnapshot, DiffSnapshot), PatchCommitError> {
    let before = read_diff_files(before_root, max_bytes)?;
    let after = read_diff_files(after_root, max_bytes.saturating_sub(before.total_bytes))?;
    Ok((before, after))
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
    let contents_changed = contents_changed(before, after);
    if !contents_changed && same_kind_and_mode(before, after) {
        return Ok(());
    }
    if contents_changed {
        enforce_line_limit(name, before, after)?;
        let before_text = diff_file_text(before, name.to_string_lossy().as_ref())?;
        let after_text = diff_file_text(after, name.to_string_lossy().as_ref())?;
        if diff_work_exceeds_limit(before_text, after_text) {
            return Err(PatchCommitError::UnsupportedFile {
                path: name.to_string_lossy().into_owned(),
                reason: "large file changes cannot be diffed in WebContainers",
            });
        }
    }
    let path = name
        .to_str()
        .ok_or_else(|| PatchCommitError::UnsupportedFile {
            path: name.to_string_lossy().into_owned(),
            reason: "file names must be valid UTF-8 in WebContainers",
        })?
        .to_owned();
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

#[cfg(any(target_family = "wasm", test))]
fn contents_changed(before: Option<&DiffFile>, after: Option<&DiffFile>) -> bool {
    match (before, after) {
        (Some(before), Some(after)) => {
            let both_text_files = !before.is_symlink
                && !after.is_symlink
                && !before.contents.contains(&0)
                && !after.contents.contains(&0)
                && std::str::from_utf8(&before.contents).is_ok()
                && std::str::from_utf8(&after.contents).is_ok();
            if both_text_files {
                !same_text_ignoring_cr_at_eol(&before.contents, &after.contents)
            } else {
                before.contents != after.contents
            }
        }
        (Some(_), None) | (None, Some(_)) => true,
        (None, None) => false,
    }
}

#[cfg(any(target_family = "wasm", test))]
fn same_kind_and_mode(before: Option<&DiffFile>, after: Option<&DiffFile>) -> bool {
    matches!(
        (before, after),
        (Some(before), Some(after))
            if before.is_symlink == after.is_symlink && before.mode == after.mode,
    )
}

#[cfg(any(target_family = "wasm", test))]
fn enforce_line_limit(
    name: &Path,
    before: Option<&DiffFile>,
    after: Option<&DiffFile>,
) -> Result<(), PatchCommitError> {
    let exceeds_limit = |file: &DiffFile| {
        std::str::from_utf8(&file.contents)
            .is_ok_and(|text| text.split_inclusive('\n').count() > MAX_DIFF_LINES)
    };
    if [before, after]
        .into_iter()
        .flatten()
        .any(exceeds_limit)
    {
        return Err(PatchCommitError::UnsupportedFile {
            path: name.to_string_lossy().into_owned(),
            reason: "files with more than 100000 lines cannot be patched in WebContainers",
        });
    }
    Ok(())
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
    let (line, has_newline) = match line.strip_suffix(b"\n") {
        Some(line) => (line, true),
        None => (line, false),
    };
    (line.strip_suffix(b"\r").unwrap_or(line), has_newline)
}

#[cfg(any(target_family = "wasm", test))]
fn diff_work_exceeds_limit(before: &str, after: &str) -> bool {
    let before_lines: Vec<_> = before
        .as_bytes()
        .split_inclusive(|byte| *byte == b'\n')
        .map(line_without_cr_at_eol)
        .collect();
    let after_lines: Vec<_> = after
        .as_bytes()
        .split_inclusive(|byte| *byte == b'\n')
        .map(line_without_cr_at_eol)
        .collect();
    let mut common_prefix = 0;
    for (before_line, after_line) in before_lines.iter().zip(&after_lines) {
        if before_line != after_line {
            break;
        }
        common_prefix += 1;
    }
    let max_common_suffix = before_lines
        .len()
        .min(after_lines.len())
        .saturating_sub(common_prefix);
    let common_suffix = before_lines
        .iter()
        .rev()
        .zip(after_lines.iter().rev())
        .take(max_common_suffix)
        .take_while(|(before_line, after_line)| before_line == after_line)
        .count();
    let before_middle = before_lines.len() - common_prefix - common_suffix;
    let after_middle = after_lines.len() - common_prefix - common_suffix;
    if before_middle == 0 || after_middle == 0 {
        return false;
    }
    let middle_lines = before_middle.saturating_add(after_middle);
    middle_lines.saturating_mul(middle_lines) > MAX_DIFF_WORK_CELLS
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
