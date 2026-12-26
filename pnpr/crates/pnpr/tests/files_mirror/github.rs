use super::{
    assert_serves,
    get,
    mirror,
};
use crate::ecosystem::sha256_hex;
use axum::{
    body::to_bytes,
    http::StatusCode,
};
use mockito::{
    Matcher,
    Server,
};
use tempfile::TempDir;

const GITHUB: &str = ", api: github";
const RELEASE: &str = "/dist/repos/acme/tool/releases/tags/v1.0.0";
const DOWNLOAD: &str = "/acme/tool/releases/download/v1.0.0/tool.tar.gz";

async fn serve_release(origin: &mut Server, digest: Option<&[u8]>) -> mockito::Mock {
    let digest = digest
        .map(|bytes| format!(r#", "digest": "sha256:{}""#, sha256_hex(bytes)))
        .unwrap_or_default();
    let body = format!(
        r#"{{"tag_name": "v1.0.0", "assets": [{{"name": "tool.tar.gz", "browser_download_url": "{}{DOWNLOAD}"{digest}}}]}}"#,
        origin.url(),
    );
    origin
        .mock("GET", RELEASE)
        .match_header("accept", "application/vnd.github+json")
        .with_body(body)
        .create_async()
        .await
}

async fn serve_download(origin: &mut Server, body: &str, hits: usize) -> mockito::Mock {
    origin
        .mock("GET", DOWNLOAD)
        .with_body(body)
        .expect(hits)
        .create_async()
        .await
}

#[tokio::test]
async fn release_reads_pass_through_the_api_once_per_request() {
    let mut origin = Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), GITHUB);
    let list = origin
        .mock("GET", "/dist/repos/acme/tool/releases")
        .match_query(Matcher::Exact("per_page=100&page=2".to_string()))
        .match_header("accept", "application/vnd.github+json")
        .with_body("[]")
        .expect(1)
        .create_async()
        .await;
    for path in [
        "/files/-/api/repos/acme/tool/releases?per_page=100&page=2",
        "/files/~runtimes/-/api/repos/acme/tool/releases?page=2&per_page=100",
    ] {
        assert_serves(&app, path, "[]").await;
    }
    list.assert_async().await;
    for path in [
        "/files/-/api/repos/acme/tool/releases?sort=created",
        "/files/-/api/repos/acme/tool/issues",
        "/files/-/api/user",
    ] {
        assert_eq!(get(&app, path).await.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn an_asset_is_verified_against_its_digest_and_cached() {
    let mut origin = Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), GITHUB);
    let _release = serve_release(&mut origin, Some(b"tool")).await;
    let download = serve_download(&mut origin, "tool", 1).await;
    for _ in 0..2 {
        assert_serves(&app, &format!("/files{DOWNLOAD}"), "tool").await;
    }
    download.assert_async().await;
    let missing = get(&app, "/files/acme/tool/releases/download/v1.0.0/other.tar.gz").await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_asset_that_does_not_match_its_digest_is_refused() {
    let mut origin = Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), GITHUB);
    let _release = serve_release(&mut origin, Some(b"tool")).await;
    let _download = serve_download(&mut origin, "tampered", 1).await;
    let response = get(&app, &format!("/files{DOWNLOAD}")).await;
    assert!(to_bytes(response.into_body(), 1024).await.is_err());
}

#[tokio::test]
async fn an_asset_without_a_digest_is_streamed_through_uncached() {
    let mut origin = Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), GITHUB);
    let _release = serve_release(&mut origin, None).await;
    let download = serve_download(&mut origin, "tool", 2).await;
    for _ in 0..2 {
        assert_serves(&app, &format!("/files{DOWNLOAD}"), "tool").await;
    }
    download.assert_async().await;
}

#[tokio::test]
async fn a_raw_file_reads_the_contents_api() {
    let mut origin = Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), GITHUB);
    let _contents = origin
        .mock("GET", "/dist/repos/aquaproj/aqua-registry/contents/pkgs/cli/cli/registry.yaml")
        .match_query(Matcher::Exact("ref=v4.300.0".to_string()))
        .match_header("accept", "application/vnd.github.raw")
        .with_body("packages: []")
        .create_async()
        .await;
    let path = "/files/aquaproj/aqua-registry/raw/v4.300.0/pkgs/cli/cli/registry.yaml";
    assert_serves(&app, path, "packages: []").await;
}

#[tokio::test]
async fn a_release_that_is_not_json_is_an_upstream_failure() {
    let mut origin = Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), GITHUB);
    let _release = origin
        .mock("GET", RELEASE)
        .with_body("<html>")
        .create_async()
        .await;
    let response = get(&app, &format!("/files{DOWNLOAD}")).await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn a_malformed_api_refresh_keeps_the_cached_response() {
    let mut origin = Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), ", api: github, packumentTtl: 0s");
    let route = "/files/-/api/repos/acme/tool/releases/tags/v1.0.0";
    let good = origin
        .mock("GET", RELEASE)
        .with_body("{}")
        .create_async()
        .await;
    assert_serves(&app, route, "{}").await;
    good.remove_async().await;
    let _broken = origin
        .mock("GET", RELEASE)
        .with_body("<html>")
        .create_async()
        .await;
    assert_serves(&app, route, "{}").await;
}

#[tokio::test]
async fn a_raw_file_may_be_a_dotfile() {
    let mut origin = Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), GITHUB);
    let _contents = origin
        .mock("GET", "/dist/repos/acme/tool/contents/.github/workflows/build.yml")
        .match_query(Matcher::Exact("ref=v1.0.0%2Bbuild".to_string()))
        .with_body("on: push")
        .create_async()
        .await;
    let path = "/files/acme/tool/raw/v1.0.0+build/.github/workflows/build.yml";
    assert_serves(&app, path, "on: push").await;
}
