use super::{
    LicenseText,
    MAX_LICENSE_FILE_SIZE,
    confined_package_dir,
    is_license_file_name,
    read_license_texts,
};
use std::ffi::OsStr;

#[test]
fn license_texts_are_read_from_license_named_files_in_name_order() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let dir = tmp.path();
    std::fs::write(dir.join("licence.txt"), "french text").expect("write licence.txt");
    std::fs::write(dir.join("LICENSE"), "mit text").expect("write LICENSE");
    std::fs::write(dir.join("COPYING"), "copying text").expect("write COPYING");
    std::fs::write(dir.join("README.md"), "readme").expect("write README.md");
    std::fs::create_dir(dir.join("licenses")).expect("create licenses dir");

    let mut budget = MAX_LICENSE_FILE_SIZE;
    let texts = read_license_texts(dir, &mut budget);
    dbg!(&texts);
    assert_eq!(
        texts,
        [
            LicenseText { name: "COPYING".into(), content: "copying text".into() },
            LicenseText { name: "LICENSE".into(), content: "mit text".into() },
            LicenseText { name: "licence.txt".into(), content: "french text".into() },
        ],
    );
    assert_eq!(
        budget,
        MAX_LICENSE_FILE_SIZE - "copying text".len() - "mit text".len() - "french text".len(),
    );
}

#[test]
fn license_texts_skip_files_that_are_not_text() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    std::fs::write(tmp.path().join("LICENSE"), [0xFF, 0xFE]).expect("write non-UTF-8 LICENSE");

    let mut budget = MAX_LICENSE_FILE_SIZE;
    assert!(read_license_texts(tmp.path(), &mut budget).is_empty());
}

#[test]
fn license_texts_skip_blank_files() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    std::fs::write(tmp.path().join("LICENSE"), " \n").expect("write blank LICENSE");

    let mut budget = MAX_LICENSE_FILE_SIZE;
    assert!(read_license_texts(tmp.path(), &mut budget).is_empty());
}

#[test]
fn license_texts_skip_oversized_files_and_respect_budget() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let dir = tmp.path();
    std::fs::write(dir.join("LICENSE-huge"), vec![b'a'; MAX_LICENSE_FILE_SIZE + 1])
        .expect("write oversized LICENSE");
    std::fs::write(dir.join("LICENSE-small"), "ok").expect("write LICENSE-small");

    let mut budget = MAX_LICENSE_FILE_SIZE * 2;
    let texts = read_license_texts(dir, &mut budget);
    dbg!(&texts);
    assert_eq!(texts, [LicenseText { name: "LICENSE-small".into(), content: "ok".into() }]);

    let mut tiny_budget = 1;
    assert!(read_license_texts(dir, &mut tiny_budget).is_empty());
}

#[cfg(unix)]
#[test]
fn license_texts_skip_symlinks_and_fifos() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let outside = tempfile::TempDir::new().expect("create outside dir");
    let secret = outside.path().join("secret.txt");
    std::fs::write(&secret, "secret text").expect("write secret");
    std::os::unix::fs::symlink(&secret, tmp.path().join("LICENSE")).expect("create symlink");
    let fifo = tmp.path().join("COPYING");
    pnpm_ffi_fs::create_fifo(&fifo, pnpm_ffi_fs::FileMode::from_mode(0o644))
        .expect("create COPYING FIFO");

    let mut budget = MAX_LICENSE_FILE_SIZE;
    assert!(read_license_texts(tmp.path(), &mut budget).is_empty());
}

#[test]
fn license_texts_of_a_missing_directory_are_empty() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let mut budget = MAX_LICENSE_FILE_SIZE;
    assert!(read_license_texts(&tmp.path().join("missing"), &mut budget).is_empty());
}

#[test]
fn license_file_names_match_the_license_licence_and_copying_prefixes() {
    for name in ["LICENSE", "LICENSE.md", "licence", "Licence.txt", "COPYING", "copying.lib"] {
        assert!(is_license_file_name(OsStr::new(name)), "{name}");
    }
    for name in [
        "README.md",
        "package.json",
        "CHANGELOG.md",
        "notice.txt",
        "license.js",
        "LICENSE.d.ts",
        "licenses.json",
        "license-checker.py",
        "license.sh",
    ] {
        assert!(!is_license_file_name(OsStr::new(name)), "{name}");
    }
}

#[test]
fn package_directory_is_confined_to_node_modules() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let slot_dir = std::fs::canonicalize(tmp.path()).expect("canonicalize the slot");
    let node_modules = slot_dir.join("node_modules");
    std::fs::create_dir(&node_modules).expect("create node_modules");
    std::fs::create_dir(node_modules.join("package")).expect("create package");

    assert!(confined_package_dir(&slot_dir, "package").is_some());
    assert!(confined_package_dir(&slot_dir, "../outside").is_none());
    assert!(confined_package_dir(&slot_dir, r"..\outside").is_none());
    assert!(confined_package_dir(&slot_dir, "/etc").is_none());
}

#[cfg(unix)]
#[test]
fn package_symlink_to_outside_directory_is_rejected() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let outside = tempfile::TempDir::new().expect("create outside dir");
    let slot_dir = std::fs::canonicalize(tmp.path()).expect("canonicalize the slot");
    let node_modules = slot_dir.join("node_modules");
    std::fs::create_dir(&node_modules).expect("create node_modules");
    std::os::unix::fs::symlink(outside.path(), node_modules.join("linked"))
        .expect("create package symlink");

    assert!(confined_package_dir(&slot_dir, "linked").is_none());
}

#[cfg(unix)]
#[test]
fn package_under_node_modules_linked_outside_the_slot_is_rejected() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let slot_dir = std::fs::canonicalize(tmp.path()).expect("canonicalize the slot");
    let outside = tempfile::TempDir::new().expect("create outside dir");
    std::fs::create_dir(outside.path().join("package")).expect("create package");
    std::os::unix::fs::symlink(outside.path(), slot_dir.join("node_modules"))
        .expect("link node_modules");

    assert!(confined_package_dir(&slot_dir, "package").is_none());
}
