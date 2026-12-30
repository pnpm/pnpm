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
    PlacedPackage::probe(root.join("target"), root.join("staging")).unwrap()
}

#[test]
fn a_package_another_install_built_is_kept_in_any_manifest_format() {
    for basename in ["package.json", "package.json5", "package.yaml"] {
        let root = tempfile::tempdir().unwrap();
        write_package(&root.path().join("staging"), basename, "ours");
        let slot = slot_in(root.path());
        assert!(!slot.placed, "{basename}");
        write_package(&slot.target, basename, "theirs");

        slot.place_staged(WhenPlaced::Keep).unwrap();

        assert_eq!(fs::read_to_string(slot.target.join("index.js")).unwrap(), "theirs");
        assert!(!slot.staging.exists(), "{basename}");
    }
}

#[test]
fn an_import_interrupted_before_package_json_is_replaced() {
    let root = tempfile::tempdir().unwrap();
    write_package(&root.path().join("staging"), "package.json", "ours");
    fs::write(root.path().join("staging/package.yaml"), "{}").unwrap();
    write_package(&root.path().join("target"), "package.yaml", "torn");
    let slot = slot_in(root.path());
    assert!(!slot.placed);

    slot.place_staged(WhenPlaced::Keep).unwrap();

    assert_eq!(fs::read_to_string(slot.target.join("index.js")).unwrap(), "ours");
}

/// A rebuild replaces a package only when it is recognized as placed.
#[test]
fn a_staged_rebuild_recognizes_the_placed_package() {
    for (staged, placed) in [
        ("package.json", "package.json"),
        ("package.json5", "package.json5"),
        ("package.yaml", "package.yaml"),
        // The build script renames the manifest.
        ("package.yaml", "package.json"),
    ] {
        let root = tempfile::tempdir().unwrap();
        write_package(&root.path().join("staging"), staged, "rebuilt");
        write_package(&root.path().join("target"), placed, "placed");
        assert!(slot_in(root.path()).placed, "{staged} over {placed}");
    }
}

#[test]
fn a_build_that_renames_its_manifest_replaces_the_earlier_output() {
    let root = tempfile::tempdir().unwrap();
    write_package(&root.path().join("staging"), "package.json", "rebuilt");
    write_package(&root.path().join("target"), "package.yaml", "stale");
    let slot = slot_in(root.path());
    fs::rename(slot.staging.join("package.json"), slot.staging.join("package.yaml")).unwrap();

    slot.place_staged(if slot.placed { WhenPlaced::Replace } else { WhenPlaced::Keep })
        .unwrap();

    assert_eq!(fs::read_to_string(slot.target.join("index.js")).unwrap(), "rebuilt");
}
