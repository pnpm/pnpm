use super::{
    DiffOutputWriter,
    MAX_DIFF_LINES,
    append_changed_file_diff,
    read_diff_snapshots,
    snapshot::{
        DiffFile,
        MAX_DIFF_ENTRIES,
        diff_file_contents,
        enforce_entry_limit,
    },
};
use crate::commit::PatchCommitError;
use std::{
    fmt::{
        self,
        Write as _,
    },
    path::Path,
};

#[test]
fn diff_output_writer_stops_at_its_limit() {
    let mut output = String::new();
    let mut writer = DiffOutputWriter { output: &mut output, limit: 2 };

    assert!(fmt::write(&mut writer, format_args!("larger than the limit")).is_err());
    assert!(output.len() <= 2);
}

#[test]
fn diff_snapshots_share_a_combined_byte_budget() {
    let before = tempfile::tempdir().expect("before dir");
    let after = tempfile::tempdir().expect("after dir");
    std::fs::write(before.path().join("file.txt"), "123").expect("before contents");
    std::fs::write(after.path().join("file.txt"), "456").expect("after contents");

    let error = read_diff_snapshots(before.path(), after.path(), 5)
        .expect_err("both snapshots share one contents budget");

    assert!(matches!(
        error,
        PatchCommitError::UnsupportedFile {
            path,
            reason: "both package snapshots cannot contain more than 64 MiB of file contents in WebContainers",
        } if path.ends_with("file.txt")
    ));
}

#[test]
fn diff_entry_limit_stops_before_inserting_an_extra_entry() {
    let mut entries = MAX_DIFF_ENTRIES;

    let error = enforce_entry_limit(Path::new("extra"), &mut entries)
        .expect_err("the entry limit should be enforced");

    assert!(matches!(
        error,
        PatchCommitError::UnsupportedFile {
            path,
            reason: "packages with more than 100000 files and directories cannot be patched in WebContainers",
        } if path == "extra"
    ));
}

#[test]
fn diff_file_read_stops_at_the_remaining_snapshot_budget() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("large.txt");
    std::fs::write(&path, "12345").expect("file contents");

    let error = diff_file_contents(&path, false, 4)
        .expect_err("reads must stop when a file exceeds the remaining budget");

    assert!(matches!(
        error,
        PatchCommitError::UnsupportedFile {
            path: error_path,
            reason: "both package snapshots cannot contain more than 64 MiB of file contents in WebContainers",
        } if error_path == path.to_string_lossy()
    ));
}

#[test]
fn diff_generation_skips_unchanged_files_with_too_many_lines() {
    let lines = "line\n"
        .repeat(MAX_DIFF_LINES + 1)
        .into_bytes();
    let before = DiffFile { contents: lines.clone(), is_symlink: false, mode: "100644" };
    let after = DiffFile { contents: lines, is_symlink: false, mode: "100644" };
    let mut output = String::new();

    append_changed_file_diff(
        &mut output,
        Path::new("large.txt"),
        [Some(&before), Some(&after)],
        far_deadline(),
    )
    .expect("unchanged files are not included in the diff");

    assert!(output.is_empty());
}

#[test]
fn diff_generation_keeps_supported_paths_with_spaces() {
    let before = tempfile::tempdir().expect("before dir");
    let after = tempfile::tempdir().expect("after dir");
    let name = ".DS_Store .DS_Store";
    std::fs::write(before.path().join(name), "before\n").expect("before contents");
    std::fs::write(after.path().join(name), "after\n").expect("after contents");

    let diff = super::diff_folders_in_process(before.path(), after.path()).expect("diff dirs");

    assert!(diff.contains(&format!("diff --git a/{name} b/{name}")), "diff: {diff}");
}

#[test]
fn diff_generation_rejects_replacing_a_directory_with_a_file() {
    let before = tempfile::tempdir().expect("before dir");
    let after = tempfile::tempdir().expect("after dir");
    std::fs::create_dir(before.path().join("lib")).expect("create prior directory");
    std::fs::write(before.path().join("lib/index.js"), "contents\n").expect("prior file");
    std::fs::write(after.path().join("lib"), "contents\n").expect("replacement file");

    let error = super::diff_folders_in_process(before.path(), after.path())
        .expect_err("a file cannot replace a directory in a patch");

    assert!(matches!(
        error,
        PatchCommitError::UnsupportedFile {
            path,
            reason: "files cannot replace directories in WebContainers",
        } if path == "lib"
    ));
}

#[test]
fn diff_generation_rejects_replacing_empty_or_ds_store_only_directories_with_files() {
    for include_ds_store in [false, true] {
        let before = tempfile::tempdir().expect("before dir");
        let after = tempfile::tempdir().expect("after dir");
        std::fs::create_dir(before.path().join("lib")).expect("create prior directory");
        if include_ds_store {
            std::fs::write(before.path().join("lib/.DS_Store"), "metadata")
                .expect("prior metadata file");
        }
        std::fs::write(after.path().join("lib"), "contents\n").expect("replacement file");

        let error = super::diff_folders_in_process(before.path(), after.path())
            .expect_err("a file cannot replace a directory");

        assert!(matches!(
            error,
            PatchCommitError::UnsupportedFile {
                path,
                reason: "files cannot replace directories in WebContainers",
            } if path == "lib"
        ));
    }
}

#[test]
fn diff_generation_ignores_cr_at_end_of_line() {
    let before = DiffFile { contents: b"one\r\ntwo\r".to_vec(), is_symlink: false, mode: "100644" };
    let after = DiffFile { contents: b"one\ntwo".to_vec(), is_symlink: false, mode: "100644" };
    let mut output = String::new();

    append_changed_file_diff(
        &mut output,
        Path::new("crlf.txt"),
        [Some(&before), Some(&after)],
        far_deadline(),
    )
    .expect("diff line-ending change");

    assert_eq!(output, "");
}

#[test]
fn diff_generation_rejects_binary_changes_that_only_look_like_line_endings() {
    let before = DiffFile { contents: vec![0, b'\r', b'\n'], is_symlink: false, mode: "100644" };
    let after = DiffFile { contents: vec![0, b'\n'], is_symlink: false, mode: "100644" };
    let mut output = String::new();

    assert!(super::contents_changed(Some(&before), Some(&after)));
    assert!(matches!(
        append_changed_file_diff(
            &mut output,
            Path::new("binary.bin"),
            [Some(&before), Some(&after)],
            far_deadline()
        ),
        Err(PatchCommitError::UnsupportedFile {
            reason: "binary files cannot be patched in WebContainers",
            ..
        })
    ));
}

#[cfg(unix)]
#[test]
fn diff_generation_rejects_non_utf8_paths() {
    use std::os::unix::ffi::OsStrExt as _;

    let before = DiffFile { contents: b"before\n".to_vec(), is_symlink: false, mode: "100644" };
    let after = DiffFile { contents: b"after\n".to_vec(), is_symlink: false, mode: "100644" };
    let name = Path::new(std::ffi::OsStr::from_bytes(b"invalid-\xff.txt"));
    let mut output = String::new();

    assert!(matches!(
        append_changed_file_diff(&mut output, name, [Some(&before), Some(&after)], far_deadline()),
        Err(PatchCommitError::UnsupportedFile {
            reason: "file names must be valid UTF-8 in WebContainers",
            ..
        })
    ));
}

#[test]
fn diff_generation_keeps_mode_change_without_line_ending_hunk() {
    let before = DiffFile { contents: b"one\r\n".to_vec(), is_symlink: false, mode: "100644" };
    let after = DiffFile { contents: b"one\n".to_vec(), is_symlink: false, mode: "100755" };
    let mut output = String::new();

    append_changed_file_diff(
        &mut output,
        Path::new("bin.js"),
        [Some(&before), Some(&after)],
        far_deadline(),
    )
    .expect("diff mode change");

    assert_eq!(output, "diff --git a/bin.js b/bin.js\nold mode 100644\nnew mode 100755\n");
}

#[test]
fn diff_generation_keeps_a_missing_final_newline_change() {
    let before = DiffFile { contents: b"one\r\n".to_vec(), is_symlink: false, mode: "100644" };
    let after = DiffFile { contents: b"one".to_vec(), is_symlink: false, mode: "100644" };
    let mut output = String::new();

    append_changed_file_diff(
        &mut output,
        Path::new("eol.txt"),
        [Some(&before), Some(&after)],
        far_deadline(),
    )
    .expect("diff final newline change");

    assert!(output.contains(r"\ No newline at end of file"), "{output}");
}

#[test]
fn diff_generation_accepts_two_small_edits_far_apart() {
    let before = (0..3_000).fold(String::new(), |mut text, index| {
        writeln!(text, "line {index}").expect("write to a string");
        text
    });
    let after = before
        .replacen("line 0\n", "edited first\n", 1)
        .replacen("line 2999\n", "edited last\n", 1);
    let before = DiffFile { contents: before.into_bytes(), is_symlink: false, mode: "100644" };
    let after = DiffFile { contents: after.into_bytes(), is_symlink: false, mode: "100644" };
    let mut output = String::new();

    append_changed_file_diff(
        &mut output,
        Path::new("bundle.js"),
        [Some(&before), Some(&after)],
        far_deadline(),
    )
    .expect("two small edits are cheap to diff");

    assert!(output.contains("+edited first"), "{output}");
    assert!(output.contains("+edited last"), "{output}");
}

#[test]
fn diff_generation_after_the_deadline_still_applies() {
    let before = (0..1_000).fold(String::new(), |mut text, index| {
        writeln!(text, "line {index}").expect("write to a string");
        text
    });
    let after = before
        .lines()
        .rev()
        .fold(String::new(), |mut text, line| {
            writeln!(text, "{line}").expect("write to a string");
            text
        });
    let target = tempfile::tempdir().expect("target dir");
    std::fs::write(target.path().join("reordered.js"), &before).expect("write original");
    let before = DiffFile { contents: before.into_bytes(), is_symlink: false, mode: "100644" };
    let after_file =
        DiffFile { contents: after.clone().into_bytes(), is_symlink: false, mode: "100644" };
    let mut output = String::new();

    append_changed_file_diff(
        &mut output,
        Path::new("reordered.js"),
        [Some(&before), Some(&after_file)],
        std::time::Instant::now(),
    )
    .expect("diff after the deadline");
    let patch_file = target.path().join("change.patch");
    std::fs::write(&patch_file, output).expect("write patch");
    crate::apply_patch_to_dir(target.path(), &patch_file).expect("apply coarse patch");

    assert!(
        std::fs::read_to_string(target.path().join("reordered.js")).expect("read patched") == after,
        "the patched file is not the reordered one",
    );
}

fn far_deadline() -> std::time::Instant {
    std::time::Instant::now() + std::time::Duration::from_secs(60)
}
