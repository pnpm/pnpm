use super::{
    PlacedPackage,
    WhenPlaced,
};
use std::{
    fs,
    path::Path,
};

fn write_package(dir: &Path, basename: &str, content: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join(basename), "{}").unwrap();
    fs::write(dir.join("index.js"), content).unwrap();
}

fn slot_in(root: &Path) -> PlacedPackage {
    PlacedPackage { target: root.join("target"), staging: root.join("staging"), placed: false }
}

#[test]
fn a_package_another_install_built_is_kept_in_any_manifest_format() {
    for basename in ["package.json", "package.json5", "package.yaml"] {
        let root = tempfile::tempdir().unwrap();
        let slot = slot_in(root.path());
        write_package(&slot.staging, basename, "ours");
        write_package(&slot.target, basename, "theirs");

        slot.place_staged(WhenPlaced::Keep).unwrap();

        assert_eq!(fs::read_to_string(slot.target.join("index.js")).unwrap(), "theirs");
        assert!(!slot.staging.exists(), "{basename}");
    }
}

#[test]
fn an_import_interrupted_before_package_json_is_replaced() {
    let root = tempfile::tempdir().unwrap();
    let slot = slot_in(root.path());
    write_package(&slot.staging, "package.json", "ours");
    fs::write(slot.staging.join("package.yaml"), "{}").unwrap();
    write_package(&slot.target, "package.yaml", "torn");

    slot.place_staged(WhenPlaced::Keep).unwrap();

    assert_eq!(fs::read_to_string(slot.target.join("index.js")).unwrap(), "ours");
}

/// A rebuild replaces a package only when it is recognized as placed.
#[test]
fn a_staged_rebuild_recognizes_the_placed_package_in_any_manifest_format() {
    for basename in ["package.json", "package.json5", "package.yaml"] {
        let root = tempfile::tempdir().unwrap();
        let slot = slot_in(root.path());
        write_package(&slot.staging, basename, "rebuilt");
        assert!(!slot.is_placed().unwrap(), "{basename}");
        write_package(&slot.target, basename, "placed");
        assert!(slot.is_placed().unwrap(), "{basename}");
    }
}
