use super::{
    DirCloneCache,
    content_slot_dir,
    retires_dir_clone,
};
use pnpm_config::{
    Config,
    NodeLinker,
    PackageImportMethod,
};
use pnpm_fs::LinkFailure;

#[test]
fn a_failed_clone_retires_the_cache_only_when_the_volume_is_at_fault() {
    for failure in LinkFailure::ALL {
        let retires = matches!(failure, LinkFailure::CrossDevice | LinkFailure::Unsupported);
        assert_eq!(retires_dir_clone(&failure.sample_error()), retires, "{failure:?}");
    }
}

#[test]
fn eligible_for_clone_capable_local_materialization() {
    let mut config = Config { enable_global_virtual_store: false, ..Config::default() };
    for method in
        [PackageImportMethod::Auto, PackageImportMethod::Clone, PackageImportMethod::CloneOrCopy]
    {
        config.package_import_method = method;
        assert_eq!(
            DirCloneCache::eligible(&config, NodeLinker::Isolated),
            cfg!(target_os = "macos"),
            "clone-capable method {method:?} must be eligible exactly on macOS",
        );
        assert_eq!(
            DirCloneCache::eligible(&config, NodeLinker::Hoisted),
            cfg!(target_os = "macos"),
            "the hoisted linker clones into `node_modules` with {method:?}",
        );
    }
    for method in [PackageImportMethod::Hardlink, PackageImportMethod::Copy] {
        config.package_import_method = method;
        assert!(
            !DirCloneCache::eligible(&config, NodeLinker::Isolated),
            "explicit {method:?} promises an on-disk form a directory clone can't deliver",
        );
    }
    config.package_import_method = PackageImportMethod::Auto;
    config.enable_global_virtual_store = true;
    assert!(
        !DirCloneCache::eligible(&config, NodeLinker::Isolated),
        "a GVS install links straight out of the canonical slots and needs no projection",
    );
}

#[test]
fn not_eligible_when_deploy_uses_the_virtual_store_as_the_global_store() {
    let config = Config { enable_global_virtual_store: false, ..Config::default() };
    let config = Config { global_virtual_store_dir: config.install_state_dir.clone(), ..config };
    assert!(
        !DirCloneCache::eligible(&config, NodeLinker::Isolated),
        "deploy installs must not populate the shared materialization cache",
    );
}

#[test]
fn content_slot_tracks_file_names_and_cas_paths() {
    let root = std::path::Path::new("dir-clone-cache");
    let manifest =
        ("package.json".to_string(), std::path::PathBuf::from("files/ab/manifest").into());
    let script = ("cli.js".to_string(), std::path::PathBuf::from("files/cd/script").into());
    let files = pnpm_fs::CasPaths::from([manifest.clone(), script.clone()]);
    let slot = content_slot_dir(root, &files);

    let reordered = pnpm_fs::CasPaths::from([script.clone(), manifest.clone()]);
    assert_eq!(slot, content_slot_dir(root, &reordered));

    let renamed = pnpm_fs::CasPaths::from([manifest.clone(), ("other.js".into(), script.1)]);
    assert_ne!(slot, content_slot_dir(root, &renamed));

    for path in ["files/ef/changed-script", "files/cd/script-exec"] {
        let changed = pnpm_fs::CasPaths::from([
            manifest.clone(),
            (script.0.clone(), std::path::PathBuf::from(path).into()),
        ]);
        assert_ne!(slot, content_slot_dir(root, &changed), "CAS path {path}");
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::super::{
        DirCloneCache,
        content_slot_dir,
    };
    use crate::dir_clone_cache::EngineNameSource;
    use pnpm_config::{
        Config,
        NodeLinker,
        PackageImportMethod,
    };
    use pnpm_lockfile::{
        PackageKey,
        SnapshotEntry,
    };
    use pnpm_reporter::{
        LogEvent,
        Reporter,
    };
    use std::{
        collections::HashMap,
        fs,
        path::PathBuf,
        sync::atomic::AtomicU8,
    };
    use tempfile::tempdir;

    struct NullReporter;
    impl Reporter for NullReporter {
        fn emit(_: &LogEvent) {}
    }

    fn one_snapshot(key: &PackageKey) -> HashMap<PackageKey, SnapshotEntry> {
        HashMap::from([(key.clone(), SnapshotEntry::default())])
    }

    /// Build a cache whose canonical root is `cache_root`, with
    /// `snapshots` so the layout precomputes their hashed slots. The
    /// virtual-store dir is pinned next to the cache root so the
    /// capability probe in `build` clones within one volume, the
    /// default would point at the crate's working directory, which may
    /// live on another volume than the temp root.
    fn cache_for_snapshots<'a>(
        cache_root: &std::path::Path,
        snapshots: &'a HashMap<PackageKey, SnapshotEntry>,
        engine: EngineNameSource,
    ) -> DirCloneCache<'a> {
        let config = Config {
            enable_global_virtual_store: false,
            package_import_method: PackageImportMethod::Clone,
            store_dir: pnpm_store_dir::StoreDir::new(cache_root.parent().unwrap()),
            install_state_dir: cache_root.with_file_name("probe-virtual-store"),
            ..Config::default()
        };
        DirCloneCache::build(
            &config,
            NodeLinker::Isolated,
            engine,
            Some(snapshots),
            None,
            None,
            None,
            None,
        )
        .expect("eligible configuration must build a cache")
    }

    /// Deleting the CAS blob between the two imports is what proves
    /// the second one reads only the canonical slot. The engine name
    /// arrives through a pending slot filled from another thread, so
    /// the first import also proves the lazy layout blocks until the
    /// deferred probe delivers.
    #[test]
    fn try_import_populates_canonical_slot_and_clones_it() {
        let dir = tempdir().expect("tempdir");
        let store = dir.path().join("cas");
        fs::create_dir_all(&store).expect("create fake CAS");
        let manifest_blob = store.join("manifest-blob");
        let lib_blob = store.join("lib-blob");
        fs::write(&manifest_blob, br#"{"name":"foo"}"#).expect("write manifest blob");
        fs::write(&lib_blob, b"module.exports = 1").expect("write lib blob");
        let cas_paths: pnpm_fs::CasPaths = HashMap::from([
            ("package.json".to_string(), manifest_blob.into()),
            ("lib/index.js".to_string(), lib_blob.clone().into()),
        ]);

        let key: PackageKey = "foo@1.0.0".parse().expect("valid snapshot key");
        let cache_root = pnpm_store_dir::StoreDir::new(dir.path()).dir_clone_cache();
        let snapshots = one_snapshot(&key);
        let engine_slot = std::sync::Arc::new(std::sync::OnceLock::new());
        let probe = std::thread::spawn({
            let engine_slot = std::sync::Arc::clone(&engine_slot);
            move || {
                std::thread::sleep(std::time::Duration::from_millis(30));
                let _ = engine_slot.set(Some("node-22".to_string()));
            }
        });
        let cache = cache_for_snapshots(
            &cache_root,
            &snapshots,
            EngineNameSource::Pending(std::sync::Arc::clone(&engine_slot)),
        );
        let logged = AtomicU8::new(0);

        let first_target = dir.path().join("first/node_modules/foo");
        fs::create_dir_all(first_target.parent().unwrap()).expect("create slot node_modules");
        assert!(
            cache.try_import::<NullReporter>(
                &logged,
                PackageImportMethod::Clone,
                &key,
                &first_target,
                &cas_paths,
            ),
            "first import must be served by populating and cloning the canonical slot",
        );
        assert_eq!(
            fs::read(first_target.join("lib/index.js")).expect("cloned file"),
            b"module.exports = 1",
        );

        let canonical_manifests = walk_files(&cache_root)
            .into_iter()
            .filter(|path| path.ends_with("node_modules/foo/package.json"))
            .count();
        assert_eq!(canonical_manifests, 1, "one canonical slot for the one snapshot");
        let expected_slot = content_slot_dir(&cache_root, &cas_paths);
        assert!(
            expected_slot.join("node_modules/foo/package.json").is_file(),
            "the canonical slot must be the one the package's files key: {expected_slot:?}",
        );

        fs::remove_file(&lib_blob).expect("remove CAS blob");
        let second_target = dir.path().join("second/node_modules/foo");
        fs::create_dir_all(second_target.parent().unwrap()).expect("create slot node_modules");
        assert!(
            cache.try_import::<NullReporter>(
                &logged,
                PackageImportMethod::Clone,
                &key,
                &second_target,
                &cas_paths,
            ),
            "warm import must be served from the canonical slot alone",
        );
        assert_eq!(
            fs::read(second_target.join("lib/index.js")).expect("cloned file"),
            b"module.exports = 1",
        );
        probe.join().expect("probe thread");
    }

    /// An existing dirent at the target belongs to the marker/repair
    /// logic of [`fn@crate::import_indexed_dir`], not the cache.
    #[test]
    fn try_import_declines_an_occupied_target() {
        let dir = tempdir().expect("tempdir");
        let key: PackageKey = "foo@1.0.0".parse().expect("valid snapshot key");
        let snapshots = one_snapshot(&key);
        let cache = cache_for_snapshots(
            &pnpm_store_dir::StoreDir::new(dir.path()).dir_clone_cache(),
            &snapshots,
            EngineNameSource::Ready(None),
        );
        let logged = AtomicU8::new(0);
        let target = dir.path().join("slot/node_modules/foo");
        fs::create_dir_all(&target).expect("pre-create target");
        assert!(!cache.try_import::<NullReporter>(
            &logged,
            PackageImportMethod::Clone,
            &key,
            &target,
            &HashMap::new(),
        ));
    }

    #[test]
    fn try_import_declines_a_snapshot_without_a_hashed_slot() {
        let dir = tempdir().expect("tempdir");
        let key: PackageKey = "foo@1.0.0".parse().expect("valid snapshot key");
        let other: PackageKey = "bar@2.0.0".parse().expect("valid snapshot key");
        let snapshots = one_snapshot(&key);
        let cache = cache_for_snapshots(
            &pnpm_store_dir::StoreDir::new(dir.path()).dir_clone_cache(),
            &snapshots,
            EngineNameSource::Ready(None),
        );
        let logged = AtomicU8::new(0);
        let target = dir.path().join("slot/node_modules/bar");
        fs::create_dir_all(target.parent().unwrap()).expect("create slot node_modules");
        assert!(!cache.try_import::<NullReporter>(
            &logged,
            PackageImportMethod::Clone,
            &other,
            &target,
            &HashMap::new(),
        ));
    }

    /// Peer variants of one package version hold the same files, so the
    /// second variant must clone the slot the first one populated rather
    /// than materialize its own.
    #[test]
    fn peer_variants_share_one_canonical_slot() {
        let dir = tempdir().expect("tempdir");
        let store = dir.path().join("cas");
        fs::create_dir_all(&store).expect("create fake CAS");
        let manifest_blob = store.join("manifest-blob");
        let lib_blob = store.join("lib-blob");
        fs::write(&manifest_blob, br#"{"name":"foo"}"#).expect("write manifest blob");
        fs::write(&lib_blob, b"module.exports = 1").expect("write lib blob");
        let cas_paths: pnpm_fs::CasPaths = HashMap::from([
            ("package.json".to_string(), manifest_blob.into()),
            ("lib/index.js".to_string(), lib_blob.clone().into()),
        ]);

        let with_react_17: PackageKey = "foo@1.0.0(react@17.0.2)".parse().expect("valid key");
        let with_react_18: PackageKey = "foo@1.0.0(react@18.3.1)".parse().expect("valid key");
        let cache_root = pnpm_store_dir::StoreDir::new(dir.path()).dir_clone_cache();
        let snapshots = HashMap::from([
            (with_react_17.clone(), SnapshotEntry::default()),
            (with_react_18.clone(), SnapshotEntry::default()),
        ]);
        let cache = cache_for_snapshots(&cache_root, &snapshots, EngineNameSource::Ready(None));
        let logged = AtomicU8::new(0);

        let first_target = dir.path().join("first/node_modules/foo");
        fs::create_dir_all(first_target.parent().unwrap()).expect("create slot node_modules");
        assert!(cache.try_import::<NullReporter>(
            &logged,
            PackageImportMethod::Clone,
            &with_react_17,
            &first_target,
            &cas_paths,
        ));
        // Without its CAS blob, the second variant can only be served by a
        // clone of the slot the first variant populated.
        fs::remove_file(&lib_blob).expect("remove CAS blob");
        let second_target = dir.path().join("second/node_modules/foo");
        fs::create_dir_all(second_target.parent().unwrap()).expect("create slot node_modules");
        assert!(cache.try_import::<NullReporter>(
            &logged,
            PackageImportMethod::Clone,
            &with_react_18,
            &second_target,
            &cas_paths,
        ));
        assert_eq!(
            fs::read(second_target.join("lib/index.js")).expect("cloned file"),
            b"module.exports = 1",
        );
        let canonical_manifests = walk_files(&cache_root)
            .into_iter()
            .filter(|path| path.ends_with("node_modules/foo/package.json"))
            .count();
        assert_eq!(canonical_manifests, 1, "both variants share one canonical slot");
    }

    fn walk_files(root: &std::path::Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    files.push(path);
                }
            }
        }
        files
    }
}
