use super::super::RebuildOptions;
use pnpm_lockfile::PackageKey;
use std::collections::HashSet;

#[test]
fn exact_rebuild_selection_keeps_other_versions_and_peer_variants_unselected() {
    let selected = "example@1.0.0(peer@1.0.0)";
    let options = RebuildOptions {
        selected_snapshots: Some(HashSet::from([selected.parse().unwrap()])),
        ..Default::default()
    };
    for key in [selected, "example@1.0.0(peer@2.0.0)", "example@2.0.0", "other@1.0.0"] {
        let snapshot: PackageKey = key.parse().unwrap();
        assert_eq!(options.selects_snapshot(&snapshot), key == selected);
        assert_eq!(options.settles_dependency(key), key == selected);
    }
}

#[test]
fn name_rebuild_selection_keeps_all_matching_versions_and_peer_variants() {
    let options = RebuildOptions {
        selected_names: Some(HashSet::from(["example".to_owned()])),
        ..Default::default()
    };
    for key in
        ["example@1.0.0(peer@1.0.0)", "example@1.0.0(peer@2.0.0)", "example@2.0.0", "other@1.0.0"]
    {
        let snapshot: PackageKey = key.parse().unwrap();
        assert_eq!(options.selects_snapshot(&snapshot), key.starts_with("example@"));
        assert_eq!(options.settles_dependency(key), key.starts_with("example@"));
    }
}

#[test]
fn a_rebuild_reimports_a_directory_source_unless_it_is_gone() {
    let temp_dir = tempfile::tempdir().unwrap();
    let key: PackageKey = "example@file:../example".parse().unwrap();
    let options = RebuildOptions::default();

    assert!(options.reimports_directory(&key, temp_dir.path()));
    assert!(!options.reimports_directory(&key, &temp_dir.path().join("missing")));
    // A path through a regular file cannot be inspected on Unix.
    #[cfg(unix)]
    {
        let file = temp_dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        assert!(options.reimports_directory(&key, &file.join("source")));
    }
}

/// The fetch resolves `..` lexically, so a source next to a symlinked
/// workspace root exists even though the root's target has no such sibling.
#[cfg(unix)]
#[test]
fn a_rebuild_finds_a_directory_source_where_the_fetch_does() {
    let temp_dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp_dir.path().join("real/workspace")).unwrap();
    std::fs::create_dir(temp_dir.path().join("example")).unwrap();
    let workspace_root = temp_dir.path().join("workspace");
    std::os::unix::fs::symlink(temp_dir.path().join("real/workspace"), &workspace_root).unwrap();
    let directory = pnpm_lockfile::DirectoryResolution { directory: "../example".to_owned() };
    let source = crate::install_package_by_snapshot::directory_source(&workspace_root, &directory);
    let key: PackageKey = "example@file:../example".parse().unwrap();

    assert!(RebuildOptions::default().reimports_directory(&key, &source));
}
