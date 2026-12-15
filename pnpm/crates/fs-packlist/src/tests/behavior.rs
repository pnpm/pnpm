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

/// macOS and Windows file systems reject file names that are not valid UTF-8.
#[cfg(target_os = "linux")]
#[test]
fn non_utf8_file_name_keeps_its_on_disk_source_path() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    let on_disk = root.join(std::ffi::OsStr::from_bytes(b"caf\xe9.txt"));
    std::fs::write(&on_disk, "").unwrap();

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let sources =
        crate::packlist_with_sources(root, &manifest, crate::PacklistOptions::default()).unwrap();

    assert_eq!(sources.get("caf\u{FFFD}.txt"), Some(&on_disk));
    assert!(
        packlist(root, &manifest)
            .unwrap()
            .contains(&"caf\u{FFFD}.txt".to_string())
    );
}
