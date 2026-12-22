use super::runtime_children_linked;
use crate::{
    AllowBuildPolicy,
    SkippedSnapshots,
    VirtualStoreLayout,
    create_virtual_store::snapshot_plan::SnapshotReusePolicy,
};
use pnpm_config::Config;
use pnpm_lockfile::{
    PackageKey,
    PkgName,
    SnapshotDepRef,
    SnapshotEntry,
};
use std::{
    collections::HashMap,
    fs,
    path::Path,
};

#[test]
fn a_local_slot_must_link_its_runtime_where_the_layout_places_it() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::new();
    config.enable_global_virtual_store = false;
    config.install_state_dir = root.path().join("node_modules/.pnpm");
    config.global_virtual_store_dir = root.path().join("links");
    let parent: PackageKey = "parent@1.0.0".parse().unwrap();
    let runtime: PackageKey = "node@runtime:22.0.0".parse().unwrap();
    let parent_snapshot = SnapshotEntry {
        dependencies: Some(HashMap::from([(
            PkgName::parse("node").unwrap(),
            SnapshotDepRef::Plain("runtime:22.0.0".parse().unwrap()),
        )])),
        ..SnapshotEntry::default()
    };
    let snapshots = HashMap::from([
        (parent.clone(), parent_snapshot.clone()),
        (runtime.clone(), SnapshotEntry::default()),
    ]);
    let layout = VirtualStoreLayout::new(&config, None, Some(&snapshots), None, None, None);
    let skipped = SkippedSnapshots::default();
    let allow_build_policy = AllowBuildPolicy::default();
    let policy = SnapshotReusePolicy {
        skipped: &skipped,
        allow_build_policy: &allow_build_policy,
        link_dependencies: true,
        force: false,
        is_hoisted: false,
        include_optional: true,
        rebuild: None,
        workspace_root: Path::new("."),
    };
    let linked = || runtime_children_linked(&parent, &parent_snapshot, &layout, &policy).unwrap();
    let link = layout.slot_dir(&parent).join("node_modules/node");
    fs::create_dir_all(link.parent().unwrap()).unwrap();

    assert!(!linked(), "a missing runtime link matched");

    let old_runtime = layout.slot_dir(&parent).join("old-runtime");
    fs::create_dir_all(&old_runtime).unwrap();
    pnpm_fs::symlink_dir(&old_runtime, &link).unwrap();
    assert!(!linked(), "a link to where an earlier install placed the runtime matched");

    pnpm_fs::remove_symlink_dir(&link).unwrap();
    let runtime_dir = layout.slot_dir(&runtime).join("node_modules/node");
    assert!(runtime_dir.starts_with(root.path().join("links")));
    pnpm_fs::symlink_dir(&runtime_dir, &link).unwrap();
    assert!(linked(), "a link to the runtime's global slot did not match before it exists");
    fs::create_dir_all(&runtime_dir).unwrap();
    assert!(linked(), "a link to the runtime's global slot did not match");

    config.frozen_store = true;
    let layout = VirtualStoreLayout::new(&config, None, Some(&snapshots), None, None, None);
    let back_in_project = runtime_children_linked(&parent, &parent_snapshot, &layout, &policy);
    assert!(
        !back_in_project.unwrap(),
        "a link into the global store matched a runtime the project keeps",
    );
}
