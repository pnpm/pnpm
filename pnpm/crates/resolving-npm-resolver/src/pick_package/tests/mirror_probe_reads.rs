use std::sync::Arc;

use mockito::Matcher;
use pnpm_resolving_resolver_base::NetworkPolicy;

use super::{
    super::{
        InMemoryPackageMetaCache,
        PickPackageContext,
        PickPackageOptions,
        persist_meta_to_mirror,
        pick_package,
        shared_packument_fetch_locker,
    },
    PACKAGE_BODY,
    STALE_PACKAGE_BODY,
    default_opts,
    range_spec,
    version_spec,
};
use crate::{
    mirror::{
        ABBREVIATED_META_DIR,
        MetaHeaders,
        get_pkg_mirror_path,
        save_meta_indexed_with_headers,
        test_stats,
    },
    pick_package::PackageMetaCache,
};
use pnpm_network::{
    AuthHeaders,
    RetryOpts,
    ThrottledClient,
};
use pretty_assertions::assert_eq;
use tempfile::TempDir;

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

async fn read_http_request(stream: &mut tokio::net::TcpStream) -> String {
    use tokio::io::AsyncReadExt;

    let mut buf = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        let n = stream.read(&mut chunk).await.expect("read http request");
        assert!(n > 0, "unexpected eof reading http request");
        buf.extend_from_slice(&chunk[..n]);
        if buf
            .windows(4)
            .any(|window| window == b"\r\n\r\n")
        {
            return String::from_utf8_lossy(&buf).into_owned();
        }
    }
}

async fn write_http_response(
    mut stream: tokio::net::TcpStream,
    status: &str,
    etag: Option<&str>,
    body: &str,
) {
    use tokio::io::AsyncWriteExt;

    let etag_line = etag.map_or_else(String::new, |tag| format!("ETag: {tag}\r\n"));
    let response = format!(
        "HTTP/1.1 {status}\r\n{etag_line}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len(),
    );
    stream.write_all(response.as_bytes()).await.expect("write response");
    stream.shutdown().await.expect("shutdown response");
}

#[tokio::test]
async fn contended_dry_run_pick_reprobes_after_previous_holder_writes_mirror() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("http://{addr}/");
    let mirror_path =
        get_pkg_mirror_path(cache_dir.path(), ABBREVIATED_META_DIR, &registry, "acme")
            .expect("mirror path");
    test_stats::reset(&mirror_path);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = make_ctx(&meta_cache, &fetch_locker, cache_dir.path(), &http_client, &auth_headers);
    let mut opts = default_opts(&registry);
    opts.request.dry_run = true;
    let spec = range_spec("acme", "^1.0.0");

    // Start pick A and wait until it has probed, acquired the permit, and sent
    // its registry request.
    let driver = async {
        let (mut first_stream, _) = listener.accept().await.expect("accept first");
        let first_req = read_http_request(&mut first_stream).await;
        assert!(
            !first_req.to_ascii_lowercase().contains("if-none-match:"),
            "first request should not send If-None-Match: {first_req}",
        );

        // Start pick B while pick A still holds the fetch permit, and wait
        // until pick B completes its initial pre-permit probe before releasing
        // pick A's response.
        let pick_b_fut = pick_package(&ctx, &spec, &opts);
        tokio::pin!(pick_b_fut);
        let release_first = async {
            while test_stats::snapshot(&mirror_path).header_probes < 2 {
                tokio::task::yield_now().await;
            }
            for _ in 0..8 {
                tokio::task::yield_now().await;
            }
            write_http_response(
                first_stream,
                "200 OK",
                Some(r#"W/"written-by-first""#),
                PACKAGE_BODY,
            )
            .await;
        };
        tokio::select! {
            biased;
            res = &mut pick_b_fut => panic!("pick_b finished before pick_a responded: {res:?}"),
            () = release_first => {}
        }
        let await_pick_b = async { pick_b_fut.await.expect("pick_b succeeds") };
        let respond_second = async {
            let (mut second_stream, _) = listener.accept().await.expect("accept second");
            let second_req = read_http_request(&mut second_stream).await;
            assert!(
                second_req.to_ascii_lowercase().contains(r#"if-none-match: w/"written-by-first""#),
                "second request must re-probe and send ETag written by pick_a: {second_req}",
            );
            write_http_response(second_stream, "304 Not Modified", None, "").await;
        };
        let (res_b, ()) = tokio::join!(await_pick_b, respond_second);
        res_b
    };
    let run_pick_a = async {
        let writer_cache = InMemoryPackageMetaCache::default();
        let writer =
            make_ctx(&writer_cache, &fetch_locker, cache_dir.path(), &http_client, &auth_headers);
        pick_package(&writer, &spec, &default_opts(&registry)).await.expect("pick_a succeeds")
    };
    let pick_a = tokio::join!(driver, run_pick_a);

    assert_eq!(pick_a.1.picked_package.expect("picked a").version.to_string(), "1.1.0");
    assert_eq!(pick_a.0.picked_package.expect("picked b").version.to_string(), "1.1.0");
}

#[tokio::test]
async fn contended_pick_drops_probe_after_release_age_upgrade_writes_mirror() {
    let mut server = mockito::Server::new_async().await;
    let upgrade_mock = server
        .mock("GET", "/acme")
        .match_header("if-none-match", r#"W/"old""#)
        .with_status(200)
        .with_header("cache-control", "no-cache")
        .with_header("etag", r#"W/"upgraded""#)
        .with_body(PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;
    let reval_mock = server
        .mock("GET", "/acme")
        .match_header("if-none-match", r#"W/"upgraded""#)
        .match_header("cache-control", "no-cache")
        .with_status(200)
        .with_header("etag", r#"W/"latest""#)
        .with_body(PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;

    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let mirror_path =
        get_pkg_mirror_path(cache_dir.path(), ABBREVIATED_META_DIR, &registry, "acme")
            .expect("mirror path");
    let mut stale: pnpm_registry::Package =
        serde_json::from_str(STALE_PACKAGE_BODY).expect("parse stale packument");
    stale.time = None;
    stale.modified = Some("2026-01-15T12:00:00.000Z".to_string());
    let stale_arc = Arc::new(stale.clone());
    let old_headers = MetaHeaders {
        full_etag: Some(r#"W/"old""#.to_string()),
        ..MetaHeaders::new(&stale, Some(r#"W/"old""#), true)
    };
    save_meta_indexed_with_headers(&mirror_path, &stale, &old_headers).expect("seed uncacheable");

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let fetch_locker = shared_packument_fetch_locker();
    let meta_cache_b = InMemoryPackageMetaCache::default();
    let cache_key = format!("{registry}\x00acme");
    meta_cache_b.set_unverified(cache_key.clone(), Arc::clone(&stale_arc), None);
    let ctx_b =
        make_ctx(&meta_cache_b, &fetch_locker, cache_dir.path(), &http_client, &auth_headers);
    let meta_cache_a = InMemoryPackageMetaCache::default();
    meta_cache_a.set_unverified(cache_key.clone(), stale_arc, None);
    let ctx_a =
        make_ctx(&meta_cache_a, &fetch_locker, cache_dir.path(), &http_client, &auth_headers);

    test_stats::reset(&mirror_path);
    let limit = fetch_locker.limit_for(&cache_key);
    let permit = limit.acquire().await.expect("acquire permit");

    let spec = range_spec("acme", "^1.0.0");
    let mut opts_b = default_opts(&registry);
    opts_b.pick_lowest_version = true;
    let pick_b_fut = pick_package(&ctx_b, &spec, &opts_b);
    tokio::pin!(pick_b_fut);

    tokio::select! {
        biased;
        res = &mut pick_b_fut => panic!("pick_b finished while permit held: {res:?}"),
        () = async {
            while test_stats::snapshot(&mirror_path).header_probes < 1 {
                tokio::task::yield_now().await;
            }
            for _ in 0..8 {
                tokio::task::yield_now().await;
            }
            // Pick A upgrades via cached_pick under the separate release-age
            // upgrade semaphore and writes W/"upgraded" to disk.
            let mut opts_a = default_opts(&registry);
            opts_a.policy.published_by =
                Some("2025-12-01T00:00:00.000Z".parse().expect("timestamp"));
            pick_package(&ctx_a, &spec, &opts_a).await.expect("upgrade pick succeeds");
            drop(permit);
        } => {}
    }

    let result_b = pick_b_fut.await.expect("pick_b succeeds");
    assert_eq!(result_b.picked_package.expect("picked b").version.to_string(), "1.0.0");
    upgrade_mock.assert_async().await;
    reval_mock.assert_async().await;
}

#[tokio::test]
async fn offline_exact_pick_reprobes_when_mirror_created_while_waiting_on_permit() {
    let cache_dir = TempDir::new().expect("tempdir");
    let registry = "https://registry.example/";
    let mirror_path = get_pkg_mirror_path(cache_dir.path(), ABBREVIATED_META_DIR, registry, "acme")
        .expect("mirror path");
    test_stats::reset(&mirror_path);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let mut ctx =
        make_ctx(&meta_cache, &fetch_locker, cache_dir.path(), &http_client, &auth_headers);
    ctx.cache_policy.network = NetworkPolicy::Offline;

    let cache_key = format!("{registry}\x00acme");
    let limit = fetch_locker.limit_for(&cache_key);
    let permit = limit.acquire().await.expect("acquire permit");

    let spec = version_spec("acme", "1.1.0");
    let opts = default_opts(registry);
    let pick_fut = pick_package(&ctx, &spec, &opts);
    tokio::pin!(pick_fut);

    tokio::select! {
        biased;
        res = &mut pick_fut => panic!("offline pick finished while permit held: {res:?}"),
        () = async {
            while test_stats::snapshot(&mirror_path).header_probes
                + test_stats::snapshot(&mirror_path).meta_loads
                < 1
            {
                tokio::task::yield_now().await;
            }
            for _ in 0..8 {
                tokio::task::yield_now().await;
            }
            let meta: pnpm_registry::Package =
                serde_json::from_str(PACKAGE_BODY).expect("parse packument");
            persist_meta_to_mirror(cache_dir.path(), ABBREVIATED_META_DIR, registry, &meta)
                .expect("external process writes mirror");
            drop(permit);
        } => {}
    }

    let result = pick_fut.await.expect("offline pick finds externally written mirror");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.1.0");
}

#[tokio::test]
async fn fetch_failure_disk_fallback_recovers_mirror_created_after_missing_probe() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .with_status(404)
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

    let cache_key = format!("{registry}\x00acme");
    let limit = fetch_locker.limit_for(&cache_key);
    let permit = limit.acquire().await.expect("acquire permit");

    let spec = range_spec("acme", "^1.0.0");
    let opts = default_opts(&registry);
    let pick_fut = pick_package(&ctx, &spec, &opts);
    tokio::pin!(pick_fut);

    let seed_external = async {
        while test_stats::snapshot(&mirror_path).header_probes < 1 {
            tokio::task::yield_now().await;
        }
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        let meta: pnpm_registry::Package =
            serde_json::from_str(PACKAGE_BODY).expect("parse packument");
        persist_meta_to_mirror(cache_dir.path(), ABBREVIATED_META_DIR, &registry, &meta)
            .expect("external process writes mirror");
        drop(permit);
    };
    tokio::select! {
        biased;
        res = &mut pick_fut => panic!("pick finished while permit held: {res:?}"),
        () = seed_external => {}
    }

    let result = pick_fut.await.expect("disk_fallback recovers externally created mirror");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.1.0");
    mock.assert_async().await;
}

#[tokio::test]
async fn online_lowest_pick_rejects_uncacheable_mirror_written_externally() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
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
    let cacheable_headers = MetaHeaders::new(&stale, Some(r#"W/"cacheable""#), false);
    save_meta_indexed_with_headers(&mirror_path, &stale, &cacheable_headers)
        .expect("seed cacheable mirror");

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let cache_key = format!("{registry}\x00acme");
    meta_cache.set_unverified(cache_key.clone(), Arc::new(stale), None);
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = make_ctx(&meta_cache, &fetch_locker, cache_dir.path(), &http_client, &auth_headers);
    test_stats::reset(&mirror_path);

    let limit = fetch_locker.limit_for(&cache_key);
    let permit = limit.acquire().await.expect("acquire permit");

    let spec = range_spec("acme", "^1.1.0");
    let opts = PickPackageOptions { pick_lowest_version: true, ..default_opts(&registry) };
    let pick_fut = pick_package(&ctx, &spec, &opts);
    tokio::pin!(pick_fut);

    let replace_external = async {
        while test_stats::snapshot(&mirror_path).header_probes < 1 {
            tokio::task::yield_now().await;
        }
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        let full: pnpm_registry::Package =
            serde_json::from_str(PACKAGE_BODY).expect("parse packument");
        let uncacheable_headers = MetaHeaders::new(&full, Some(r#"W/"uncacheable""#), true);
        save_meta_indexed_with_headers(&mirror_path, &full, &uncacheable_headers)
            .expect("external process writes uncacheable mirror");
        drop(permit);
    };
    tokio::select! {
        biased;
        res = &mut pick_fut => panic!("pick finished while permit held: {res:?}"),
        () = replace_external => {}
    }

    let result = pick_fut.await.expect("pick revalidates against registry");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.1.0");
    mock.assert_async().await;
}

#[tokio::test]
async fn preview_reuses_a_fetched_packument_without_writing_the_mirror() {
    let mut server = mockito::Server::new_async().await;
    let request = server
        .mock("GET", "/acme")
        .with_body(PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let cache_dir = TempDir::new().unwrap();
    let cache = InMemoryPackageMetaCache::for_preview();
    let locker = shared_packument_fetch_locker();
    let client = ThrottledClient::default();
    let headers = AuthHeaders::default();
    let ctx = make_ctx(&cache, &locker, cache_dir.path(), &client, &headers);
    let opts = default_opts(&registry);
    for _ in 0..2 {
        let result = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts)
            .await
            .unwrap();
        assert_eq!(result.picked_package.unwrap().version.to_string(), "1.1.0");
    }
    request.assert_async().await;
    assert!(
        std::fs::read_dir(cache_dir.path())
            .unwrap()
            .next()
            .is_none(),
    );
}
