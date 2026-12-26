use super::{
    ManifestReads,
    confined_package_dir,
};
use crate::cli_args::sbom::license_texts::{
    LicenseText,
    LicenseTextMode,
};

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

#[test]
fn package_symlink_to_outside_directory_is_rejected() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let outside = tempfile::TempDir::new().expect("create outside dir");
    let slot_dir = std::fs::canonicalize(tmp.path()).expect("canonicalize the slot");
    let node_modules = slot_dir.join("node_modules");
    std::fs::create_dir(&node_modules).expect("create node_modules");
    let link = node_modules.join("linked");
    pnpm_fs::symlink_dir(outside.path(), &link).expect("create package symlink");
    assert!(link.is_dir(), "the link resolves");

    assert!(confined_package_dir(&slot_dir, "linked").is_none());
}

#[test]
fn package_under_node_modules_linked_outside_the_slot_is_rejected() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let slot_dir = std::fs::canonicalize(tmp.path()).expect("canonicalize the slot");
    let outside = tempfile::TempDir::new().expect("create outside dir");
    std::fs::create_dir(outside.path().join("package")).expect("create package");
    let node_modules = slot_dir.join("node_modules");
    pnpm_fs::symlink_dir(outside.path(), &node_modules).expect("link node_modules");
    assert!(node_modules.join("package").is_dir(), "the link resolves");

    assert!(confined_package_dir(&slot_dir, "package").is_none());
}

#[test]
fn license_texts_of_all_packages_share_one_size_limit() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let [first, second, third] = ["first", "second", "third"].map(|name| tmp.path().join(name));
    for (dir, content) in [(&first, "12345"), (&second, "123456"), (&third, "123")] {
        std::fs::create_dir(dir).expect("create package dir");
        std::fs::write(dir.join("LICENSE"), content).expect("write LICENSE");
    }

    let mut manifests = ManifestReads::new(LicenseTextMode::Gather);
    manifests.remaining_license_bytes = 10;

    assert_eq!(
        manifests.read_license_texts(&first),
        [LicenseText { name: "LICENSE".into(), content: "12345".into() }],
    );
    assert_eq!(manifests.read_license_texts(&second), [], "6 bytes exceed the 5 left");
    assert_eq!(
        manifests.read_license_texts(&third),
        [LicenseText { name: "LICENSE".into(), content: "123".into() }],
    );
    assert_eq!(manifests.remaining_license_bytes, 2);
}
