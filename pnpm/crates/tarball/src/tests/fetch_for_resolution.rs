use super::{
    super::{
        ArchiveStoreProjection,
        FetchTarballForResolution,
        MAX_UNTRUSTED_PREALLOC_BYTES,
        MemCache,
        download::IngestTarballToStore,
        error::TarballError,
    },
    FASTIFY_ERROR_INTEGRITY,
    FASTIFY_ERROR_TARBALL,
    checkable,
    fast_retry_opts,
    gzipped_tar,
    integrity,
    tempdir_with_leaked_path,
    test_retry_opts,
};
use crate::{
    CacheValue,
    CachedTarball,
    package_mem_cache_key,
};
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
};
use pnpm_reporter::SilentReporter;
use pnpm_store_dir::SharedVerifiedFilesCache;
use std::{
    collections::HashMap,
    sync::Arc,
    time::Duration,
};
use tokio::sync::RwLock;

async fn wait_until_claimed(mem_cache: &MemCache, cache_key: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !mem_cache.contains_key(cache_key) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("prefetch did not claim {cache_key}"));
}

fn ingest<'a>(
    client: &'a ThrottledClient,
    auth_headers: &'a AuthHeaders,
    url: &'a str,
    integrity: &'a ssri::Integrity,
    store_path: &'static pnpm_store_dir::StoreDir,
) -> IngestTarballToStore<'a> {
    IngestTarballToStore {
        fetching: crate::ArchiveFetchOptions {
            http_client: client,
            auth_headers,
            retry_opts: test_retry_opts(),
            offline: false,
            tar_limits: crate::TarLimits::default(),
        },
        package: crate::TarballPackage {
            integrity_kind: crate::IntegrityKind::Resource,
            integrity: Some(checkable(integrity)),
            unpacked_size: None,
            file_count: None,
            url,
            id: "@fastify/error@3.3.0",
        },
        store: crate::ArchiveStoreContext {
            dir: std::borrow::Cow::Borrowed(store_path),
            index: None,
            index_writer: None,
            verify_integrity: true,
            strict_pkg_content_check: true,
            verified_files_cache: SharedVerifiedFilesCache::default(),
            prefetched_cas_paths: None,
        },
        requester: "/proj",
        ignore_file_pattern: None,
        progress_reported: None,
        store_projection: ArchiveStoreProjection::Package { append_manifest: None },
    }
}

fn resolution_read<'a>(
    client: &'a ThrottledClient,
    auth_headers: &'a AuthHeaders,
    url: &'a str,
    integrity: &'a ssri::Integrity,
    store_path: &'static pnpm_store_dir::StoreDir,
) -> FetchTarballForResolution<'a> {
    FetchTarballForResolution {
        http_client: client,
        store: crate::ResolutionStore { dir: store_path, index_writer: None },
        package: crate::TarballPackage {
            integrity_kind: crate::IntegrityKind::Resource,
            integrity: Some(checkable(integrity)),
            unpacked_size: None,
            file_count: None,
            url,
            id: "@fastify/error@3.3.0",
        },
        auth_headers,
        retry_opts: fast_retry_opts(),
        tar_limits: crate::TarLimits::default(),
        manifest_subdir: None,
        revision_addressed: false,
    }
}

/// <https://github.com/pnpm/pnpm/issues/15037>
#[tokio::test]
async fn pinned_resolution_read_reuses_a_settled_prefetch() {
    let (store_dir_keep, store_path) = tempdir_with_leaked_path();
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/pkg.tgz")
        .with_status(200)
        .with_body(FASTIFY_ERROR_TARBALL)
        .expect(1)
        .create_async()
        .await;
    let url = format!("{}/pkg.tgz", server.url());
    let client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let pkg_integrity = integrity(FASTIFY_ERROR_INTEGRITY);
    let mem_cache = MemCache::default();

    ingest(&client, &auth_headers, &url, &pkg_integrity, store_path)
        .run_with_mem_cache::<SilentReporter>(&mem_cache)
        .await
        .expect("prefetch extracts the archive");

    let resolved = resolution_read(&client, &auth_headers, &url, &pkg_integrity, store_path)
        .run::<SilentReporter>(Some(&mem_cache))
        .await
        .expect("the read takes the bundled manifest from the settled slot");

    let manifest = resolved.manifest.expect("bundled manifest");
    assert_eq!(manifest.get("name").and_then(serde_json::Value::as_str), Some("@fastify/error"));
    mock.assert_async().await;
    drop(store_dir_keep);
}

/// <https://github.com/pnpm/pnpm/issues/15037>
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pinned_resolution_read_parks_on_an_in_flight_prefetch() {
    let (store_dir_keep, store_path) = tempdir_with_leaked_path();
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/pkg.tgz")
        .with_status(200)
        .expect(1)
        .with_chunked_body(|writer| {
            std::thread::sleep(Duration::from_millis(300));
            writer.write_all(FASTIFY_ERROR_TARBALL)
        })
        .create_async()
        .await;
    let url = format!("{}/pkg.tgz", server.url());
    let client: &'static ThrottledClient = Box::leak(Box::new(ThrottledClient::default()));
    let auth_headers: &'static AuthHeaders = Box::leak(Box::new(AuthHeaders::default()));
    let pkg_integrity: &'static ssri::Integrity =
        Box::leak(Box::new(integrity(FASTIFY_ERROR_INTEGRITY)));
    let url: &'static str = Box::leak(url.into_boxed_str());
    let mem_cache: &'static MemCache = Box::leak(Box::new(MemCache::default()));
    let cache_key = package_mem_cache_key(url, Some(pkg_integrity), false);

    let ingest_task = tokio::spawn(async move {
        ingest(client, auth_headers, url, pkg_integrity, store_path)
            .run_with_mem_cache::<SilentReporter>(mem_cache)
            .await
    });
    wait_until_claimed(mem_cache, &cache_key).await;

    let resolved = resolution_read(client, auth_headers, url, pkg_integrity, store_path)
        .run::<SilentReporter>(Some(mem_cache))
        .await
        .expect("the read parks on the in-flight extraction");
    ingest_task.await.expect("join ingest").expect("prefetch finishes");

    let manifest = resolved.manifest.expect("bundled manifest");
    assert_eq!(manifest.get("name").and_then(serde_json::Value::as_str), Some("@fastify/error"));
    mock.assert_async().await;
    drop(store_dir_keep);
}

/// <https://github.com/pnpm/pnpm/issues/15037>
#[tokio::test]
async fn pinned_resolution_read_recovers_manifest_from_a_files_only_slot() {
    let (store_dir_keep, store_path) = tempdir_with_leaked_path();
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/pkg.tgz")
        .with_status(200)
        .with_body(FASTIFY_ERROR_TARBALL)
        .expect(0)
        .create_async()
        .await;
    let url = format!("{}/pkg.tgz", server.url());
    let client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let pkg_integrity = integrity(FASTIFY_ERROR_INTEGRITY);
    let mem_cache = MemCache::default();

    let cas_file = store_dir_keep.path().join("package.json");
    std::fs::write(
        &cas_file,
        r#"{"name":"@fastify/error","version":"3.3.0","dependencies":{"foo":"1.0.0"},"description":"dropped"}"#,
    )
    .expect("write cas package.json");
    let mut files = HashMap::new();
    files.insert("package.json".to_string(), cas_file.into());
    mem_cache.insert(
        package_mem_cache_key(&url, Some(&pkg_integrity), false),
        Arc::new(RwLock::new(CacheValue::Available(CachedTarball::from_files(files)))),
    );

    let resolved = resolution_read(&client, &auth_headers, &url, &pkg_integrity, store_path)
        .run::<SilentReporter>(Some(&mem_cache))
        .await
        .expect("the read takes package.json from the files-only slot");

    let manifest = resolved.manifest.expect("bundled manifest");
    assert_eq!(manifest.get("name").and_then(serde_json::Value::as_str), Some("@fastify/error"));
    assert_eq!(manifest.get("version").and_then(serde_json::Value::as_str), Some("3.3.0"));
    assert_eq!(manifest["dependencies"]["foo"].as_str(), Some("1.0.0"));
    assert_eq!(manifest.get("description"), None);
    mock.assert_async().await;
    drop(store_dir_keep);
}

/// <https://github.com/pnpm/pnpm/issues/15037>
#[tokio::test]
async fn files_only_slot_rejects_an_oversized_cached_package_json() {
    let (store_dir_keep, store_path) = tempdir_with_leaked_path();
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/pkg.tgz")
        .with_status(200)
        .with_body(FASTIFY_ERROR_TARBALL)
        .expect(0)
        .create_async()
        .await;
    let url = format!("{}/pkg.tgz", server.url());
    let client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let pkg_integrity = integrity(FASTIFY_ERROR_INTEGRITY);
    let mem_cache = MemCache::default();

    let cas_file = store_dir_keep.path().join("package.json");
    let file = std::fs::File::create(&cas_file).expect("create cas package.json");
    file.set_len(MAX_UNTRUSTED_PREALLOC_BYTES as u64 + 1)
        .expect("set oversized length");
    let mut files = HashMap::new();
    files.insert("package.json".to_string(), cas_file.into());
    mem_cache.insert(
        package_mem_cache_key(&url, Some(&pkg_integrity), false),
        Arc::new(RwLock::new(CacheValue::Available(CachedTarball::from_files(files)))),
    );

    let err = resolution_read(&client, &auth_headers, &url, &pkg_integrity, store_path)
        .run::<SilentReporter>(Some(&mem_cache))
        .await
        .expect_err("an oversized cached package.json is not a silent miss");
    assert!(matches!(err, TarballError::ReadTarballEntries(_)), "got {err:?}");
    mock.assert_async().await;
    drop(store_dir_keep);
}

fn slow_first_attempt_tarball_body(
    request_started: Arc<tokio::sync::Notify>,
) -> impl Fn(&mut dyn std::io::Write) -> std::io::Result<()> + Send + Sync + 'static {
    let first_attempt = std::sync::atomic::AtomicBool::new(true);
    move |writer| {
        if first_attempt.swap(false, std::sync::atomic::Ordering::SeqCst) {
            request_started.notify_one();
            std::thread::sleep(Duration::from_millis(500));
        }
        writer.write_all(FASTIFY_ERROR_TARBALL)
    }
}

/// <https://github.com/zkochan/pnpm-tasks/issues/23>
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_prefetch_wakes_waiter_to_take_over() {
    let (store_dir_keep, store_path) = tempdir_with_leaked_path();
    let mut server = mockito::Server::new_async().await;
    let request_started = Arc::new(tokio::sync::Notify::new());
    let mock = server
        .mock("GET", "/pkg.tgz")
        .with_status(200)
        .expect(2)
        .with_chunked_body(slow_first_attempt_tarball_body(Arc::clone(&request_started)))
        .create_async()
        .await;
    let url = format!("{}/pkg.tgz", server.url());
    let client: &'static ThrottledClient = Box::leak(Box::new(ThrottledClient::default()));
    let auth_headers: &'static AuthHeaders = Box::leak(Box::new(AuthHeaders::default()));
    let pkg_integrity: &'static ssri::Integrity =
        Box::leak(Box::new(integrity(FASTIFY_ERROR_INTEGRITY)));
    let url: &'static str = Box::leak(url.into_boxed_str());
    let mem_cache: &'static MemCache = Box::leak(Box::new(MemCache::default()));
    let cache_key = package_mem_cache_key(url, Some(pkg_integrity), false);

    let owner_task = tokio::spawn(async move {
        ingest(client, auth_headers, url, pkg_integrity, store_path)
            .run_with_mem_cache::<SilentReporter>(mem_cache)
            .await
    });
    wait_until_claimed(mem_cache, &cache_key).await;
    request_started.notified().await;

    let waiter_task = tokio::spawn(async move {
        resolution_read(client, auth_headers, url, pkg_integrity, store_path)
            .run::<SilentReporter>(Some(mem_cache))
            .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    owner_task.abort();
    let _ = owner_task.await;

    let resolved = tokio::time::timeout(Duration::from_secs(5), waiter_task)
        .await
        .expect("waiter must not hang after owner cancellation")
        .expect("join waiter")
        .expect("waiter takes over the fetch and resolves");
    let manifest = resolved.manifest.expect("bundled manifest");
    assert_eq!(manifest.get("name").and_then(serde_json::Value::as_str), Some("@fastify/error"));
    mock.assert_async().await;
    drop(store_dir_keep);
}

/// <https://github.com/zkochan/pnpm-tasks/issues/23>
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_pinned_resolution_read_releases_slot_for_next_caller() {
    let (store_dir_keep, store_path) = tempdir_with_leaked_path();
    let mut server = mockito::Server::new_async().await;
    let request_started = Arc::new(tokio::sync::Notify::new());
    let mock = server
        .mock("GET", "/pkg.tgz")
        .with_status(200)
        .expect(2)
        .with_chunked_body(slow_first_attempt_tarball_body(Arc::clone(&request_started)))
        .create_async()
        .await;
    let url = format!("{}/pkg.tgz", server.url());
    let client: &'static ThrottledClient = Box::leak(Box::new(ThrottledClient::default()));
    let auth_headers: &'static AuthHeaders = Box::leak(Box::new(AuthHeaders::default()));
    let pkg_integrity: &'static ssri::Integrity =
        Box::leak(Box::new(integrity(FASTIFY_ERROR_INTEGRITY)));
    let url: &'static str = Box::leak(url.into_boxed_str());
    let mem_cache: &'static MemCache = Box::leak(Box::new(MemCache::default()));
    let cache_key = package_mem_cache_key(url, Some(pkg_integrity), false);

    let read_task = tokio::spawn(async move {
        resolution_read(client, auth_headers, url, pkg_integrity, store_path)
            .run::<SilentReporter>(Some(mem_cache))
            .await
    });
    wait_until_claimed(mem_cache, &cache_key).await;
    crate::alias_available_cache_entry(mem_cache, &cache_key, "alias".to_owned());
    assert!(!mem_cache.contains_key("alias"));
    request_started.notified().await;
    read_task.abort();
    let _ = read_task.await;

    let files = tokio::time::timeout(
        Duration::from_secs(5),
        ingest(client, auth_headers, url, pkg_integrity, store_path)
            .run_with_mem_cache::<SilentReporter>(mem_cache),
    )
    .await
    .expect("subsequent ingest must not hang on a cancelled resolution read")
    .expect("ingest succeeds after previous owner was cancelled");
    assert!(files.contains_key("package.json"));
    crate::alias_available_cache_entry(mem_cache, &cache_key, "alias".to_owned());
    assert!(mem_cache.contains_key("alias"));
    mock.assert_async().await;
    drop(store_dir_keep);
}

/// An unpinned resolve-time read of the manifest at `manifest_subdir` of the
/// archive `body`, served at `/pkg.tgz`.
async fn read_unpinned_archive(
    body: Vec<u8>,
    manifest_subdir: Option<&str>,
) -> Option<serde_json::Value> {
    let (store_dir_keep, store_path) = tempdir_with_leaked_path();
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/pkg.tgz")
        .with_status(200)
        .with_body(body)
        .create_async()
        .await;
    let url = format!("{}/pkg.tgz", server.url());
    let client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let resolved = FetchTarballForResolution {
        http_client: &client,
        store: crate::ResolutionStore { dir: store_path, index_writer: None },
        package: crate::TarballPackage {
            integrity_kind: crate::IntegrityKind::Resource,
            integrity: None,
            unpacked_size: None,
            file_count: None,
            url: &url,
            id: &url,
        },
        auth_headers: &auth_headers,
        retry_opts: fast_retry_opts(),
        tar_limits: crate::TarLimits::default(),
        manifest_subdir,
        revision_addressed: false,
    }
    .run::<SilentReporter>(None)
    .await
    .expect("read the archive");
    mock.assert_async().await;
    drop(store_dir_keep);
    resolved.manifest
}

/// A `package.json` that keeps no bundled field still tells the resolver
/// the archive has a manifest, one that names no package.
#[tokio::test]
async fn resolution_read_reports_a_manifest_that_keeps_no_field_as_empty() {
    for manifest in [&b"{}"[..], br#"{"private":true}"#, b"not json"] {
        let body = gzipped_tar(&[("package/package.json", manifest)]);
        assert_eq!(
            read_unpinned_archive(body, None).await,
            Some(serde_json::json!({})),
            "manifest {}",
            String::from_utf8_lossy(manifest),
        );
    }
}

/// The placeholder extraction writes for an archive without a
/// `package.json` is not the package's manifest.
#[tokio::test]
async fn resolution_read_reports_no_manifest_for_an_archive_without_one() {
    let without = gzipped_tar(&[("package/README.md", b"readme")]);
    assert_eq!(read_unpinned_archive(without, None).await, None);
}

/// A pinned read of the files-only cache slot whose root `package.json` is
/// `package_json`.
async fn read_files_only_slot(package_json: &[u8]) -> Option<serde_json::Value> {
    let (store_dir_keep, store_path) = tempdir_with_leaked_path();
    let url = "http://127.0.0.1:9/pkg.tgz";
    let client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let pkg_integrity = integrity(FASTIFY_ERROR_INTEGRITY);
    let mem_cache = MemCache::default();
    let cas_file = store_dir_keep.path().join("package.json");
    std::fs::write(&cas_file, package_json).expect("write cas package.json");
    let mut files = HashMap::new();
    files.insert("package.json".to_string(), cas_file.into());
    mem_cache.insert(
        package_mem_cache_key(url, Some(&pkg_integrity), false),
        Arc::new(RwLock::new(CacheValue::Available(CachedTarball::from_files(files)))),
    );

    let resolved = resolution_read(&client, &auth_headers, url, &pkg_integrity, store_path)
        .run::<SilentReporter>(Some(&mem_cache))
        .await
        .expect("the read takes package.json from the files-only slot");
    drop(store_dir_keep);
    resolved.manifest
}

/// A files-only slot no longer says whether extraction wrote the root
/// `package.json`, so the same bytes must resolve the same way from the
/// slot as from a fresh fetch.
#[tokio::test]
async fn fresh_and_files_only_reads_agree_on_a_root_manifest() {
    for (package_json, expected) in [
        (crate::PLACEHOLDER_PACKAGE_JSON, None),
        (br#"{"_pnpmPlaceholder":"x"}"#, Some(serde_json::json!({}))),
        (
            br#"{"_pnpmPlaceholder":"x","version":"1.0.0"}"#,
            Some(serde_json::json!({ "version": "1.0.0" })),
        ),
        (b"{}", Some(serde_json::json!({}))),
    ] {
        let shown = String::from_utf8_lossy(package_json);
        let fresh =
            read_unpinned_archive(gzipped_tar(&[("package/package.json", package_json)]), None)
                .await;
        assert_eq!(fresh, expected, "fresh read of {shown}");
        assert_eq!(
            read_files_only_slot(package_json).await,
            expected,
            "files-only read of {shown}",
        );
    }
}

/// pnpm writes its placeholder only at the archive root, so a subdirectory
/// manifest is read whatever fields it carries.
#[tokio::test]
async fn pinned_resolution_read_keeps_a_subdirectory_manifest_with_a_placeholder_field() {
    let (store_dir_keep, store_path) = tempdir_with_leaked_path();
    let url = "http://127.0.0.1:9/pkg.tgz";
    let client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let pkg_integrity = integrity(FASTIFY_ERROR_INTEGRITY);
    let mem_cache = MemCache::default();
    let cas_file = store_dir_keep.path().join("package.json");
    std::fs::write(&cas_file, r#"{"name":"sub","_pnpmPlaceholder":"x"}"#)
        .expect("write cas package.json");
    let mut files = HashMap::new();
    files.insert("packages/sub/package.json".to_string(), cas_file.into());
    mem_cache.insert(
        package_mem_cache_key(url, Some(&pkg_integrity), false),
        Arc::new(RwLock::new(CacheValue::Available(CachedTarball::from_files(files)))),
    );

    let mut read = resolution_read(&client, &auth_headers, url, &pkg_integrity, store_path);
    read.manifest_subdir = Some("/packages/sub");
    let resolved = read
        .run::<SilentReporter>(Some(&mem_cache))
        .await
        .expect("the read takes the subdirectory manifest from the slot");

    assert_eq!(resolved.manifest, Some(serde_json::json!({ "name": "sub" })));
    drop(store_dir_keep);
}

/// A `#path:` package is named by its own manifest, not the archive root's.
#[tokio::test]
async fn resolution_read_reports_a_nameless_subdirectory_manifest_as_empty() {
    for manifest in [&b"{}"[..], b"not json"] {
        let body = gzipped_tar(&[
            ("package/package.json", br#"{"name":"repo-root"}"#),
            ("package/packages/foo/package.json", manifest),
        ]);
        assert_eq!(
            read_unpinned_archive(body, Some("/packages/foo")).await,
            Some(serde_json::json!({})),
            "manifest {}",
            String::from_utf8_lossy(manifest),
        );
    }
}
