use super::{
    super::body_bytes,
    get,
    packument,
    tar_registry_config,
};
use crate::server::{
    package_tar_and_tgz,
    public_cache_blob,
};
use axum::{
    body::Body,
    http::{
        Request,
        StatusCode,
    },
};
use pnpr::router;
use std::{
    path::Path,
    time::Duration,
};
use tempfile::TempDir;
use tower::ServiceExt;

fn config(upstream: &str, storage: &Path) -> pnpr_config::Config {
    let mut config = tar_registry_config(upstream, storage);
    let npm = config.routing.upstreams.get_mut("npmjs").unwrap();
    npm.caching.immutable_tarballs = true;
    npm.caching.packument_ttl = Some(Duration::ZERO);
    config
}

#[tokio::test]
async fn cached_downloads_survive_expiry_and_restart_until_metadata_removes_the_version() {
    let mut upstream = mockito::Server::new_async().await;
    let (tar, archive) = package_tar_and_tgz(r#"{"name":"foo","version":"1.0.0"}"#);
    let filename = "original-build.tgz";
    let origin_path = format!("/foo/-/{filename}");
    let metadata = upstream
        .mock("GET", "/foo")
        .with_body(packument(&upstream.url(), filename, &archive))
        .expect(1)
        .create_async()
        .await;
    let download = upstream
        .mock("GET", origin_path.as_str())
        .with_body(&archive)
        .expect(1)
        .create_async()
        .await;
    let storage = TempDir::new().unwrap();
    let config = config(&upstream.url(), storage.path());
    let filename_url = format!("/npm/~npmjs{origin_path}");
    let warm = get(&router(config.clone()), &filename_url).await;
    assert_eq!(body_bytes(warm.into_body()).await, archive);
    let app = router(config);
    let version_url = "/npm/~npmjs/foo@1.0.0";
    for url in [filename_url.as_str(), version_url] {
        let response = get(&app, url).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_bytes(response.into_body()).await, archive);
    }
    let request = Request::get("/npm/~zstd/foo@1.0.0")
        .header("accept-encoding", "zstd")
        .body(Body::empty())
        .unwrap();
    let compressed = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(compressed.headers()["content-encoding"], "zstd");
    assert_eq!(zstd::decode_all(&body_bytes(compressed.into_body()).await[..]).unwrap(), tar);
    metadata.assert_async().await;
    metadata.remove_async().await;
    let removed = upstream
        .mock("GET", "/foo")
        .with_body(r#"{"name":"foo","versions":{}}"#)
        .expect_at_least(1)
        .create_async()
        .await;
    assert_eq!(get(&app, "/npm/~npmjs/foo").await.status(), StatusCode::OK);
    assert!(!public_cache_blob(storage.path(), "foo", filename).exists());
    for url in [filename_url.as_str(), version_url] {
        assert_eq!(get(&app, url).await.status(), StatusCode::NOT_FOUND);
    }
    removed.assert_async().await;
    download.assert_async().await;
}

#[tokio::test]
async fn an_archive_miss_rechecks_expired_metadata() {
    for url in ["/npm/~npmjs/foo/-/foo-1.0.0.tgz", "/npm/~npmjs/foo@1.0.0"] {
        let mut upstream = mockito::Server::new_async().await;
        let initial = upstream
            .mock("GET", "/foo")
            .with_body(packument(&upstream.url(), "foo-1.0.0.tgz", b"archive"))
            .expect(1)
            .create_async()
            .await;
        let storage = TempDir::new().unwrap();
        let app = router(config(&upstream.url(), storage.path()));
        assert_eq!(get(&app, "/npm/~npmjs/foo").await.status(), StatusCode::OK);
        initial.assert_async().await;
        initial.remove_async().await;
        let removed = upstream
            .mock("GET", "/foo")
            .with_status(404)
            .expect(1)
            .create_async()
            .await;
        let archive = upstream
            .mock("GET", "/foo/-/foo-1.0.0.tgz")
            .expect(0)
            .create_async()
            .await;
        assert_eq!(get(&app, url).await.status(), StatusCode::NOT_FOUND);
        removed.assert_async().await;
        archive.assert_async().await;
    }
}

#[tokio::test]
async fn a_cached_version_manifest_also_answers_immutable_downloads() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = b"archive";
    let doc: serde_json::Value =
        serde_json::from_str(&packument(&upstream.url(), "foo-1.0.0.tgz", bytes)).unwrap();
    let manifest = upstream
        .mock("GET", "/foo/1.0.0")
        .with_body(doc["versions"]["1.0.0"].to_string())
        .expect(1)
        .create_async()
        .await;
    let archive = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_body(bytes)
        .expect(1)
        .create_async()
        .await;
    let metadata = upstream
        .mock("GET", "/foo")
        .expect(0)
        .create_async()
        .await;
    let storage = TempDir::new().unwrap();
    let app = router(config(&upstream.url(), storage.path()));
    for _ in 0..2 {
        let response = get(&app, "/npm/~npmjs/foo@1.0.0").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_bytes(response.into_body()).await, bytes);
    }
    manifest.assert_async().await;
    archive.assert_async().await;
    metadata.assert_async().await;
}
