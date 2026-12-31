use super::{
    PatchCommitError,
    PatchCommitFs,
    PkgFilesForDiff,
    RealPatchCommitFs,
    diff_folders,
    normalize_diff_output,
    prepare_pkg_files_for_diff_with_fs,
    remove_existing_temp_dir_with_fs,
    safe_package_file_path,
    temporary_filtered_dir,
};
use diffy::patch_set::{
    FileOperation,
    ParseOptions,
    PatchSet,
};
use pnpm_fs::LinkFailure;
use pretty_assertions::assert_eq;
use std::{
    cell::Cell,
    fs,
    io,
    path::Path,
};
use tempfile::tempdir;

#[cfg(unix)]
use super::diff_output::DiffTempFile;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[test]
fn patch_commit_diff_dirs_strips_absolute_temp_paths() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::write(before.path().join("index.js"), "module.exports = false\n").unwrap();
    fs::write(after.path().join("index.js"), "module.exports = true\n").unwrap();

    let diff = diff_folders(before.path(), after.path()).expect("diff dirs");

    assert!(diff.contains("diff --git a/index.js b/index.js"), "diff: {diff}");
    assert!(!diff.contains(&before.path().display().to_string()), "diff: {diff}");
    assert!(!diff.contains(&after.path().display().to_string()), "diff: {diff}");
}

#[test]
fn patch_commit_in_process_creates_and_applies_text_file_patches() {
    use crate::apply_patch_to_dir;

    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::create_dir_all(before.path().join("nested")).unwrap();
    fs::create_dir_all(after.path().join("nested")).unwrap();
    fs::write(before.path().join("index.js"), "module.exports = false\n").unwrap();
    fs::write(after.path().join("index.js"), "module.exports = true\n").unwrap();
    fs::write(before.path().join("removed.js"), "remove me\n").unwrap();
    fs::write(
        after
            .path()
            .join("nested")
            .join("added.js"),
        "add me\n",
    )
    .unwrap();

    let diff =
        super::diff_wasm::diff_folders_in_process(before.path(), after.path()).expect("diff dirs");
    let target = tempdir().expect("target dir");
    fs::create_dir_all(target.path().join("nested")).unwrap();
    fs::write(target.path().join("index.js"), "module.exports = false\n").unwrap();
    fs::write(target.path().join("removed.js"), "remove me\n").unwrap();
    let patch_file = target.path().join("patch.patch");
    fs::write(&patch_file, diff).unwrap();

    apply_patch_to_dir(target.path(), &patch_file).expect("apply generated patch");

    assert_eq!(
        fs::read_to_string(target.path().join("index.js")).unwrap(),
        "module.exports = true\n",
    );
    assert!(
        !target
            .path()
            .join("removed.js")
            .exists(),
    );
    assert_eq!(
        fs::read_to_string(
            target
                .path()
                .join("nested")
                .join("added.js")
        )
        .unwrap(),
        "add me\n",
    );
}

#[test]
fn patch_commit_in_process_rejects_binary_file_patches() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::write(before.path().join("asset.bin"), b"before\0").unwrap();
    fs::write(after.path().join("asset.bin"), b"after\0").unwrap();

    let error = super::diff_wasm::diff_folders_in_process(before.path(), after.path())
        .expect_err("binary patches need the git binary diff format");

    assert!(matches!(
        error,
        super::PatchCommitError::UnsupportedFile {
            path,
            reason: "binary files cannot be patched in WebContainers",
        } if path == "asset.bin"
    ));
}

#[test]
fn patch_commit_in_process_rejects_files_with_too_many_lines() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    let lines = "line\n".repeat(super::diff_wasm::MAX_DIFF_LINES + 1);
    fs::write(before.path().join("large.txt"), "original\n").unwrap();
    fs::write(after.path().join("large.txt"), lines).unwrap();

    let error = super::diff_wasm::diff_folders_in_process(before.path(), after.path())
        .expect_err("large line counts exceed the WebContainer diff limit");

    assert!(matches!(
        error,
        super::PatchCommitError::UnsupportedFile {
            path,
            reason: "files with more than 100000 lines cannot be patched in WebContainers",
        } if path == "large.txt"
    ));
}

#[test]
fn patch_commit_in_process_allows_small_changes_beside_unchanged_large_files() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    let lines = "line\n".repeat(super::diff_wasm::MAX_DIFF_LINES + 1);
    fs::write(before.path().join("large.txt"), &lines).unwrap();
    fs::write(after.path().join("large.txt"), lines).unwrap();
    fs::write(before.path().join("small.txt"), "before\n").unwrap();
    fs::write(after.path().join("small.txt"), "after\n").unwrap();

    let diff = super::diff_wasm::diff_folders_in_process(before.path(), after.path())
        .expect("unchanged large files do not count toward the line limit");

    assert!(diff.contains("diff --git a/small.txt b/small.txt"), "diff: {diff}");
    assert!(!diff.contains("large.txt"), "diff: {diff}");
}

#[cfg(unix)]
#[test]
fn patch_commit_in_process_rejects_control_characters_in_file_names() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::write(after.path().join("tab\tname.js"), "text\n").unwrap();

    let error = super::diff_wasm::diff_folders_in_process(before.path(), after.path())
        .expect_err("control characters make patch paths ambiguous");

    assert!(matches!(
        error,
        super::PatchCommitError::UnsupportedFile {
            path,
            reason: "file names containing control characters or backslashes cannot be patched in WebContainers",
        } if path == "tab\tname.js"
    ));
}

#[cfg(unix)]
#[test]
fn patch_commit_in_process_rejects_backslashes_in_file_names() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::write(after.path().join(r"back\slash.js"), "text\n").unwrap();

    let error = super::diff_wasm::diff_folders_in_process(before.path(), after.path())
        .expect_err("backslashes must not become path separators");

    assert!(matches!(
        error,
        super::PatchCommitError::UnsupportedFile {
            path,
            reason: "file names containing control characters or backslashes cannot be patched in WebContainers",
        } if path == r"back\slash.js"
    ));
}

#[cfg(unix)]
#[test]
fn patch_commit_in_process_rejects_changed_symlinks() {
    use std::os::unix::fs::symlink;

    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    symlink("before.js", before.path().join("link.js")).unwrap();
    symlink("after.js", after.path().join("link.js")).unwrap();

    let error = super::diff_wasm::diff_folders_in_process(before.path(), after.path())
        .expect_err("changed symlinks are unsupported in WebContainers");

    assert!(matches!(
        error,
        super::PatchCommitError::UnsupportedFile {
            path,
            reason: "symbolic links cannot be patched in WebContainers",
        } if path == "link.js"
    ));
}

#[cfg(unix)]
#[test]
fn patch_commit_in_process_applies_binary_file_mode_only_changes() {
    use crate::apply_patch_to_dir;
    use std::os::unix::fs::PermissionsExt as _;

    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    let binary = b"\0\xffbinary";
    fs::write(before.path().join("asset.bin"), binary).unwrap();
    fs::write(after.path().join("asset.bin"), binary).unwrap();
    fs::set_permissions(after.path().join("asset.bin"), fs::Permissions::from_mode(0o755)).unwrap();

    let diff =
        super::diff_wasm::diff_folders_in_process(before.path(), after.path()).expect("diff dirs");
    let target = tempdir().expect("target dir");
    let target_file = target.path().join("asset.bin");
    fs::write(&target_file, binary).unwrap();
    let patch_file = target.path().join("patch.patch");
    fs::write(&patch_file, diff).unwrap();

    apply_patch_to_dir(target.path(), &patch_file).expect("apply mode-only patch");

    assert_eq!(fs::read(&target_file).unwrap(), binary);
    assert_eq!(
        fs::metadata(target_file)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755,
    );
}

#[test]
fn patch_commit_diff_dirs_supports_non_ascii_paths() {
    let root = tempdir().expect("root dir");
    let before = root.path().join("이전");
    let after = root.path().join("이후");
    fs::create_dir(&before).unwrap();
    fs::create_dir(&after).unwrap();
    fs::write(before.join("index.js"), "module.exports = false\n").unwrap();
    fs::write(after.join("index.js"), "module.exports = true\n").unwrap();

    let diff = diff_folders(&before, &after).expect("diff dirs");

    assert!(diff.contains("diff --git a/index.js b/index.js"), "diff: {diff}");
    assert!(!diff.contains(&before.display().to_string()), "diff: {diff}");
    assert!(!diff.contains(&after.display().to_string()), "diff: {diff}");
}

#[test]
fn patch_commit_diff_dirs_filters_ds_store_diffs() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::create_dir_all(before.path().join("sub")).unwrap();
    fs::create_dir_all(after.path().join("sub")).unwrap();
    fs::write(before.path().join(".DS_Store"), "before").unwrap();
    fs::write(after.path().join(".DS_Store"), "after").unwrap();
    fs::write(before.path().join("sub/.DS_Store"), "before").unwrap();
    fs::write(after.path().join("sub/.DS_Store"), "after").unwrap();

    let diff = diff_folders(before.path(), after.path()).expect("diff dirs");

    assert!(!diff.contains(".DS_Store"), "diff: {diff}");
}

#[test]
fn patch_commit_diff_dirs_ignores_binary_ds_store_files() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::write(before.path().join(".DS_Store"), [0, 1]).unwrap();
    fs::write(after.path().join(".DS_Store"), [0, 2]).unwrap();
    fs::write(before.path().join("index.js"), "before\n").unwrap();
    fs::write(after.path().join("index.js"), "after\n").unwrap();

    let diff = diff_folders(before.path(), after.path()).expect("diff dirs");

    assert!(diff.contains("index.js"), "diff: {diff}");
    assert!(!diff.contains(".DS_Store"), "diff: {diff}");
}

#[test]
fn patch_commit_diff_dirs_keeps_files_whose_names_contain_ds_store() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::write(before.path().join("foo.DS_Store.js"), "before\n").unwrap();
    fs::write(after.path().join("foo.DS_Store.js"), "after\n").unwrap();

    let diff = diff_folders(before.path(), after.path()).expect("diff dirs");

    assert!(diff.contains("foo.DS_Store.js"), "diff: {diff}");
}

#[test]
fn patch_commit_diff_dirs_accepts_paths_that_start_with_dash() {
    let tmp = tempdir().expect("temp dir");
    let before = tmp.path().join("-before");
    let after = tmp.path().join("-after");
    fs::create_dir(&before).unwrap();
    fs::create_dir(&after).unwrap();
    fs::write(before.join("index.js"), "before\n").unwrap();
    fs::write(after.join("index.js"), "after\n").unwrap();

    let diff = diff_folders(&before, &after).expect("diff dirs");

    assert!(diff.contains("diff --git a/index.js b/index.js"), "diff: {diff}");
}

#[cfg(unix)]
#[test]
fn patch_commit_diff_temp_files_are_owner_only() {
    let temp_file = DiffTempFile::new("stdout").expect("diff temp file");

    let mode = fs::metadata(&temp_file.path)
        .expect("diff temp metadata")
        .permissions()
        .mode();

    assert_eq!(mode & 0o777, 0o600);
}

/// Prepare `edit_dir` against an empty original package, so that every file
/// in it counts as added.
fn prepare_added_pkg_files(
    edit_dir: &Path,
    fs_ops: &impl PatchCommitFs,
) -> Result<PkgFilesForDiff, PatchCommitError> {
    let original = tempdir().expect("original dir");
    prepare_pkg_files_for_diff_with_fs(edit_dir, original.path(), fs_ops)
}

#[test]
fn patch_commit_prepare_pkg_files_for_diff_honors_files_field() {
    let edit_dir = tempdir().expect("edit dir");
    fs::write(
        edit_dir.path().join("package.json"),
        r#"{"name":"pkg","version":"1.0.0","files":["index.js"]}"#,
    )
    .unwrap();
    fs::write(edit_dir.path().join("index.js"), "included\n").unwrap();
    fs::write(edit_dir.path().join("ignore.txt"), "excluded\n").unwrap();

    let filtered =
        prepare_added_pkg_files(edit_dir.path(), &RealPatchCommitFs).expect("prepare files");
    let PkgFilesForDiff::Temporary(path) = filtered else {
        panic!("files field should require a temporary filtered dir");
    };

    assert!(path.join("index.js").is_file());
    assert!(path.join("package.json").is_file());
    assert!(!path.join("ignore.txt").exists());

    fs::remove_dir_all(path).unwrap();
}

#[test]
fn patch_commit_prepare_pkg_files_for_diff_creates_nested_parent_dirs() {
    let edit_dir = tempdir().expect("edit dir");
    fs::write(
        edit_dir.path().join("package.json"),
        r#"{"name":"pkg","version":"1.0.0","files":["lib/index.js"]}"#,
    )
    .unwrap();
    fs::create_dir(edit_dir.path().join("lib")).unwrap();
    fs::write(edit_dir.path().join("lib/index.js"), "included\n").unwrap();
    fs::write(edit_dir.path().join("ignore.txt"), "excluded\n").unwrap();

    let filtered =
        prepare_added_pkg_files(edit_dir.path(), &RealPatchCommitFs).expect("prepare files");
    let PkgFilesForDiff::Temporary(path) = filtered else {
        panic!("files field should require a temporary filtered dir");
    };

    assert_eq!(fs::read_to_string(path.join("lib/index.js")).unwrap(), "included\n");
    assert!(!path.join("ignore.txt").exists());

    fs::remove_dir_all(path).unwrap();
}

#[test]
fn patch_commit_prepare_pkg_files_for_diff_reports_nested_parent_create_errors() {
    let edit_dir = tempdir().expect("edit dir");
    fs::write(
        edit_dir.path().join("package.json"),
        r#"{"name":"pkg","version":"1.0.0","files":["lib/index.js"]}"#,
    )
    .unwrap();
    fs::create_dir(edit_dir.path().join("lib")).unwrap();
    fs::write(edit_dir.path().join("lib/index.js"), "included\n").unwrap();
    fs::write(edit_dir.path().join("ignore.txt"), "excluded\n").unwrap();

    let err = prepare_added_pkg_files(
        edit_dir.path(),
        &CreateDirErrorFs { fail_on: "lib", created_dirs: Cell::new(0) },
    )
    .expect_err("nested parent creation should fail");

    assert!(matches!(err, PatchCommitError::CreateTempDir { .. }));
}

/// The filtered tree is scratch for `git diff`, so every failure but a
/// path error is answered with a copy.
#[test]
fn patch_commit_prepare_pkg_files_for_diff_copies_what_the_filesystem_will_not_link() {
    for failure in LinkFailure::ALL {
        let edit_dir = tempdir().expect("edit dir");
        fs::write(
            edit_dir.path().join("package.json"),
            r#"{"name":"pkg","version":"1.0.0","files":["index.js"]}"#,
        )
        .unwrap();
        fs::write(edit_dir.path().join("index.js"), "included\n").unwrap();
        fs::write(edit_dir.path().join("ignore.txt"), "excluded\n").unwrap();
        let fs_ops = FailingLinkFs::new(failure);

        let prepared = prepare_added_pkg_files(edit_dir.path(), &fs_ops);

        if failure == LinkFailure::Path {
            let err = prepared.expect_err("a path error is not answered with a copy");
            assert!(matches!(err, PatchCommitError::LinkFile { .. }), "{err:?}");
            assert!(!fs_ops.copied.get(), "{failure:?}: nothing is copied");
            continue;
        }
        let PkgFilesForDiff::Temporary(path) = prepared.expect("prepare files by copying") else {
            panic!("package files should be prepared in a temporary filtered dir");
        };
        assert!(fs_ops.copied.get(), "{failure:?}: the file is copied");
        assert_eq!(fs::read_to_string(path.join("index.js")).unwrap(), "included\n");
        assert!(!path.join("ignore.txt").exists());
        fs::remove_dir_all(path).unwrap();
    }
}

#[cfg(any(unix, windows))]
#[test]
fn patch_commit_prepare_pkg_files_for_diff_preserves_symlinks_on_copy_fallback() {
    let edit_dir = tempdir().expect("edit dir");
    fs::write(
        edit_dir.path().join("package.json"),
        r#"{"name":"pkg","version":"1.0.0","main":"link.js","files":["index.js"]}"#,
    )
    .unwrap();
    fs::write(edit_dir.path().join("index.js"), "target content\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("index.js", edit_dir.path().join("link.js")).unwrap();
    #[cfg(windows)]
    match std::os::windows::fs::symlink_file("index.js", edit_dir.path().join("link.js")) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => return,
        Err(err) => panic!("failed to create test symlink: {err}"),
    }

    let fs_ops = FailingLinkFs::new(LinkFailure::CrossDevice);
    let prepared = prepare_added_pkg_files(edit_dir.path(), &fs_ops)
        .expect("prepare files with copy fallback");
    let PkgFilesForDiff::Temporary(path) = prepared else {
        panic!("package files should be prepared in a temporary filtered dir");
    };

    let link_meta = fs::symlink_metadata(path.join("link.js")).unwrap();
    assert!(link_meta.file_type().is_symlink(), "link.js must remain a symlink");
    assert_eq!(fs::read_link(path.join("link.js")).unwrap(), Path::new("index.js"));
    fs::remove_dir_all(path).unwrap();
}

#[test]
fn patch_commit_prepare_pkg_files_for_diff_reports_error_when_hard_link_and_copy_fail() {
    let edit_dir = tempdir().expect("edit dir");
    fs::write(
        edit_dir.path().join("package.json"),
        r#"{"name":"pkg","version":"1.0.0","files":["index.js"]}"#,
    )
    .unwrap();
    fs::write(edit_dir.path().join("index.js"), "included\n").unwrap();
    fs::write(edit_dir.path().join("ignore.txt"), "excluded\n").unwrap();

    let fs_ops = FailingLinkFs { copy_fails: true, ..FailingLinkFs::new(LinkFailure::Denied) };
    let err = prepare_added_pkg_files(edit_dir.path(), &fs_ops)
        .expect_err("hard link and copy creation should fail");

    assert!(matches!(err, PatchCommitError::LinkFile { .. }));
}

/// `safe_package_file_path` is patch-commit's defense-in-depth guard
/// against a packlist entry that escapes the source dir. It is unit-tested
/// directly because the packlist filters escaping `main` / `bin`
/// fields upstream, so the integration path below never
/// surfaces one.
#[test]
fn safe_package_file_path_rejects_paths_that_escape_source() {
    for path in ["../secret.js", "a/../../secret.js", "nested/../../escape.js"] {
        assert!(
            matches!(
                safe_package_file_path(path),
                Err(PatchCommitError::InvalidPackageFilePath { .. })
            ),
            "{path} should be rejected",
        );
    }
    assert!(safe_package_file_path("lib/index.js").is_ok());
}

#[test]
fn patch_commit_prepare_pkg_files_for_diff_drops_escaping_main_field() {
    // A `main` pointing outside the package (`../secret.js`) is filtered
    // by the packlist, so the prepared diff view is built without it and
    // never hard-links the out-of-tree file.
    let root = tempdir().expect("root dir");
    let edit_dir = root.path().join("edit");
    fs::create_dir(&edit_dir).expect("create edit dir");
    fs::write(
        edit_dir.join("package.json"),
        r#"{"name":"pkg","version":"1.0.0","main":"../secret.js","files":["index.js"]}"#,
    )
    .unwrap();
    fs::write(edit_dir.join("index.js"), "included\n").unwrap();
    fs::write(root.path().join("secret.js"), "outside\n").unwrap();

    let prepared = prepare_added_pkg_files(&edit_dir, &RealPatchCommitFs).expect("prepare files");
    let PkgFilesForDiff::Temporary(path) = prepared else {
        panic!("package files should be prepared in a temporary filtered dir");
    };
    assert!(path.join("index.js").exists());
    assert!(!path.join("secret.js").exists(), "the escaping main must not be materialized");
}

#[test]
fn patch_commit_prepare_pkg_files_for_diff_uses_filtered_view_when_packlist_matches_all_files() {
    let edit_dir = tempdir().expect("edit dir");
    fs::write(edit_dir.path().join("package.json"), r#"{"name":"pkg","version":"1.0.0"}"#).unwrap();
    fs::write(edit_dir.path().join("index.js"), "included\n").unwrap();

    let filtered =
        prepare_added_pkg_files(edit_dir.path(), &RealPatchCommitFs).expect("prepare files");
    let PkgFilesForDiff::Temporary(path) = filtered else {
        panic!("package files should be prepared in a temporary filtered dir");
    };

    assert_eq!(path, temporary_filtered_dir(edit_dir.path()));
    assert_eq!(fs::read_to_string(path.join("index.js")).unwrap(), "included\n");
    fs::remove_dir_all(path).unwrap();
}

#[test]
fn patch_commit_diff_dirs_returns_empty_for_equal_dirs() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::write(before.path().join("index.js"), "module.exports = true\n").unwrap();
    fs::write(after.path().join("index.js"), "module.exports = true\n").unwrap();

    let diff = diff_folders(before.path(), after.path()).expect("diff dirs");

    assert_eq!(diff, "");
}

#[test]
fn patch_commit_diff_dirs_keeps_the_missing_final_newline_of_the_last_file() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::write(after.path().join("version.json"), r#""1.2.3""#).unwrap();

    let diff = diff_folders(before.path(), after.path()).expect("diff dirs");

    assert!(diff.ends_with("+\"1.2.3\"\n\\ No newline at end of file\n"), "diff: {diff}");
}

#[test]
fn patch_commit_diff_normalization_leaves_hunk_content_untouched() {
    let diff = "\
diff --git a/tmp/before/index.js b/tmp/after/index.js
index 123..456 100644
--- a/tmp/before/index.js
+++ b/tmp/after/index.js
@@ -1 +1 @@
-console.log(\"/tmp/before/ must stay in content\")
+console.log(\"/tmp/after/ must stay in content\")
--- /tmp/before/ also stays when content resembles a file header
+++ /tmp/after/ also stays when content resembles a file header
";

    let normalized = normalize_diff_output(diff, "/tmp/before", "/tmp/after");

    assert!(normalized.contains("diff --git a/index.js b/index.js"), "{normalized}");
    assert!(normalized.contains("--- a/index.js"), "{normalized}");
    assert!(normalized.contains("+++ b/index.js"), "{normalized}");
    assert!(normalized.contains(r#"-console.log("/tmp/before/ must stay in content")"#));
    assert!(normalized.contains(r#"+console.log("/tmp/after/ must stay in content")"#));
    assert!(normalized.contains("--- /tmp/before/ also stays"));
    assert!(normalized.contains("+++ /tmp/after/ also stays"));
}

#[test]
fn patch_commit_diff_dirs_strips_temp_paths_from_deleted_files() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::write(before.path().join("index.js"), "module.exports = true\n").unwrap();
    fs::write(after.path().join("index.js"), "module.exports = true\n").unwrap();
    fs::write(before.path().join("readme.md"), "# readme\n").unwrap();

    let diff = diff_folders(before.path(), after.path()).expect("diff dirs");

    assert!(diff.contains("diff --git a/readme.md b/readme.md\n"), "diff: {diff}");
    assert!(diff.contains("deleted file mode 100644\n"), "diff: {diff}");
    assert!(!diff.contains(&before.path().display().to_string()), "diff: {diff}");
}

#[test]
fn patch_commit_diff_normalization_keeps_dst_prefix_of_deleted_files() {
    let diff = "\
diff --git a/tmp/before/readme.md b/tmp/before/readme.md
deleted file mode 100644
index 123..000
";

    let normalized = normalize_diff_output(diff, "/tmp/before", "/tmp/after");

    let expected = "\
diff --git a/readme.md b/readme.md
deleted file mode 100644
index 123..000
";
    eprintln!("normalized:\n{normalized}");
    eprintln!("expected:\n{expected}");
    assert_eq!(normalized, expected);
}

#[test]
fn patch_commit_diff_dirs_strips_temp_paths_from_added_files() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::write(before.path().join("index.js"), "module.exports = true\n").unwrap();
    fs::write(after.path().join("index.js"), "module.exports = true\n").unwrap();
    fs::write(after.path().join("added.txt"), "added\n").unwrap();

    let diff = diff_folders(before.path(), after.path()).expect("diff dirs");

    assert!(diff.contains("diff --git a/added.txt b/added.txt\n"), "diff: {diff}");
    assert!(diff.contains("new file mode 100644\n"), "diff: {diff}");
    assert!(diff.contains("+++ b/added.txt\n"), "diff: {diff}");
    assert!(!diff.contains(&after.path().display().to_string()), "diff: {diff}");
}

#[test]
fn patch_commit_diff_normalization_keeps_src_prefix_of_added_files() {
    let diff = "\
diff --git a/tmp/after/added.txt b/tmp/after/added.txt
new file mode 100644
index 000..123
--- /dev/null
+++ b/tmp/after/added.txt
";

    let normalized = normalize_diff_output(diff, "/tmp/before", "/tmp/after");

    let expected = "\
diff --git a/added.txt b/added.txt
new file mode 100644
index 000..123
--- /dev/null
+++ b/added.txt
";
    eprintln!("normalized:\n{normalized}");
    eprintln!("expected:\n{expected}");
    assert_eq!(normalized, expected);
}

/// `apply` reads a patch through `PatchSet` with the same options, so a header that
/// `patch-commit` writes but the parser rejects fails the next install.
#[test]
fn patch_commit_diff_dirs_writes_a_parseable_deleted_file_patch() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::write(before.path().join("readme.md"), "package documentation\n").unwrap();

    let diff = diff_folders(before.path(), after.path()).expect("diff dirs");

    let mut patches = PatchSet::parse(&diff, ParseOptions::gitdiff());
    let patch = patches
        .next()
        .expect("deleted file patch")
        .expect("parse generated patch");
    let FileOperation::Delete(path) = patch.operation().strip_prefix(1) else {
        panic!("expected a file deletion, diff: {diff}");
    };
    assert_eq!(path.as_ref(), "readme.md");
    assert!(patches.next().is_none(), "expected one file patch, diff: {diff}");
}

/// See [`patch_commit_diff_dirs_writes_a_parseable_deleted_file_patch`]. The `+++` marker lets
/// the parser recover the target of an added file even from a malformed `diff --git` header, so
/// the header is asserted here as well.
#[test]
fn patch_commit_diff_dirs_writes_a_parseable_nested_added_file_patch() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::create_dir(after.path().join("docs")).unwrap();
    fs::write(
        after
            .path()
            .join("docs")
            .join("readme.md"),
        "package documentation\n",
    )
    .unwrap();

    let diff = diff_folders(before.path(), after.path()).expect("diff dirs");

    assert_eq!(diff.lines().next(), Some("diff --git a/docs/readme.md b/docs/readme.md"));
    let mut patches = PatchSet::parse(&diff, ParseOptions::gitdiff());
    let patch = patches
        .next()
        .expect("added file patch")
        .expect("parse generated patch");
    let FileOperation::Create(path) = patch.operation().strip_prefix(1) else {
        panic!("expected a file creation, diff: {diff}");
    };
    assert_eq!(path.as_ref(), "docs/readme.md");
    assert!(patches.next().is_none(), "expected one file patch, diff: {diff}");
}

#[test]
fn patch_commit_diff_dirs_writes_a_rename_with_package_relative_paths() {
    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    for dir in [before.path(), after.path()] {
        fs::create_dir(dir.join("lib")).unwrap();
    }
    fs::write(before.path().join("lib/a.js"), "module.exports = 1\n").unwrap();
    fs::write(after.path().join("lib/b.js"), "module.exports = 1\n").unwrap();

    let diff = diff_folders(before.path(), after.path()).expect("diff dirs");

    let mut patches = PatchSet::parse(&diff, ParseOptions::gitdiff());
    let patch = patches
        .next()
        .expect("rename patch")
        .expect("parse generated patch");
    let FileOperation::Rename { from, to } = patch.operation() else {
        panic!("expected a rename, diff: {diff}");
    };
    assert_eq!((from.as_ref(), to.as_ref()), ("lib/a.js", "lib/b.js"));
    assert!(patches.next().is_none(), "expected one file patch, diff: {diff}");
}

#[test]
fn patch_commit_diff_dirs_reports_git_errors() {
    let tmp = tempdir().expect("temp dir");

    let err = diff_folders(&tmp.path().join("missing-a"), &tmp.path().join("missing-b"))
        .expect_err("missing dirs should fail");

    assert!(matches!(err, PatchCommitError::DiffFailed { .. }));
}

#[test]
fn patch_commit_remove_existing_temp_dir_removes_existing_dir() {
    let tmp = tempdir().expect("temp dir");
    let temp_dir = tmp.path().join("filtered");
    fs::create_dir(&temp_dir).expect("create temp dir");

    remove_existing_temp_dir_with_fs(&temp_dir, &RealPatchCommitFs).expect("remove temp dir");

    assert!(!temp_dir.exists(), "temp dir should be removed");
}

#[test]
fn patch_commit_remove_existing_temp_dir_reports_remove_errors() {
    let tmp = tempdir().expect("temp dir");
    let temp_dir = tmp.path().join("filtered");
    fs::create_dir(&temp_dir).expect("create temp dir");

    let err = remove_existing_temp_dir_with_fs(&temp_dir, &RemoveDirErrorFs)
        .expect_err("remove error should be reported");

    assert!(matches!(err, PatchCommitError::RemoveTempDir { .. }));
}

#[cfg(unix)]
#[test]
fn patch_commit_remove_existing_temp_dir_rejects_symlinked_temp_dir() {
    let tmp = tempdir().expect("temp dir");
    let outside = tmp.path().join("outside");
    let temp_dir = tmp.path().join("filtered");
    fs::create_dir(&outside).expect("create outside dir");
    fs::write(outside.join("sentinel"), "keep").expect("write outside sentinel");
    std::os::unix::fs::symlink(&outside, &temp_dir).expect("symlink temp dir");

    let err = remove_existing_temp_dir_with_fs(&temp_dir, &RealPatchCommitFs)
        .expect_err("symlinked temp dir should be rejected");

    assert!(matches!(err, PatchCommitError::UnsafeTempDir { .. }));
    assert_eq!(fs::read_to_string(outside.join("sentinel")).unwrap(), "keep");
}

struct CreateDirErrorFs {
    fail_on: &'static str,
    created_dirs: Cell<usize>,
}

impl PatchCommitFs for CreateDirErrorFs {
    fn symlink_metadata(&self, path: &Path) -> io::Result<fs::Metadata> {
        fs::symlink_metadata(path)
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        if path.ends_with(self.fail_on) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "blocked create_dir_all"));
        }
        self.created_dirs.set(self.created_dirs.get() + 1);
        fs::create_dir_all(path)
    }

    fn hard_link(&self, source: &Path, target: &Path) -> io::Result<()> {
        fs::hard_link(source, target)
    }

    fn copy(&self, source: &Path, target: &Path) -> io::Result<u64> {
        fs::copy(source, target)
    }

    fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        match fs::remove_dir_all(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

/// Hardlinks fail as `failure` says; copies are the real ones, counted,
/// unless `copy_fails`.
struct FailingLinkFs {
    failure: LinkFailure,
    copy_fails: bool,
    copied: Cell<bool>,
}

impl FailingLinkFs {
    fn new(failure: LinkFailure) -> Self {
        FailingLinkFs { failure, copy_fails: false, copied: Cell::new(false) }
    }
}

impl PatchCommitFs for FailingLinkFs {
    fn symlink_metadata(&self, path: &Path) -> io::Result<fs::Metadata> {
        fs::symlink_metadata(path)
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path)
    }

    fn hard_link(&self, _source: &Path, _target: &Path) -> io::Result<()> {
        Err(self.failure.sample_error())
    }

    fn copy(&self, source: &Path, target: &Path) -> io::Result<u64> {
        self.copied.set(true);
        if self.copy_fails {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "blocked copy"));
        }
        RealPatchCommitFs.copy(source, target)
    }

    fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        match fs::remove_dir_all(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

struct RemoveDirErrorFs;

impl PatchCommitFs for RemoveDirErrorFs {
    fn symlink_metadata(&self, path: &Path) -> io::Result<fs::Metadata> {
        fs::symlink_metadata(path)
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path)
    }

    fn hard_link(&self, source: &Path, target: &Path) -> io::Result<()> {
        fs::hard_link(source, target)
    }

    fn copy(&self, source: &Path, target: &Path) -> io::Result<u64> {
        fs::copy(source, target)
    }

    fn remove_dir_all(&self, _path: &Path) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "blocked remove_dir_all"))
    }
}

#[test]
#[expect(clippy::cast_possible_truncation, reason = "a value modulo 256 fits in a byte")]
fn patch_commit_diff_dirs_emits_binary_patch_that_round_trips() {
    use crate::apply_patch_to_dir;

    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    let original: Vec<u8> = (0..768u32)
        .map(|i| (i % 256) as u8)
        .collect();
    let mut patched = Vec::with_capacity(original.len() + 2);
    patched.extend_from_slice(&original[..400]);
    patched.extend_from_slice(b"\xde\xad\xbe\xefPATCHED");
    patched.extend_from_slice(&original[400..]);
    fs::write(before.path().join("asset.bin"), &original).expect("write original");
    fs::write(after.path().join("asset.bin"), &patched).expect("write patched");
    fs::write(before.path().join("index.js"), "module.exports = false\n").expect("write text");
    fs::write(after.path().join("index.js"), "module.exports = true\n").expect("write text");

    let diff = diff_folders(before.path(), after.path()).expect("diff dirs");
    assert!(diff.contains("GIT binary patch"), "diff: {diff}");

    // The generated patch applies to a copy of the before tree and yields
    // the after tree, byte for byte.
    let target = tempdir().expect("target dir");
    fs::write(target.path().join("asset.bin"), &original).expect("write target original");
    fs::write(target.path().join("index.js"), "module.exports = false\n")
        .expect("write target text");
    let patch_file = target.path().join("patch.patch");
    fs::write(&patch_file, &diff).expect("write patch file");
    apply_patch_to_dir(target.path(), &patch_file).expect("apply generated patch");
    assert_eq!(fs::read(target.path().join("asset.bin")).expect("read patched asset"), patched);
    assert_eq!(
        fs::read(target.path().join("index.js")).expect("read patched text"),
        b"module.exports = true\n".as_slice(),
    );
}

#[test]
fn patch_commit_diff_dirs_binary_create_and_delete_round_trip() {
    use crate::apply_patch_to_dir;

    let before = tempdir().expect("before dir");
    let after = tempdir().expect("after dir");
    fs::write(before.path().join("gone.bin"), b"\x00\x01deleted").expect("write deleted");
    fs::write(after.path().join("fresh.bin"), b"created\x00data").expect("write created");

    let diff = diff_folders(before.path(), after.path()).expect("diff dirs");

    let target = tempdir().expect("target dir");
    fs::write(target.path().join("gone.bin"), b"\x00\x01deleted").expect("write target deleted");
    let patch_file = target.path().join("patch.patch");
    fs::write(&patch_file, &diff).expect("write patch file");
    apply_patch_to_dir(target.path(), &patch_file).expect("apply generated patch");
    assert!(!target.path().join("gone.bin").exists(), "deleted file should be gone");
    assert_eq!(
        fs::read(target.path().join("fresh.bin")).expect("read created"),
        b"created\x00data".as_slice(),
    );
}

fn apply_in_process_diff(name: &str, before: Option<&str>, after: Option<&str>) -> Option<String> {
    use crate::apply_patch_to_dir;

    let [before_dir, after_dir, target] = [(); 3].map(|()| tempdir().expect("temporary directory"));
    for (dir, contents) in [(&before_dir, before), (&after_dir, after), (&target, before)] {
        if let Some(contents) = contents {
            fs::write(dir.path().join(name), contents).unwrap();
        }
    }
    let diff = super::diff_wasm::diff_folders_in_process(before_dir.path(), after_dir.path())
        .expect("diff dirs");
    let patch_file = target.path().join("change.patch");
    fs::write(&patch_file, diff).unwrap();
    apply_patch_to_dir(target.path(), &patch_file).expect("apply generated patch");
    fs::read_to_string(target.path().join(name)).ok()
}

#[test]
fn patch_commit_in_process_diffs_reordered_lines_within_its_deadline() {
    let lines: Vec<_> = (0..100_000)
        .map(|index| format!("line {index}\n"))
        .collect();
    let before = lines.concat();
    let after: String = lines
        .iter()
        .rev()
        .map(String::as_str)
        .collect();

    let started = std::time::Instant::now();
    let patched = apply_in_process_diff("reordered.js", Some(&before), Some(&after));

    assert!(
        patched.as_deref() == Some(after.as_str()),
        "the patched file is not the reordered one",
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "{:?}", started.elapsed());
}

#[test]
fn patch_commit_in_process_adds_and_deletes_large_files() {
    let contents = "line\n".repeat(50_000);

    assert!(
        apply_in_process_diff("added.js", None, Some(&contents)).as_deref()
            == Some(contents.as_str()),
        "the added file does not match",
    );
    assert_eq!(apply_in_process_diff("deleted.js", Some(&contents), None), None);
}

#[test]
fn patch_commit_in_process_ends_lines_only_at_lf() {
    for (before, after) in [
        (Some("a\rb\n"), Some("a\rc\n")),
        (None, Some("one\rtwo\n")),
        (Some("x\n"), Some("x\ny\r")),
        (Some("x\r"), Some("y\r")),
    ] {
        assert_eq!(
            apply_in_process_diff("cr.js", before, after).as_deref(),
            after,
            "{before:?} -> {after:?}",
        );
    }
}

#[cfg(unix)]
#[test]
fn patch_commit_in_process_quotes_paths_with_double_quotes() {
    assert_eq!(
        apply_in_process_diff(r#"a"b.js"#, Some("old\n"), Some("new\n")).as_deref(),
        Some("new\n"),
    );
}
