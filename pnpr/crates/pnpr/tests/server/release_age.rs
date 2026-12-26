use super::{
    blocking_packument_mock,
    body_bytes,
    body_json,
    config_for,
    enable_osv,
    osv_database,
    sha512_integrity,
};
use axum::{
    body::Body,
    http::{
        Request,
        StatusCode,
    },
};
use pnpr::router;
use serde_json::{
    Value,
    json,
};
use std::{
    path::Path,
    sync::Arc,
    time::Duration,
};
use tempfile::TempDir;
use tower::ServiceExt;

fn days_ago(days: i64) -> String {
    jiff::Timestamp::now()
        .checked_sub(jiff::SignedDuration::from_hours(24 * days))
        .unwrap()
        .to_string()
}

/// `foo` with a mature `1.0.0` and a `1.1.0` published a day ago, which
/// `latest` points to.
fn packument(upstream: &str) -> Value {
    let version = |version: &str| {
        json!({
            "name": "foo",
            "version": version,
            "dist": {
                "tarball": format!("{upstream}/foo/-/foo-{version}.tgz"),
                "integrity": sha512_integrity(format!("foo {version}").as_bytes()),
            },
        })
    };
    json!({
        "name": "foo",
        "dist-tags": { "latest": "1.1.0" },
        "time": {
            "created": days_ago(30),
            "modified": days_ago(1),
            "1.0.0": days_ago(30),
            "1.1.0": days_ago(1),
        },
        "versions": { "1.0.0": version("1.0.0"), "1.1.0": version("1.1.0") },
    })
}

async fn get(app: &axum::Router, uri: &str) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::get(uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

/// The history is recorded in the background after the fetch.
async fn wait_for_file(dir: &Path, name: &str) -> Option<std::path::PathBuf> {
    for _ in 0..100 {
        if let Some(path) = find_file(dir, name) {
            return Some(path);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    None
}

fn find_file(dir: &Path, name: &str) -> Option<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .find_map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                find_file(&path, name)
            } else {
                (entry.file_name() == name).then_some(path)
            }
        })
}

#[tokio::test]
async fn minimum_release_age_hides_young_versions_on_every_read() {
    let mut upstream = mockito::Server::new_async().await;
    let packument_mock = upstream
        .mock("GET", "/foo")
        .with_status(200)
        .with_body(packument(&upstream.url()).to_string())
        .create_async()
        .await;
    let mature_tarball = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_body("foo 1.0.0")
        .create_async()
        .await;
    let young_tarball = upstream
        .mock("GET", "/foo/-/foo-1.1.0.tgz")
        .expect(0)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    config.features.resolver.enabled = false;
    let policy =
        pnpr_config::ReleaseAgePolicy::new("npmjs", Duration::from_hours(72), Vec::new()).unwrap();
    config.routing.upstreams.get_mut("npmjs").unwrap().release_age = Some(Arc::new(policy));
    let app = router(config);

    let response = get(&app, "/npm/foo").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response
            .headers()
            .get("last-modified")
            .is_none(),
    );
    let body = body_json(response.into_body()).await;
    assert!(body["versions"].get("1.1.0").is_none());
    assert!(body["time"].get("1.1.0").is_none());
    assert_eq!(body["dist-tags"]["latest"], "1.0.0");

    let abbreviated = app
        .clone()
        .oneshot(
            Request::get("/npm/foo")
                .header("accept", "application/vnd.npm.install-v1+json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let abbreviated = body_json(abbreviated.into_body()).await;
    assert!(abbreviated["versions"].get("1.1.0").is_none());
    assert_eq!(abbreviated["dist-tags"]["latest"], "1.0.0");

    assert_eq!(get(&app, "/npm/foo/1.1.0").await.status(), StatusCode::NOT_FOUND);
    let latest = body_json(get(&app, "/npm/foo/latest").await.into_body()).await;
    assert_eq!(latest["version"], "1.0.0");

    let tags = body_json(get(&app, "/npm/-/package/foo/dist-tags").await.into_body()).await;
    assert_eq!(tags, json!({ "latest": "1.0.0" }));

    for uri in ["/npm/foo/-/foo-1.1.0.tgz", "/npm/foo@1.1.0"] {
        let refused = get(&app, uri).await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN, "{uri}");
        let message = String::from_utf8(body_bytes(refused.into_body()).await).unwrap();
        assert!(message.contains("minimumReleaseAge"), "{uri}: {message}");
    }
    let served = get(&app, "/npm/foo/-/foo-1.0.0.tgz").await;
    assert_eq!(served.status(), StatusCode::OK);
    assert_eq!(&body_bytes(served.into_body()).await[..], b"foo 1.0.0");

    let history = wait_for_file(tmp.path(), "dist-tag-history.json").await
        .expect("the fetch records the upstream's dist-tags");
    std::fs::remove_file(&history).unwrap();
    std::fs::create_dir(&history).unwrap();
    let unreadable = get(&app, "/npm/foo").await;
    assert_eq!(unreadable.status(), StatusCode::OK, "an unreadable history is ignored");
    let body = body_json(unreadable.into_body()).await;
    assert_eq!(body["dist-tags"]["latest"], "1.0.0");
    packument_mock.assert_async().await;
    mature_tarball.assert_async().await;
    young_tarball.assert_async().await;
}

#[tokio::test]
async fn an_upstream_without_minimum_release_age_serves_every_version() {
    let mut upstream = mockito::Server::new_async().await;
    let _packument = upstream
        .mock("GET", "/foo")
        .with_status(200)
        .with_body(packument(&upstream.url()).to_string())
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    config.features.resolver.enabled = false;
    let app = router(config);

    let body = body_json(get(&app, "/npm/foo").await.into_body()).await;
    assert_eq!(body["dist-tags"]["latest"], "1.1.0");
    assert!(body["versions"].get("1.1.0").is_some());
    assert_eq!(find_file(tmp.path(), "dist-tag-history.json"), None);
}

#[tokio::test]
async fn immutable_tarballs_enforce_release_age_from_expired_cached_metadata() {
    let mut upstream = mockito::Server::new_async().await;
    let metadata = upstream
        .mock("GET", "/foo")
        .with_body(packument(&upstream.url()).to_string())
        .expect(1)
        .create_async()
        .await;
    let mut archives = Vec::new();
    let tmp = TempDir::new().unwrap();
    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    config.features.resolver.enabled = false;
    let warm = router(config.clone());
    for version in ["1.0.0", "1.1.0"] {
        let path = format!("/foo/-/foo-{version}.tgz");
        let body = format!("foo {version}");
        archives.push(
            upstream
                .mock("GET", path.as_str())
                .with_body(body.as_bytes())
                .expect(1)
                .create_async()
                .await,
        );
        let response = get(&warm, &format!("/npm{path}")).await;
        assert_eq!(body_bytes(response.into_body()).await, body.as_bytes());
    }
    let npm = config.routing.upstreams.get_mut("npmjs").unwrap();
    npm.caching.immutable_tarballs = true;
    npm.caching.packument_ttl = Some(Duration::ZERO);
    let policy =
        pnpr_config::ReleaseAgePolicy::new("npmjs", Duration::from_hours(72), Vec::new()).unwrap();
    npm.release_age = Some(Arc::new(policy));
    let app = router(config);
    for (version, status) in [("1.0.0", StatusCode::OK), ("1.1.0", StatusCode::FORBIDDEN)] {
        for uri in [format!("/npm/foo/-/foo-{version}.tgz"), format!("/npm/foo@{version}")] {
            assert_eq!(get(&app, &uri).await.status(), status, "{uri}");
        }
    }
    metadata.assert_async().await;
    for archive in archives {
        archive.assert_async().await;
    }
}

#[tokio::test]
async fn immutable_tarballs_refresh_metadata_without_a_publish_time() {
    let mut upstream = mockito::Server::new_async().await;
    let mut untimed = packument(&upstream.url());
    untimed["time"]
        .as_object_mut()
        .unwrap()
        .remove("1.0.0");
    let metadata = upstream
        .mock("GET", "/foo")
        .with_body(untimed.to_string())
        .expect(1)
        .create_async()
        .await;
    let archive = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_body("foo 1.0.0")
        .expect(1)
        .create_async()
        .await;
    let tmp = TempDir::new().unwrap();
    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    config.features.resolver.enabled = false;
    let warm = get(&router(config.clone()), "/npm/foo/-/foo-1.0.0.tgz").await;
    assert_eq!(body_bytes(warm.into_body()).await, b"foo 1.0.0");
    metadata.assert_async().await;
    metadata.remove_async().await;
    let timed = upstream
        .mock("GET", "/foo")
        .with_body(packument(&upstream.url()).to_string())
        .expect_at_least(1)
        .create_async()
        .await;
    let npm = config.routing.upstreams.get_mut("npmjs").unwrap();
    npm.caching.immutable_tarballs = true;
    npm.caching.packument_ttl = Some(Duration::ZERO);
    let policy =
        pnpr_config::ReleaseAgePolicy::new("npmjs", Duration::from_hours(72), Vec::new()).unwrap();
    npm.release_age = Some(Arc::new(policy));
    let app = router(config);
    for uri in ["/npm/foo/-/foo-1.0.0.tgz", "/npm/foo@1.0.0"] {
        assert_eq!(get(&app, uri).await.status(), StatusCode::OK, "{uri}");
    }
    timed.assert_async().await;
    archive.assert_async().await;
}

#[tokio::test]
async fn upstream_attestations_are_screened_like_the_version() {
    let mut upstream = mockito::Server::new_async().await;
    let _packument = upstream
        .mock("GET", "/foo")
        .with_body(packument(&upstream.url()).to_string())
        .create_async()
        .await;
    let mature = upstream
        .mock("GET", "/-/npm/v1/attestations/foo@1.0.0")
        .with_header("content-type", "application/json")
        .with_body(r#"{"attestations":[]}"#)
        .expect(1)
        .create_async()
        .await;
    let young = upstream
        .mock("GET", "/-/npm/v1/attestations/foo@1.1.0")
        .expect(0)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    config.features.resolver.enabled = false;
    let policy =
        pnpr_config::ReleaseAgePolicy::new("npmjs", Duration::from_hours(72), Vec::new()).unwrap();
    config.routing.upstreams.get_mut("npmjs").unwrap().release_age = Some(Arc::new(policy));
    let app = router(config);

    let served = get(&app, "/npm/-/npm/v1/attestations/foo@1.0.0").await;
    assert_eq!(served.status(), StatusCode::OK);
    let refused = get(&app, "/npm/-/npm/v1/attestations/foo@1.1.0").await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let message = String::from_utf8(body_bytes(refused.into_body()).await).unwrap();
    assert!(message.contains("minimumReleaseAge"), "{message}");

    let osv = osv_database("foo", &["1.0.0"]);
    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    config.features.resolver.enabled = false;
    enable_osv(&mut config, osv.path());
    let screened = router(config);
    let vulnerable = get(&screened, "/npm/-/npm/v1/attestations/foo@1.0.0").await;
    assert_eq!(vulnerable.status(), StatusCode::FORBIDDEN);
    let escaped = get(&screened, "/npm/-/npm/v1/attestations/foo@1%252E0%252E0").await;
    assert_eq!(escaped.status(), StatusCode::NOT_FOUND);

    mature.assert_async().await;
    young.assert_async().await;
}

/// Serving an expired packument's tarball stale does not bypass
/// `minimumReleaseAge`: the publish time comes from the cached document, and
/// the refresh happens in the background.
#[tokio::test]
async fn stale_tarball_revalidation_preserves_release_age_screening() {
    let mut upstream = mockito::Server::new_async().await;
    let doc = packument(&upstream.url()).to_string();
    let metadata = upstream
        .mock("GET", "/foo")
        .with_header("content-type", "application/json")
        .with_body(&doc)
        .expect(1)
        .create_async()
        .await;
    let mature = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_body("foo 1.0.0")
        .expect(1)
        .create_async()
        .await;
    let young = upstream
        .mock("GET", "/foo/-/foo-1.1.0.tgz")
        .expect(0)
        .create_async()
        .await;
    let tmp = TempDir::new().unwrap();
    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    config.features.resolver.enabled = false;
    let policy =
        pnpr_config::ReleaseAgePolicy::new("npmjs", Duration::from_hours(72), Vec::new()).unwrap();
    config.routing.upstreams.get_mut("npmjs").unwrap().release_age = Some(Arc::new(policy));
    let warm = router(config.clone());
    let warm_response = get(&warm, "/npm/foo/-/foo-1.0.0.tgz").await;
    assert_eq!(warm_response.status(), StatusCode::OK);
    assert_eq!(body_bytes(warm_response.into_body()).await, b"foo 1.0.0");
    assert_eq!(get(&warm, "/npm/foo/-/foo-1.1.0.tgz").await.status(), StatusCode::FORBIDDEN);
    metadata.assert_async().await;
    mature.assert_async().await;
    young.assert_async().await;
    metadata.remove_async().await;
    mature.remove_async().await;

    let (mut started, release, revalidated) =
        blocking_packument_mock(&mut upstream, "/foo", doc.into_bytes()).await;
    let no_archive = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .expect(0)
        .create_async()
        .await;
    config.routing.upstreams.get_mut("npmjs").unwrap().caching.packument_ttl = Some(Duration::ZERO);
    let app = router(config);

    let response =
        tokio::time::timeout(Duration::from_secs(5), get(&app, "/npm/foo/-/foo-1.0.0.tgz"))
            .await
            .expect("the mature cached tarball arrives while metadata is blocked");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response.into_body()).await, b"foo 1.0.0");
    tokio::time::timeout(Duration::from_secs(10), started.recv()).await
        .expect("background metadata revalidation starts")
        .unwrap();
    release.send(()).unwrap();
    revalidated.assert_async().await;
    assert_eq!(get(&app, "/npm/foo/-/foo-1.1.0.tgz").await.status(), StatusCode::FORBIDDEN);
    no_archive.assert_async().await;
}
