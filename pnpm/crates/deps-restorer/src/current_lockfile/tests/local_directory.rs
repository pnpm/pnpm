use super::{
    empty_lockfile,
    importer_map,
    include_all,
    key,
    package_metadata,
    snapshot_with_deps,
};
use crate::SkippedSnapshots;
use pnpm_lockfile::{
    Lockfile,
    ProjectSnapshot,
    SnapshotEntry,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::Path,
};

/// `importer -> parent -> local -> child`, with `local` skipped as a local
/// directory.
fn lockfile_through_a_local_directory(importer_id: &str) -> (Lockfile, SkippedSnapshots) {
    let importer = ProjectSnapshot {
        dependencies: Some(importer_map(&[("parent", "1.0.0")])),
        ..Default::default()
    };
    let lockfile = Lockfile {
        importers: HashMap::from([(importer_id.to_string(), importer)]),
        snapshots: Some(HashMap::from([
            (key("parent", "1.0.0"), snapshot_with_deps(&[("local", "1.0.0")])),
            (key("local", "1.0.0"), snapshot_with_deps(&[("child", "1.0.0")])),
            (key("child", "1.0.0"), SnapshotEntry::default()),
        ])),
        packages: Some(HashMap::from([
            (key("parent", "1.0.0"), package_metadata("parent")),
            (key("local", "1.0.0"), package_metadata("local")),
            (key("child", "1.0.0"), package_metadata("child")),
        ])),
        ..empty_lockfile()
    };
    let mut skipped = SkippedSnapshots::new();
    skipped.add_local_directory(key("local", "1.0.0"));
    (lockfile, skipped)
}

fn assert_local_directory_left_out(lockfile: &Lockfile) {
    let snapshots = lockfile.snapshots.as_ref().unwrap();
    assert!(!snapshots.contains_key(&key("local", "1.0.0")));
    assert!(snapshots.contains_key(&key("child", "1.0.0")));
    let parent = &snapshots[&key("parent", "1.0.0")];
    assert!(
        parent.dependencies.as_ref().is_none_or(HashMap::is_empty),
        "a kept snapshot must not depend on a skipped local directory: {parent:?}",
    );
    let packages = lockfile.packages.as_ref().unwrap();
    assert!(!packages.contains_key(&key("local", "1.0.0")));
    assert!(packages.contains_key(&key("child", "1.0.0")));
}

#[test]
fn local_directory_skip_keeps_its_dependencies() {
    let mut importers = HashMap::new();
    importers.insert(
        ".".to_string(),
        ProjectSnapshot {
            dependencies: Some(importer_map(&[("local", "1.0.0")])),
            ..Default::default()
        },
    );
    let mut snapshots = HashMap::new();
    snapshots.insert(key("local", "1.0.0"), snapshot_with_deps(&[("child", "1.0.0")]));
    snapshots.insert(key("child", "1.0.0"), SnapshotEntry::default());
    let lockfile = Lockfile { importers, snapshots: Some(snapshots), ..empty_lockfile() };
    let mut skipped = SkippedSnapshots::new();
    skipped.add_local_directory(key("local", "1.0.0"));

    let filtered = super::super::filter_lockfile_for_current(&lockfile, &include_all(), &skipped);

    let snapshots = filtered.snapshots.as_ref().unwrap();
    assert!(!snapshots.contains_key(&key("local", "1.0.0")));
    assert!(snapshots.contains_key(&key("child", "1.0.0")));
    assert_eq!(filtered.importers["."].dependencies, Some(HashMap::new()));
}

#[test]
fn current_lockfile_drops_edges_to_a_skipped_local_directory() {
    let (lockfile, skipped) = lockfile_through_a_local_directory(".");

    let filtered = super::super::filter_lockfile_for_current(&lockfile, &include_all(), &skipped);

    assert_local_directory_left_out(&filtered);
}

#[test]
fn filtered_merge_keeps_the_dependencies_of_a_skipped_local_directory() {
    let selected_id = "packages/selected";
    let (wanted, skipped) = lockfile_through_a_local_directory(selected_id);

    let merged = super::super::merge_filtered_current_lockfile(
        Some(&wanted),
        &wanted,
        &HashSet::from([selected_id.to_string()]),
        &include_all(),
        &skipped,
        Path::new("/workspace"),
    );

    assert_local_directory_left_out(&merged);
}
