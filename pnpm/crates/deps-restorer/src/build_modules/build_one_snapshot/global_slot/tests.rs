use super::{
    PlacedPackage,
    Rerun,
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

#[test]
fn a_rebuild_replaces_the_earlier_output_in_any_manifest_format() {
    for (staged, built, placed) in [
        ("package.json", "package.json", "package.json"),
        ("package.json5", "package.json5", "package.json5"),
        ("package.yaml", "package.yaml", "package.yaml"),
        ("package.yaml", "package.json", "package.json"),
        ("package.json", "package.yaml", "package.yaml"),
    ] {
        let root = tempfile::tempdir().unwrap();
        write_package(&root.path().join("staging"), staged, "rebuilt");
        write_package(&root.path().join("target"), placed, "stale");
        let slot = slot_in(root.path());
        fs::rename(slot.staging.join(staged), slot.staging.join(built)).unwrap();

        slot.place_staged(slot.when_placed(Rerun::Replace))
            .unwrap();

        assert_eq!(
            fs::read_to_string(slot.target.join("index.js")).unwrap(),
            "rebuilt",
            "{staged} built as {built}",
        );
    }
}

/// The first of two concurrent builds of a local directory stays.
#[test]
fn a_rebuild_keeps_a_package_placed_while_it_ran() {
    for basename in ["package.json", "package.json5", "package.yaml"] {
        let root = tempfile::tempdir().unwrap();
        write_package(&root.path().join("staging"), basename, "ours");
        let slot = slot_in(root.path());
        write_package(&slot.target, basename, "theirs");

        slot.place_staged(slot.when_placed(Rerun::Replace))
            .unwrap();

        assert_eq!(fs::read_to_string(slot.target.join("index.js")).unwrap(), "theirs");
    }
}

#[test]
fn an_interrupted_restore_of_a_build_that_adds_package_json_is_replaced() {
    let root = tempfile::tempdir().unwrap();
    write_package(&root.path().join("staging"), "package.yaml", "ours");
    write_package(&root.path().join("target"), "package.yaml", "torn");
    let slot = slot_in(root.path());
    assert!(!slot.placed, "package.yaml does not prove the restore finished");
    fs::write(slot.staging.join("package.json"), "{}").unwrap();

    slot.place_staged(slot.when_placed(Rerun::No))
        .unwrap();

    assert_eq!(fs::read_to_string(slot.target.join("index.js")).unwrap(), "ours");
}
