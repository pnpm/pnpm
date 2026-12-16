use std::sync::Arc;

use mockito::Matcher;
use pnpm_resolving_resolver_base::NetworkPolicy;

use super::{
    ABBREVIATED_META_DIR,
    AuthHeaders,
    InMemoryPackageMetaCache,
    PACKAGE_BODY,
    PickPackageContext,
    PickPackageOptions,
    RetryOpts,
    STALE_PACKAGE_BODY,
    TempDir,
    ThrottledClient,
    assert_eq,
    default_opts,
    get_pkg_mirror_path,
    persist_meta_to_mirror,
    pick_package,
    range_spec,
    shared_packument_fetch_locker,
    version_spec,
};
use crate::{
    mirror::{
        MetaHeaders,
        save_meta_indexed_with_headers,
        test_stats,
    },
    pick_package::PackageMetaCache,
};

fn make_ctx<'a>(
    meta_cache: &'a InMemoryPackageMetaCache,
    fetch_locker: &'a crate::PackumentFetchLocker,
    cache_dir: &'a std::path::Path,
    http_client: &'a ThrottledClient,
    auth_headers: &'a AuthHeaders,
) -> PickPackageContext<'a, InMemoryPackageMetaCache> {
    PickPackageContext {
        pnpr_format: None,
        full_metadata: false,
        needs_full_metadata_for: None,
        filter_metadata: false,
        cache_policy: crate::MetadataCachePolicy {
            network: NetworkPolicy::Online,
            ignore_missing_time_field: false,
        },
        store_view: None,
        metadata: crate::MetadataRequestContext {
            meta_cache,
            fetch_locker,
            cache_dir: Some(cache_dir),
            http: crate::MetadataHttpClient {
                http_client,
                auth_headers,
                retry_opts: RetryOpts::default(),
            },
        },
    }
}

#[tokio::test]
async fn cold_range_pick_probes_mirror_headers_at_most_once() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_header("etag", r#"W/"fresh""#)
        .with_body(PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;

    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let mirror_path =
        get_pkg_mirror_path(cache_dir.path(), ABBREVIATED_META_DIR, &registry, "acme")
            .expect("mirror path");
    test_stats::reset(&mirror_path);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = make_ctx(&meta_cache, &fetch_locker, cache_dir.path(), &http_client, &auth_headers);

    let result = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &default_opts(&registry))
        .await
        .expect("pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.1.0");
    mock.assert_async().await;

    let counts = test_stats::snapshot(&mirror_path);
    assert_eq!(counts.header_probes, 1);
    assert_eq!(counts.meta_loads, 0);
}

#[tokio::test]
async fn cold_lowest_version_pick_probes_mirror_headers_at_most_once() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_header("etag", r#"W/"fresh""#)
        .with_body(PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;

    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let mirror_path =
        get_pkg_mirror_path(cache_dir.path(), ABBREVIATED_META_DIR, &registry, "acme")
            .expect("mirror path");
    test_stats::reset(&mirror_path);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = make_ctx(&meta_cache, &fetch_locker, cache_dir.path(), &http_client, &auth_headers);
    let opts = PickPackageOptions { pick_lowest_version: true, ..default_opts(&registry) };

    let result =
        pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.0.0");
    mock.assert_async().await;

    let counts = test_stats::snapshot(&mirror_path);
    assert_eq!(counts.header_probes, 1);
    assert_eq!(counts.meta_loads, 0);
}

#[tokio::test]
async fn cold_exact_version_pick_opens_mirror_once() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_header("etag", r#"W/"fresh""#)
        .with_body(PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;

    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let mirror_path =
        get_pkg_mirror_path(cache_dir.path(), ABBREVIATED_META_DIR, &registry, "acme")
            .expect("mirror path");
    test_stats::reset(&mirror_path);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = make_ctx(&meta_cache, &fetch_locker, cache_dir.path(), &http_client, &auth_headers);
    let opts = PickPackageOptions { pick_lowest_version: true, ..default_opts(&registry) };

    let result =
        pick_package(&ctx, &version_spec("acme", "1.1.0"), &opts).await.expect("pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.1.0");
    mock.assert_async().await;

    let counts = test_stats::snapshot(&mirror_path);
    assert_eq!(counts.header_probes + counts.meta_loads, 1);
}

#[tokio::test]
async fn warm_miss_pick_reuses_probed_etag_without_reopening_mirror() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .match_header("if-none-match", r#"W/"stale""#)
        .match_header("cache-control", Matcher::Missing)
        .with_status(200)
        .with_header("etag", r#"W/"fresh""#)
        .with_body(PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;

    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let mut stale: pnpm_registry::Package =
        serde_json::from_str(STALE_PACKAGE_BODY).expect("parse stale packument");
    stale.etag = Some(r#"W/"stale""#.to_string());
    persist_meta_to_mirror(cache_dir.path(), ABBREVIATED_META_DIR, &registry, &stale)
        .expect("warm mirror");

    let mirror_path =
        get_pkg_mirror_path(cache_dir.path(), ABBREVIATED_META_DIR, &registry, "acme")
            .expect("mirror path");
    test_stats::reset(&mirror_path);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = make_ctx(&meta_cache, &fetch_locker, cache_dir.path(), &http_client, &auth_headers);

    let result = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &default_opts(&registry))
        .await
        .expect("pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.1.0");
    mock.assert_async().await;

    let counts = test_stats::snapshot(&mirror_path);
    assert_eq!(counts.header_probes, 1);
    assert_eq!(counts.meta_loads, 0);
}

#[tokio::test]
async fn warm_uncacheable_lowest_pick_probes_once_and_revalidates_with_etag() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .match_header("if-none-match", r#"W/"uncacheable""#)
        .match_header("cache-control", "no-cache")
        .with_status(200)
        .with_header("etag", r#"W/"fresh""#)
        .with_body(PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;

    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let mirror_path =
        get_pkg_mirror_path(cache_dir.path(), ABBREVIATED_META_DIR, &registry, "acme")
            .expect("mirror path");
    let stale: pnpm_registry::Package =
        serde_json::from_str(STALE_PACKAGE_BODY).expect("parse stale packument");
    let headers = MetaHeaders::new(&stale, Some(r#"W/"uncacheable""#), true);
    save_meta_indexed_with_headers(&mirror_path, &stale, &headers).expect("seed uncacheable");
    test_stats::reset(&mirror_path);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = make_ctx(&meta_cache, &fetch_locker, cache_dir.path(), &http_client, &auth_headers);
    let opts = PickPackageOptions { pick_lowest_version: true, ..default_opts(&registry) };

    let result =
        pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.0.0");
    mock.assert_async().await;

    let counts = test_stats::snapshot(&mirror_path);
    assert_eq!(counts.header_probes, 1);
    assert_eq!(counts.meta_loads, 0);
}

#[tokio::test]
async fn cached_mirror_uncacheable_lowest_pick_probes_once_across_fallthrough() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .match_header("if-none-match", r#"W/"uncacheable""#)
        .match_header("cache-control", "no-cache")
        .with_status(200)
        .with_header("etag", r#"W/"fresh""#)
        .with_body(PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;

    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let mirror_path =
        get_pkg_mirror_path(cache_dir.path(), ABBREVIATED_META_DIR, &registry, "acme")
            .expect("mirror path");
    let stale: pnpm_registry::Package =
        serde_json::from_str(STALE_PACKAGE_BODY).expect("parse stale packument");
    let headers = MetaHeaders::new(&stale, Some(r#"W/"uncacheable""#), true);
    save_meta_indexed_with_headers(&mirror_path, &stale, &headers).expect("seed uncacheable");

    let meta_cache = InMemoryPackageMetaCache::default();
    meta_cache.set_unverified(format!("{registry}\x00acme"), Arc::new(stale), None);
    test_stats::reset(&mirror_path);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = make_ctx(&meta_cache, &fetch_locker, cache_dir.path(), &http_client, &auth_headers);
    let opts = PickPackageOptions { pick_lowest_version: true, ..default_opts(&registry) };

    let result =
        pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.0.0");
    mock.assert_async().await;

    let counts = test_stats::snapshot(&mirror_path);
    assert_eq!(counts.header_probes, 1);
    assert_eq!(counts.meta_loads, 0);
}

#[tokio::test]
async fn contended_dry_run_pick_reprobes_after_previous_holder_writes_mirror() {
    let mut server = mockito::Server::new_async().await;
    let first = server
        .mock("GET", "/acme")
        .match_header("if-none-match", Matcher::Missing)
        .with_status(200)
        .with_header("etag", r#"W/"written-by-first""#)
        .with_body(PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;
    let second = server
        .mock("GET", "/acme")
        .match_header("if-none-match", r#"W/"written-by-first""#)
        .with_status(304)
        .expect(1)
        .create_async()
        .await;

    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = make_ctx(&meta_cache, &fetch_locker, cache_dir.path(), &http_client, &auth_headers);
    let mut opts = default_opts(&registry);
    opts.request.dry_run = true;

    let spec = range_spec("acme", "^1.0.0");
    let pick_a = pick_package(&ctx, &spec, &opts);
    let pick_b = pick_package(&ctx, &spec, &opts);
    let (res_a, res_b) = tokio::try_join!(pick_a, pick_b).expect("both picks succeed");
    assert_eq!(res_a.picked_package.expect("picked a").version.to_string(), "1.1.0");
    assert_eq!(res_b.picked_package.expect("picked b").version.to_string(), "1.1.0");
    first.assert_async().await;
    second.assert_async().await;
}
