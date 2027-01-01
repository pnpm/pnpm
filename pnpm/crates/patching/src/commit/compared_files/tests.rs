use crate::{
    PkgFilesForDiff,
    diff_folders,
    prepare_pkg_files_for_diff,
};
use pretty_assertions::assert_eq;
use std::{
    fs,
    path::Path,
};
use tempfile::tempdir;

fn write_package(root: &Path, files: &[(&str, &str)]) {
    for (path, contents) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().expect("file has a parent")).expect("create parent dir");
        fs::write(path, contents).expect("write package file");
    }
}

#[test]
fn patch_commit_diff_records_only_the_edits_to_files_the_package_does_not_list() {
    let manifest = r#"{"name":"pkg","version":"1.0.0","files":["index.js"]}"#;
    let original = tempdir().expect("original dir");
    write_package(
        original.path(),
        &[
            ("package.json", manifest),
            ("index.js", "listed\n"),
            ("CHANGELOG.md", "untouched\n"),
            ("lib/edited.js", "before\n"),
            ("lib/removed.js", "removed\n"),
            ("lib/replaced", "a file\n"),
        ],
    );
    let edit_dir = tempdir().expect("edit dir");
    write_package(
        edit_dir.path(),
        &[
            ("package.json", manifest),
            ("index.js", "listed\n"),
            ("CHANGELOG.md", "untouched\n"),
            ("lib/edited.js", "after\n"),
            ("lib/replaced/added.js", "added\n"),
            ("lib/added.js", "added\n"),
            (".idea/workspace.xml", "added\n"),
        ],
    );

    let PkgFilesForDiff::Temporary(prepared) =
        prepare_pkg_files_for_diff(edit_dir.path(), original.path()).expect("prepare files")
    else {
        panic!("package files should be prepared in a temporary filtered dir");
    };
    let diff = diff_folders(original.path(), &prepared).expect("diff dirs");
    fs::remove_dir_all(prepared).unwrap();

    eprintln!("DIFF:\n{diff}");
    let headers: Vec<&str> = diff
        .lines()
        .filter(|line| line.starts_with("diff --git ") || line.contains("file mode"))
        .collect();
    assert_eq!(
        headers,
        [
            "diff --git a/lib/edited.js b/lib/edited.js",
            "diff --git a/lib/removed.js b/lib/removed.js",
            "deleted file mode 100644",
            "diff --git a/lib/replaced b/lib/replaced",
            "deleted file mode 100644",
        ],
    );
    assert!(diff.contains("-before\n+after\n"));
}

#[test]
fn patch_commit_diff_records_an_edit_to_a_shipped_npmrc_but_not_an_added_one() {
    let manifest = r#"{"name":"pkg","version":"1.0.0"}"#;
    let original = tempdir().expect("original dir");
    write_package(original.path(), &[("package.json", manifest), (".npmrc", "before=1\n")]);
    let edit_dir = tempdir().expect("edit dir");
    write_package(
        edit_dir.path(),
        &[("package.json", manifest), (".npmrc", "after=1\n"), ("lib/.npmrc", "added=1\n")],
    );

    let PkgFilesForDiff::Temporary(prepared) =
        prepare_pkg_files_for_diff(edit_dir.path(), original.path()).expect("prepare files")
    else {
        panic!("package files should be prepared in a temporary filtered dir");
    };
    let diff = diff_folders(original.path(), &prepared).expect("diff dirs");
    fs::remove_dir_all(prepared).unwrap();

    eprintln!("DIFF:\n{diff}");
    assert!(diff.contains("diff --git a/.npmrc b/.npmrc\n"));
    assert!(diff.contains("-before=1\n+after=1\n"));
    assert!(!diff.contains("added=1"));
}

#[test]
fn patch_commit_prepare_pkg_files_for_diff_takes_a_file_renamed_to_another_case_once() {
    let manifest = r#"{"name":"pkg","version":"1.0.0","files":["lib"]}"#;
    let original = tempdir().expect("original dir");
    write_package(original.path(), &[("package.json", manifest), ("lib/Index.js", "same\n")]);
    let edit_dir = tempdir().expect("edit dir");
    write_package(edit_dir.path(), &[("package.json", manifest), ("lib/index.js", "same\n")]);

    let PkgFilesForDiff::Temporary(prepared) =
        prepare_pkg_files_for_diff(edit_dir.path(), original.path()).expect("prepare files")
    else {
        panic!("package files should be prepared in a temporary filtered dir");
    };
    let names: Vec<_> = fs::read_dir(prepared.join("lib"))
        .expect("read prepared lib")
        .map(|entry| entry.expect("read entry"))
        .map(|entry| entry.file_name())
        .collect();
    fs::remove_dir_all(prepared).unwrap();

    assert_eq!(names, ["index.js"]);
}
