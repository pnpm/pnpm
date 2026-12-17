use super::{
    super::host_platform_selector,
    DUMMY_SHA512,
    leaked_offline_config,
    registry_metadata,
};
use pnpm_lockfile::PackageKey;
use pretty_assertions::assert_eq;

/// On the fresh-resolve path the resolve-time prefetcher may already
/// have a package's tarball download finished (or in flight) in the
/// shared mem cache by the time the cold batch reaches it. The cold
/// batch must reuse that download via the mem cache rather than racing
/// a second fetch of the same bytes.
///
/// Seed the mem cache with a finished download keyed by the exact URL
/// and integrity the registry resolution derives, then run the
/// cold-batch installer
/// with `tarball_mem_cache: Some(..)`. It must return the seeded CAS
/// map without touching the network, proven here by `offline: true`,
/// which makes any fall-through to the download path error out.
#[tokio::test]
async fn cold_batch_reuses_in_flight_prefetch_from_mem_cache() {
    use pnpm_tarball::{
        CacheValue,
        CachedTarball,
        MemCache,
        package_mem_cache_key,
    };
    use std::{
        collections::HashMap,
        sync::{
            Arc,
            atomic::AtomicU8,
        },
    };

    let store_tmp = tempfile::tempdir().expect("tempdir");
    let config = leaked_offline_config("https://registry.test", store_tmp.path());

    let package_key: PackageKey = "foo@1.0.0".parse().expect("parse key");
    // Mirror `tarball_url_and_integrity`'s registry-URL derivation so
    // the seeded mem-cache key matches what the installer looks up.
    let tarball_url = "https://registry.test/foo/-/foo-1.0.0.tgz".to_string();

    let seeded: pnpm_fs::CasPaths =
        HashMap::from([("package.json".to_string(), store_tmp.path().join("blob").into())]);
    let mem_cache = Arc::new(MemCache::default());
    let cached = CachedTarball::from_files(seeded.clone());
    let shared = Arc::clone(&cached.files);
    mem_cache.insert(
        package_mem_cache_key(
            &tarball_url,
            Some(&DUMMY_SHA512.parse().expect("parse integrity")),
            false,
        ),
        Arc::new(tokio::sync::RwLock::new(CacheValue::Available(cached))),
    );

    let layout = crate::VirtualStoreLayout::legacy(store_tmp.path().join("vstore"), 120);
    let allow_build_policy = crate::AllowBuildPolicy::new(
        std::collections::HashSet::default(),
        std::collections::HashSet::default(),
        false,
    );
    let skipped = crate::SkippedSnapshots::new();
    let logged_methods = AtomicU8::new(0);
    let verified_files_cache = pnpm_store_dir::SharedVerifiedFilesCache::default();
    let metadata = registry_metadata();
    let snapshot = pnpm_lockfile::SnapshotEntry::default();

    let cas_paths = super::super::InstallPackageBySnapshot {
        fetching: crate::SnapshotFetchContext {
            http_client: &pnpm_network::ThrottledClient::default(),
            store_index: None,
            store_index_writer: None,
            prefetched_cas_paths: None,
            tarball_mem_cache: Some(&mem_cache),
            progress_reported: None,
            verified_files_cache: &verified_files_cache,
            custom_fetcher_session: None,
        },
        ctx: &crate::InstallContext {
            caches: crate::InstallCaches {
                logged_methods: &logged_methods,
                swap_lock: None,
                git_source_cache: &pnpm_git_fetcher::GitSourceCache::default(),
                materialized_graph: std::sync::Arc::default(),
                dir_clone_cache: None,
            },

            linker: crate::ModuleLinkerContext {
                layout: &layout,
                kind: pnpm_config::NodeLinker::Hoisted,
                bin_options: &pnpm_cmd_shim::LinkBinsOptions::default(),
            },
            config,
            workspace_root: store_tmp.path(),
            requester: "/project",

            allow_build_policy: &allow_build_policy,
        },

        skipped: &skipped,
        packages: &std::collections::HashMap::new(),
        include_optional_dependencies: true,
        runtime_platform_selector: &host_platform_selector(),
        // Hoisted skips slot materialization, so the test exercises
        // only the download-coordination branch and gets the CAS map
        // back directly.
        defer_link: false,
        link_concurrency_probe: None,
    }
    .run::<pnpm_reporter::SilentReporter>(&package_key, &metadata, &snapshot)
    .await
    .expect("cold batch must reuse the prefetched download instead of fetching");

    assert_eq!(*cas_paths.cas_paths, seeded);
    assert!(
        Arc::ptr_eq(&cas_paths.cas_paths, &shared),
        "every snapshot of the package imports from the cached map, not a copy",
    );

    drop(store_tmp);
}
/// `tarball_mem_cache: None` is the no-prefetcher case (e.g. a plain
/// `--frozen-lockfile` install without pnpr). That path must go straight
/// to the download (here blocked by `offline: true`), never consulting a
/// mem cache, the contrast that proves the coordination above is gated
/// on `Some(..)`, not unconditional. A populated cache is supplied and
/// must be ignored.
#[tokio::test]
async fn without_mem_cache_skips_coordination_and_downloads() {
    use crate::InstallPackageBySnapshotError;
    use pnpm_tarball::{
        CacheValue,
        CachedTarball,
        MemCache,
        TarballError,
        package_mem_cache_key,
    };
    use std::{
        collections::HashMap,
        sync::{
            Arc,
            atomic::AtomicU8,
        },
    };

    let store_tmp = tempfile::tempdir().expect("tempdir");
    let config = leaked_offline_config("https://registry.test", store_tmp.path());

    let package_key: PackageKey = "foo@1.0.0".parse().expect("parse key");

    // A populated mem cache that the `None` path must ignore.
    let seeded: pnpm_fs::CasPaths =
        HashMap::from([("package.json".to_string(), store_tmp.path().join("blob").into())]);
    let mem_cache = Arc::new(MemCache::default());
    mem_cache.insert(
        package_mem_cache_key(
            "https://registry.test/foo/-/foo-1.0.0.tgz",
            Some(&DUMMY_SHA512.parse().expect("parse integrity")),
            false,
        ),
        Arc::new(tokio::sync::RwLock::new(CacheValue::Available(CachedTarball::from_files(
            seeded,
        )))),
    );

    let layout = crate::VirtualStoreLayout::legacy(store_tmp.path().join("vstore"), 120);
    let allow_build_policy = crate::AllowBuildPolicy::new(
        std::collections::HashSet::default(),
        std::collections::HashSet::default(),
        false,
    );
    let skipped = crate::SkippedSnapshots::new();
    let logged_methods = AtomicU8::new(0);
    let verified_files_cache = pnpm_store_dir::SharedVerifiedFilesCache::default();
    let metadata = registry_metadata();
    let snapshot = pnpm_lockfile::SnapshotEntry::default();

    let err = super::super::InstallPackageBySnapshot {
        fetching: crate::SnapshotFetchContext {
            http_client: &pnpm_network::ThrottledClient::default(),
            store_index: None,
            store_index_writer: None,
            prefetched_cas_paths: None,
            tarball_mem_cache: None,
            progress_reported: None,
            verified_files_cache: &verified_files_cache,
            custom_fetcher_session: None,
        },
        ctx: &crate::InstallContext {
            caches: crate::InstallCaches {
                logged_methods: &logged_methods,
                swap_lock: None,
                git_source_cache: &pnpm_git_fetcher::GitSourceCache::default(),
                materialized_graph: std::sync::Arc::default(),
                dir_clone_cache: None,
            },

            linker: crate::ModuleLinkerContext {
                layout: &layout,
                kind: pnpm_config::NodeLinker::Hoisted,
                bin_options: &pnpm_cmd_shim::LinkBinsOptions::default(),
            },
            config,
            workspace_root: store_tmp.path(),
            requester: "/project",

            allow_build_policy: &allow_build_policy,
        },

        skipped: &skipped,
        packages: &std::collections::HashMap::new(),
        include_optional_dependencies: true,
        runtime_platform_selector: &host_platform_selector(),

        defer_link: false,
        link_concurrency_probe: None,
    }
    .run::<pnpm_reporter::SilentReporter>(&package_key, &metadata, &snapshot)
    .await
    .expect_err("None path must skip the mem cache and hit the offline-gated download");

    assert!(
        matches!(
            err,
            InstallPackageBySnapshotError::DownloadTarball(TarballError::NoOfflineTarball { .. }),
        ),
        "expected the offline download gate, got {err:?}",
    );

    drop(store_tmp);
}
