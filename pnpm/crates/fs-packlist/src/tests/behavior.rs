use super::{
    json,
    packlist,
    tempdir,
    touch,
};

#[test]
fn main_field_pointing_at_always_excluded_basename_is_refused() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "package-lock.json");
    touch(root, "real-entry.js");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "main": "package-lock.json",
    });
    let out = packlist(root, &manifest).unwrap();

    assert!(out.contains(&"package.json".to_string()));
    assert!(out.contains(&"real-entry.js".to_string()));
    assert!(
        !out.contains(&"package-lock.json".to_string()),
        "always-excluded basename must win over `main` field: {out:?}",
    );
}

#[cfg(unix)]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "macOS file systems reject file names that are not valid UTF-8"
)]
#[test]
fn non_utf8_file_name_keeps_its_on_disk_source_path() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    let on_disk = root.join(std::ffi::OsStr::from_bytes(b"latin1-\xe9.txt"));
    std::fs::write(&on_disk, "").unwrap();

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let sources =
        crate::packlist_with_sources(root, &manifest, crate::PacklistOptions::default()).unwrap();

    assert_eq!(sources.get("latin1-�.txt"), Some(&on_disk));
    assert!(
        packlist(root, &manifest)
            .unwrap()
            .contains(&"latin1-�.txt".to_string()),
    );
}

#[cfg(unix)]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "macOS file systems reject file names that are not valid UTF-8"
)]
#[test]
fn non_utf8_file_names_with_the_same_lossy_name_are_rejected() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    std::fs::write(root.join(std::ffi::OsStr::from_bytes(b"\x1b-\xe8.txt")), "a").unwrap();
    std::fs::write(root.join(std::ffi::OsStr::from_bytes(b"\x1b-\xe9.txt")), "b").unwrap();

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let error = packlist(root, &manifest).unwrap_err();

    assert!(
        matches!(&error, crate::PacklistError::NameCollision { name, .. } if name == "\x1b-�.txt"),
        "{error}",
    );
    assert!(!error.to_string().contains('\x1b'), "{error}");
}

#[cfg(unix)]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "macOS file systems reject file names that are not valid UTF-8"
)]
#[test]
fn non_utf8_file_and_directory_with_the_same_lossy_name_are_rejected() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    let file = root.join(std::ffi::OsStr::from_bytes(b"latin1-\xe8"));
    let directory = root.join(std::ffi::OsStr::from_bytes(b"latin1-\xe9"));
    std::fs::write(&file, "a").unwrap();
    std::fs::create_dir(&directory).unwrap();
    std::fs::write(directory.join("child.txt"), "b").unwrap();

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let error = packlist(root, &manifest).unwrap_err();

    assert!(
        matches!(
            &error,
            crate::PacklistError::NameCollision { name, files }
                if name == "latin1-�" && **files == [file, directory],
        ),
        "{error}",
    );
}

#[test]
fn deep_tree_past_stack_segment_buffer_applies_ancestor_and_nested_rules() {
    use std::fmt::Write;
    let dir = tempdir().unwrap();
    let root = dir.path();
    super::write(root, "package.json", r#"{"name":"deep","version":"1.0.0"}"#);
    super::write(root, ".gitignore", "*\n!l0/**\n*.tmp\n");

    let mut path = String::from("l0");
    for level in 1..36 {
        let _ = write!(path, "/l{level}");
        if level == 18 {
            super::write(root, &format!("{path}/.npmignore"), "!keep.tmp\nsecret/\n");
        }
    }
    let kept_js = format!("{path}/index.js");
    let kept_tmp = format!("{path}/keep.tmp");
    let skipped_tmp = format!("{path}/drop.tmp");
    let skipped_secret = format!("{path}/secret/token.txt");
    super::touch(root, &kept_js);
    super::touch(root, &kept_tmp);
    super::touch(root, &skipped_tmp);
    super::touch(root, &skipped_secret);
    super::touch(root, "outside.js");

    let manifest = json!({ "name": "deep", "version": "1.0.0" });
    let out = packlist(root, &manifest).unwrap();

    assert_eq!(out, vec![kept_js, kept_tmp, "package.json".to_string()]);
}

#[test]
fn large_ignore_rule_set_preserves_last_matching_rule_precedence() {
    use std::fmt::Write;
    let dir = tempdir().unwrap();
    let root = dir.path();
    super::write(root, "package.json", r#"{"name":"many-rules","version":"1.0.0"}"#);

    let mut rules = String::new();
    for idx in 0..300 {
        let _ = writeln!(rules, "unused_{idx}.bin");
    }
    rules.push_str("*.log\n!keep.log\n");
    for idx in 0..250 {
        let _ = writeln!(rules, "cache_{idx}/");
    }
    rules.push_str("keep.log\n!dist/keep.log\ndist/drop.log\n");
    super::write(root, ".npmignore", &rules);

    super::touch(root, "index.js");
    super::touch(root, "keep.log");
    super::touch(root, "dist/keep.log");
    super::touch(root, "dist/drop.log");
    super::touch(root, "unused_42.bin");
    super::touch(root, "cache_99/entry.js");

    let manifest = json!({ "name": "many-rules", "version": "1.0.0" });
    let out = packlist(root, &manifest).unwrap();

    assert_eq!(out, vec!["dist/keep.log", "index.js", "package.json"]);
}

#[test]
fn directory_only_rules_and_negated_reinclusion_distinguish_files_from_dirs() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    super::write(root, "package.json", r#"{"name":"dirs","version":"1.0.0"}"#);
    super::write(
        root,
        ".npmignore",
        "artifact/\ndropdir/\nsub\nsub/**\n!sub/exact-only.js\ncache/\n",
    );

    // `artifact` as a regular file is kept when only `artifact/` is excluded,
    // whereas `dropdir/` as a directory and its contents are excluded.
    super::touch(root, "artifact");
    super::touch(root, "dropdir/hidden.js");
    // `sub/exact-only.js` is re-included because `!sub/exact-only.js` descends
    // `sub/`, while `sub/other.js` stays excluded by `sub/**` and
    // `sub/.npmignore` cannot re-include it because `sub` + `sub/**` make `exact` false.
    super::write(root, "sub/.npmignore", "!other.js\n");
    super::touch(root, "sub/exact-only.js");
    super::touch(root, "sub/other.js");
    // Relative directory-only rule `cache/` excludes nested `pkg/cache/` too.
    super::touch(root, "pkg/cache/item.js");
    super::touch(root, "pkg/keep.js");

    let manifest = json!({ "name": "dirs", "version": "1.0.0" });
    let out = packlist(root, &manifest).unwrap();

    assert_eq!(out, vec!["artifact", "package.json", "pkg/keep.js", "sub/exact-only.js"]);
}

#[test]
fn ignore_file_directories_are_skipped_without_error() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    super::write(root, "package.json", r#"{"name":"dir-ignore","version":"1.0.0"}"#);
    std::fs::create_dir_all(root.join("sub/.npmignore")).unwrap();
    super::write(root, "sub/.gitignore", "*.skip\n");
    super::touch(root, "sub/keep.js");
    super::touch(root, "sub/drop.skip");
    std::fs::create_dir_all(root.join("other/.gitignore")).unwrap();
    super::touch(root, "other/keep.js");

    let manifest = json!({ "name": "dir-ignore", "version": "1.0.0" });
    let out = packlist(root, &manifest).unwrap();

    assert_eq!(out, vec!["other/keep.js", "package.json", "sub/keep.js"]);
}

#[cfg(unix)]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "macOS file systems reject file names that are not valid UTF-8"
)]
#[test]
fn non_utf8_names_work_with_ignore_rules_and_wildcards() {
    use std::os::unix::ffi::OsStrExt;

    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    super::write(root, ".gitignore", "*.log\nskipdir-*/\n");

    let kept_file = root.join(std::ffi::OsStr::from_bytes(b"keep-\xe9.js"));
    let dropped_file = root.join(std::ffi::OsStr::from_bytes(b"drop-\xe9.log"));
    let skipped_dir = root.join(std::ffi::OsStr::from_bytes(b"skipdir-\xe9"));
    std::fs::write(&kept_file, "").unwrap();
    std::fs::write(&dropped_file, "").unwrap();
    std::fs::create_dir(&skipped_dir).unwrap();
    std::fs::write(skipped_dir.join("inside.js"), "").unwrap();

    let manifest = json!({ "name": "non-utf8", "version": "1.0.0" });
    let sources =
        crate::packlist_with_sources(root, &manifest, crate::PacklistOptions::default()).unwrap();

    let kept_key = format!("keep-{}.js", char::REPLACEMENT_CHARACTER);
    let dropped_key = format!("drop-{}.log", char::REPLACEMENT_CHARACTER);
    assert_eq!(sources.get(&kept_key), Some(&kept_file));
    assert!(!sources.contains_key(&dropped_key));
    let has_inside = sources
        .keys()
        .any(|key| key.contains("inside.js"));
    assert!(!has_inside);
}

#[cfg(unix)]
#[test]
fn non_regular_ignore_files_and_symlinks_are_skipped_without_blocking() {
    use command_extra::CommandExtra;
    use std::os::unix::fs::symlink;

    let dir = tempdir().unwrap();
    let root = dir.path();
    super::write(root, "package.json", r#"{"name":"special-ignore","version":"1.0.0"}"#);
    super::write(root, ".gitignore", "*.rootdrop\n");
    super::touch(root, "keep.js");
    super::touch(root, "drop.rootdrop");

    symlink("/dev/zero", root.join(".npmignore")).unwrap();

    std::fs::create_dir_all(root.join("sub")).unwrap();
    symlink("/dev/zero", root.join("sub/.npmignore")).unwrap();
    super::write(root, "sub/.gitignore", "*.subdrop\n");
    super::touch(root, "sub/keep.js");
    super::touch(root, "sub/drop.subdrop");

    std::fs::create_dir_all(root.join("fifo")).unwrap();
    let fifo_path = root.join("fifo/.npmignore");
    let status = std::process::Command::new("mkfifo")
        .with_arg(&fifo_path)
        .status()
        .unwrap();
    assert!(status.success());
    super::write(root, "fifo/.gitignore", "*.fifodrop\n");
    super::touch(root, "fifo/keep.js");
    super::touch(root, "fifo/drop.fifodrop");

    std::fs::create_dir_all(root.join("symfifo")).unwrap();
    symlink(&fifo_path, root.join("symfifo/.npmignore")).unwrap();
    super::touch(root, "symfifo/keep.js");

    let manifest = json!({ "name": "special-ignore", "version": "1.0.0" });
    let out = packlist(root, &manifest).unwrap();

    assert_eq!(out, ["fifo/keep.js", "keep.js", "package.json", "sub/keep.js", "symfifo/keep.js"]);
}

#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "case-insensitive ignore-file lookup applies only on Windows and macOS"
)]
#[test]
fn mixed_case_nested_ignore_files_apply_on_case_insensitive_filesystems() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    super::write(root, "package.json", r#"{"name":"mixed-case","version":"1.0.0"}"#);
    std::fs::create_dir_all(root.join("sub")).unwrap();
    super::write(root, "sub/.NPMIGNORE", "*.secret\n");
    super::write(root, "sub/.gitignore", "*.other\n");
    super::touch(root, "sub/keep.js");
    super::touch(root, "sub/drop.secret");
    super::touch(root, "sub/file.other");

    if !root.join("sub/.npmignore").exists() {
        return;
    }

    let manifest = json!({ "name": "mixed-case", "version": "1.0.0" });
    let out = packlist(root, &manifest).unwrap();

    assert_eq!(out, vec!["package.json", "sub/file.other", "sub/keep.js"]);
}
