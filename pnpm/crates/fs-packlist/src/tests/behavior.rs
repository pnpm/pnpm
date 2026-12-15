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
