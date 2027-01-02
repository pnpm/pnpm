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
    time::{
        Duration,
        SystemTime,
    },
};
use tempfile::TempDir;
use tower::ServiceExt;

fn config(upstream: &str, storage: &Path) -> pnpr_config::Config {
    let mut config = tar_registry_config(upstream, storage);
    let npm = config.routing.upstreams.get_mut("npmjs").unwrap();
    npm.caching.tarball_trust = pnpr_config::TarballTrust::After(Duration::ZERO);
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
async fn a_cached_version_manifest_also_answers_trusted_downloads() {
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

const ROUTES: [&str; 2] = ["/npm/~npmjs/foo/-/foo-1.0.0.tgz", "/npm/~npmjs/foo@1.0.0"];

fn hours_ago(hours: u64) -> SystemTime {
    SystemTime::now() - Duration::from_hours(hours)
}

/// `foo@1.0.0` with its tarball and metadata cached, and removed from the
/// upstream since.
struct Removed {
    upstream: mockito::ServerGuard,
    refresh: mockito::Mock,
    config: pnpr_config::Config,
    storage: TempDir,
}

impl Removed {
    async fn published(published: SystemTime) -> Self {
        let mut upstream = mockito::Server::new_async().await;
        let mut doc: serde_json::Value =
            serde_json::from_str(&packument(&upstream.url(), "foo-1.0.0.tgz", b"archive")).unwrap();
        let published = jiff::Timestamp::try_from(published).unwrap();
        doc["time"] = serde_json::json!({ "1.0.0": published.to_string() });
        let metadata = upstream
            .mock("GET", "/foo")
            .with_body(doc.to_string())
            .create_async()
            .await;
        let archive = upstream
            .mock("GET", "/foo/-/foo-1.0.0.tgz")
            .with_body(b"archive")
            .create_async()
            .await;
        let storage = TempDir::new().unwrap();
        let mut config = config(&upstream.url(), storage.path());
        config.routing.upstreams.get_mut("npmjs").unwrap().caching.tarball_trust =
            pnpr_config::TarballTrust::default();
        let warm = get(&router(config.clone()), ROUTES[0]).await;
        assert_eq!(body_bytes(warm.into_body()).await, b"archive");
        metadata.remove_async().await;
        archive.remove_async().await;
        let refresh = upstream
            .mock("GET", "/foo")
            .with_status(404)
            .expect_at_least(1)
            .create_async()
            .await;
        Self { upstream, refresh, config, storage }
    }

    fn cached_document(&self) -> std::path::PathBuf {
        public_cache_blob(self.storage.path(), "foo", "foo-1.0.0.tgz")
            .ancestors()
            .map(|dir| dir.join("document.json"))
            .find(|path| path.is_file())
            .expect("the packument is cached")
    }

    async fn refreshes_metadata(self, route: &str) -> bool {
        let response = get(&router(self.config), route).await;
        let refreshed = self.refresh.matched_async().await;
        let expected = if refreshed { StatusCode::NOT_FOUND } else { StatusCode::OK };
        assert_eq!(response.status(), expected, "{route}");
        drop(self.upstream);
        refreshed
    }
}

#[tokio::test]
async fn by_default_a_version_listed_a_day_after_publishing_is_served_without_a_refresh() {
    for route in ROUTES {
        assert!(!Removed::published(hours_ago(25)).await.refreshes_metadata(route).await);
        assert!(Removed::published(hours_ago(23)).await.refreshes_metadata(route).await);
    }
}

#[tokio::test]
async fn a_version_that_only_aged_since_the_fetch_is_refreshed() {
    for route in ROUTES {
        let removed = Removed::published(hours_ago(48)).await;
        std::fs::File::options()
            .write(true)
            .open(removed.cached_document())
            .unwrap()
            .set_modified(hours_ago(47))
            .unwrap();
        assert!(removed.refreshes_metadata(route).await);
    }
}

#[tokio::test]
async fn a_local_rewrite_does_not_settle_a_version() {
    for route in ROUTES {
        let removed = Removed::published(hours_ago(48)).await;
        std::fs::write(
            removed.cached_document().with_file_name("fetched-at.json"),
            serde_json::to_vec(&hours_ago(47)).unwrap(),
        )
        .unwrap();
        assert!(removed.refreshes_metadata(route).await);
    }
}

#[tokio::test]
async fn an_untrusted_upstream_is_always_refreshed() {
    for route in ROUTES {
        let mut removed = Removed::published(hours_ago(48)).await;
        let npm = removed.config.routing.upstreams.get_mut("npmjs").unwrap();
        npm.caching.tarball_trust = pnpr_config::TarballTrust::Never;
        assert!(removed.refreshes_metadata(route).await);
    }
}
