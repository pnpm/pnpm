use pretty_assertions::assert_eq;

use super::{
    super::{
        FetchFullMetadataCachedOptions,
        fetch_full_metadata_cached,
    },
    PACKAGE_BODY,
    no_retry_opts,
};
use crate::mirror::{
    FULL_META_DIR,
    get_pkg_mirror_path,
    load_meta,
    test_stats,
};
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
};
use tempfile::TempDir;

#[tokio::test]
async fn persist_returns_file_backed_package_matching_load_meta_without_reloading() {
    let mut server = mockito::Server::new_async().await;
    let body = PACKAGE_BODY.replace(
        r#""name": "acme","#,
        r#""name": "acme", "homepage": "https://acme.example","#,
    );
    let mock = server
        .mock("GET", "/acme")
        .match_header("if-none-match", mockito::Matcher::Missing)
        .with_status(200)
        .with_header("etag", r#"W/"fresh""#)
        .with_body(body)
        .expect(1)
        .create_async()
        .await;

    let cache = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let mirror_path =
        get_pkg_mirror_path(cache.path(), FULL_META_DIR, &registry, "acme").expect("path");
    test_stats::reset(&mirror_path);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let opts = FetchFullMetadataCachedOptions {
        pnpr_format: false,
        registry: &registry,
        cache_dir: Some(cache.path()),
        full_metadata: true,
        filter_metadata: false,
        offline: false,
        priority: pnpm_network::UNPRIORITIZED,
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: no_retry_opts(),
        },
    };

    let fetched = crate::fetch_full_metadata_cached::fetch_full_metadata_cached_lazily_with_probe(
        "acme",
        &opts,
        Some(&crate::mirror::MirrorProbe::Missing),
        crate::metadata_cache_policy::MirrorAccess::ReadWrite,
    )
    .await
    .expect("200 -> ok")
    .meta;
    mock.assert_async().await;

    let counts = test_stats::snapshot(&mirror_path);
    assert_eq!(counts.meta_loads, 0);
    assert_eq!(counts.header_probes, 0);
    assert!(fetched.versions.all_fragments_file_backed());
    assert!(!fetched.versions.is_hydrated("1.0.0"));

    let reloaded = load_meta(&mirror_path).expect("mirror readable from disk");
    assert_eq!(fetched.name, reloaded.name);
    assert_eq!(fetched.dist_tags, reloaded.dist_tags);
    assert_eq!(fetched.time, reloaded.time);
    assert_eq!(fetched.modified, reloaded.modified);
    assert_eq!(fetched.etag, reloaded.etag);
    assert_eq!(fetched.homepage, reloaded.homepage);
    assert_eq!(
        fetched.versions
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        reloaded.versions
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
    );
    assert_eq!(fetched.versions.get("1.0.0"), reloaded.versions.get("1.0.0"));

    let mock_304 = server
        .mock("GET", "/acme")
        .match_header("if-none-match", r#"W/"fresh""#)
        .with_status(304)
        .expect(1)
        .create_async()
        .await;
    let eager = fetch_full_metadata_cached("acme", &opts).await.expect("304 ok");
    mock_304.assert_async().await;
    assert_eq!(eager.etag, reloaded.etag);
}
