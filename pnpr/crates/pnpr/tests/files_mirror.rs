use crate::ecosystem::{
    body_bytes,
    sha256_hex,
};
use axum::{
    Router,
    body::{
        Body,
        to_bytes,
    },
    http::{
        Request,
        StatusCode,
    },
    response::Response,
};
use pnpr::{
    AuthState,
    router_with_auth,
};
use tempfile::TempDir;
use tower::ServiceExt;

mod github;

fn mirror(root: &TempDir, origin: &str, checksums: &str) -> Router {
    let path = root.path().join("config.yaml");
    std::fs::write(&path, format!("storage: ./storage\nsecret: test-secret-key-32-chars-long-12\nregistries:\n  runtimes: {{type: upstream, ecosystem: files, url: {origin}/dist/, public: true{checksums}}}\ndefaultRegistry: {{files: runtimes}}\n")).unwrap();
    let mut config = pnpr_fixtures::load_seeded_config(
        &path,
        "127.0.0.1:4873".parse().unwrap(),
        Some(crate::ecosystem::PUBLIC_URL.to_string()),
    );
    config.routing.route_policy.allowed_private_networks = crate::network::loopback_networks();
    router_with_auth(config, AuthState::in_memory())
}

async fn get(app: &Router, path: &str) -> Response {
    app.clone()
        .oneshot(
            Request::get(path)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn assert_serves(app: &Router, path: &str, body: &str) {
    let response = get(app, path).await;
    let status = response.status();
    let bytes = body_bytes(response.into_body()).await;
    assert_eq!(status, StatusCode::OK, "{path}: {}", String::from_utf8_lossy(&bytes));
    assert_eq!(bytes, body.as_bytes(), "{path}");
}

#[tokio::test]
async fn serves_listed_and_unlisted_files_through_default_and_named_registries() {
    let mut origin = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), ", checksums: SHASUMS256.txt");
    let archive = "node-v22.0.0-headers.tar.gz";
    let sums = format!(
        "{}  {archive}\n{}  win-x64/node.lib\n",
        sha256_hex(b"headers"),
        sha256_hex(b"x64 library"),
    );
    for (path, body) in [
        ("index.json".to_string(), "[]"),
        ("v22.0.0/SHASUMS256.txt".to_string(), sums.as_str()),
        ("v22.0.0/SHASUMS256.txt.sig".to_string(), "signature"),
        (format!("v22.0.0/{archive}"), "headers"),
        ("v22.0.0/win-x64/node.lib".to_string(), "x64 library"),
    ] {
        let mock = origin
            .mock("GET", format!("/dist/{path}").as_str())
            .with_body(body)
            .expect(1)
            .create_async()
            .await;
        for base in ["/files", "/files/~runtimes"] {
            assert_serves(&app, &format!("{base}/{path}"), body).await;
        }
        mock.assert_async().await;
    }
    let _absent = origin
        .mock("GET", "/dist/v22.0.0/node-v22.0.0-linux-arm64.tar.gz")
        .with_status(404)
        .create_async()
        .await;
    let missing = get(&app, "/files/v22.0.0/node-v22.0.0-linux-arm64.tar.gz").await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn checksum_mismatch_leaves_the_download_retryable() {
    let mut origin = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), ", checksums: SHASUMS256.txt");
    let archive = "node-v22.0.0-linux-x64.tar.gz";
    let _sums = origin
        .mock("GET", "/dist/v22.0.0/SHASUMS256.txt")
        .with_body(format!("{}  {archive}\n", sha256_hex(b"runtime")))
        .create_async()
        .await;
    let path = format!("/dist/v22.0.0/{archive}");
    let route = format!("/files/v22.0.0/{archive}");
    let bad = origin
        .mock("GET", path.as_str())
        .with_body("incorrect")
        .create_async()
        .await;
    assert!(to_bytes(get(&app, &route).await.into_body(), 1024).await.is_err());
    bad.remove_async().await;
    let _good = origin
        .mock("GET", path.as_str())
        .with_body("runtime")
        .create_async()
        .await;
    assert_serves(&app, &route, "runtime").await;
}

#[tokio::test]
async fn without_checksums_every_file_is_a_document() {
    let mut origin = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), "");
    let mock = origin
        .mock("GET", "/dist/1.2.3/tool.tar.gz")
        .with_body("archive")
        .expect(1)
        .create_async()
        .await;
    assert_serves(&app, "/files/1.2.3/tool.tar.gz", "archive").await;
    assert_serves(&app, "/files/1.2.3/tool.tar.gz", "archive").await;
    mock.assert_async().await;
}

#[tokio::test]
async fn paths_that_leave_the_upstream_base_are_not_found() {
    let origin = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), "");
    for path in ["/files/v1/%2E%2E/%2E%2E/secret", "/files/~runtimes/.hidden", "/files/v1//x"] {
        assert_eq!(get(&app, path).await.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn a_cached_artifact_does_not_wait_for_an_expired_manifest() {
    let mut origin = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), ", checksums: SHASUMS256.txt, packumentTtl: 0s");
    let archive = "tool-linux-x64.tar.gz";
    let route = format!("/files/v1/{archive}");
    let first = origin
        .mock("GET", "/dist/v1/SHASUMS256.txt")
        .with_body(format!("{}  {archive}\n", sha256_hex(b"build 1")))
        .create_async()
        .await;
    let download = origin
        .mock("GET", format!("/dist/v1/{archive}").as_str())
        .with_body("build 1")
        .expect(1)
        .create_async()
        .await;
    assert_serves(&app, &route, "build 1").await;
    first.remove_async().await;
    let _replaced = origin
        .mock("GET", "/dist/v1/SHASUMS256.txt")
        .with_body(format!("{}  {archive}\n", sha256_hex(b"build 2")))
        .create_async()
        .await;
    assert_serves(&app, &route, "build 1").await;
    download.assert_async().await;
}

async fn serve_manifest(origin: &mut mockito::Server, body: String) -> mockito::Mock {
    origin
        .mock("GET", "/dist/v1/SHASUMS256.txt")
        .with_body(body)
        .create_async()
        .await
}

#[tokio::test]
async fn an_uncached_file_waits_for_the_current_manifest() {
    let mut origin = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), ", checksums: SHASUMS256.txt, packumentTtl: 0s");
    let old = serve_manifest(&mut origin, format!("{}  a.tar.gz\n", sha256_hex(b"a"))).await;
    let _a = origin
        .mock("GET", "/dist/v1/a.tar.gz")
        .with_body("a")
        .create_async()
        .await;
    assert_serves(&app, "/files/v1/a.tar.gz", "a").await;
    old.remove_async().await;
    let listing_b = format!("{}  a.tar.gz\n{}  b.tar.gz\n", sha256_hex(b"a"), sha256_hex(b"b"));
    let _new = serve_manifest(&mut origin, listing_b).await;
    let _b = origin
        .mock("GET", "/dist/v1/b.tar.gz")
        .with_body("tampered")
        .create_async()
        .await;
    let response = get(&app, "/files/v1/b.tar.gz").await;
    assert!(
        to_bytes(response.into_body(), 1024).await.is_err(),
        "b.tar.gz must be checked against the current manifest",
    );
}

#[tokio::test]
async fn an_uncached_upstream_downloads_against_the_current_manifest() {
    let mut origin = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app =
        mirror(&tmp, &origin.url(), ", checksums: SHASUMS256.txt, packumentTtl: 0s, cache: false");
    let route = "/files/v1/tool.tar.gz";
    for build in ["build 1", "build 2"] {
        let manifest =
            serve_manifest(&mut origin, format!("{}  tool.tar.gz\n", sha256_hex(build.as_bytes())))
                .await;
        let archive = origin
            .mock("GET", "/dist/v1/tool.tar.gz")
            .with_body(build)
            .create_async()
            .await;
        assert_serves(&app, route, build).await;
        manifest.remove_async().await;
        archive.remove_async().await;
    }
}

#[tokio::test]
async fn a_malformed_manifest_refresh_keeps_the_cached_manifest() {
    let mut origin = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), ", checksums: SHASUMS256.txt, packumentTtl: 0s");
    let listing = format!("{}  a.tar.gz\n{}  b.tar.gz\n", sha256_hex(b"a"), sha256_hex(b"b"));
    let good = serve_manifest(&mut origin, listing).await;
    let _a = origin
        .mock("GET", "/dist/v1/a.tar.gz")
        .with_body("a")
        .create_async()
        .await;
    assert_serves(&app, "/files/v1/a.tar.gz", "a").await;
    good.remove_async().await;
    let _broken = serve_manifest(&mut origin, "<html>maintenance</html>".to_string()).await;
    let _b = origin
        .mock("GET", "/dist/v1/b.tar.gz")
        .with_body("tampered")
        .create_async()
        .await;
    let response = get(&app, "/files/v1/b.tar.gz").await;
    assert!(
        to_bytes(response.into_body(), 1024).await.is_err(),
        "b.tar.gz must stay checked against the cached manifest",
    );
}

#[tokio::test]
async fn a_manifest_requested_directly_is_checked_before_it_is_cached() {
    let mut origin = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), ", checksums: SHASUMS256.txt");
    let _broken = serve_manifest(&mut origin, "not-a-sha256  b.tar.gz\n".to_string()).await;
    let _b = origin
        .mock("GET", "/dist/v1/b.tar.gz")
        .with_body("tampered")
        .create_async()
        .await;
    let manifest = get(&app, "/files/v1/SHASUMS256.txt").await;
    assert_eq!(manifest.status(), StatusCode::BAD_GATEWAY);
    let file = get(&app, "/files/v1/b.tar.gz").await;
    assert_eq!(file.status(), StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn every_row_shape_the_manifest_check_accepts_is_verified() {
    let mut origin = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), ", checksums: SHASUMS256.txt");
    let _single_space =
        serve_manifest(&mut origin, format!("{} b.tar.gz\n", sha256_hex(b"b"))).await;
    let _b = origin
        .mock("GET", "/dist/v1/b.tar.gz")
        .with_body("tampered")
        .create_async()
        .await;
    let response = get(&app, "/files/v1/b.tar.gz").await;
    assert!(
        to_bytes(response.into_body(), 1024).await.is_err(),
        "a single-space row must still verify b.tar.gz",
    );
}

#[tokio::test]
async fn a_row_with_extra_tokens_is_an_upstream_failure() {
    let mut origin = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let app = mirror(&tmp, &origin.url(), ", checksums: SHASUMS256.txt");
    let row = format!("{}  b.tar.gz extra\n", sha256_hex(b"b"));
    let _extra = serve_manifest(&mut origin, row).await;
    let _b = origin
        .mock("GET", "/dist/v1/b.tar.gz")
        .with_body("tampered")
        .create_async()
        .await;
    assert_eq!(get(&app, "/files/v1/b.tar.gz").await.status(), StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn a_manifest_cached_as_a_document_is_checked_once_checksums_are_enabled() {
    let mut origin = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let _broken = serve_manifest(&mut origin, "<html>maintenance</html>".to_string()).await;
    let plain = mirror(&tmp, &origin.url(), "");
    assert_serves(&plain, "/files/v1/SHASUMS256.txt", "<html>maintenance</html>").await;
    let checked = mirror(&tmp, &origin.url(), ", checksums: SHASUMS256.txt");
    let manifest = get(&checked, "/files/v1/SHASUMS256.txt").await;
    assert_eq!(manifest.status(), StatusCode::BAD_GATEWAY);
}
