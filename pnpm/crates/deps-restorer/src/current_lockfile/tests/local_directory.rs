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

/// Each project depends on `parent-<id>`, which depends on the local
/// directory `local-<id>`, which depends on `child-<id>`. Every local
/// directory is skipped.
fn lockfile_through_local_directories(projects: &[&str]) -> (Lockfile, SkippedSnapshots) {
    let mut lockfile = Lockfile {
        snapshots: Some(HashMap::new()),
        packages: Some(HashMap::new()),
        ..empty_lockfile()
    };
    let mut skipped = SkippedSnapshots::new();
    for project in projects {
        let [parent, local, child] =
            ["parent", "local", "child"].map(|name| format!("{name}-{project}"));
        lockfile.importers.insert(
            format!("packages/{project}"),
            ProjectSnapshot {
                dependencies: Some(importer_map(&[(&parent, "1.0.0")])),
                ..Default::default()
            },
        );
        let snapshots = lockfile.snapshots.as_mut().unwrap();
        snapshots.insert(key(&parent, "1.0.0"), snapshot_with_deps(&[(&local, "1.0.0")]));
        snapshots.insert(key(&local, "1.0.0"), snapshot_with_deps(&[(&child, "1.0.0")]));
        snapshots.insert(key(&child, "1.0.0"), SnapshotEntry::default());
        let packages = lockfile.packages.as_mut().unwrap();
        for name in [&parent, &local, &child] {
            packages.insert(key(name, "1.0.0"), package_metadata(name));
        }
        skipped.add_local_directory(key(&local, "1.0.0"));
    }
    (lockfile, skipped)
}

/// The current lockfile records a skipped local directory as installed,
/// as pnpm v11 does, so its edges and its dependencies stay rooted.
fn assert_recorded_as_installed(current: &Lockfile, wanted: &Lockfile) {
    assert_eq!(current.snapshots, wanted.snapshots);
    assert_eq!(current.packages, wanted.packages);
    assert_eq!(current.importers, wanted.importers);
}

#[test]
fn current_lockfile_records_a_skipped_local_directory_as_installed() {
    let (wanted, skipped) = lockfile_through_local_directories(&["a"]);

    let current = super::super::filter_lockfile_for_current(&wanted, &include_all(), &skipped);

    assert_recorded_as_installed(&current, &wanted);
}

/// An earlier fetch of both projects recorded both. A filtered fetch of one
/// keeps the other's entries.
#[test]
fn filtered_merge_keeps_every_project_through_skipped_local_directories() {
    let (wanted, skipped) = lockfile_through_local_directories(&["a", "b"]);
    let previous = super::super::filter_lockfile_for_current(&wanted, &include_all(), &skipped);

    for selected in ["a", "b"] {
        let current = super::super::merge_filtered_current_lockfile(
            Some(&previous),
            &wanted,
            &HashSet::from([format!("packages/{selected}")]),
            &include_all(),
            &skipped,
            Path::new("/workspace"),
        );

        assert_recorded_as_installed(&current, &wanted);
    }
}
