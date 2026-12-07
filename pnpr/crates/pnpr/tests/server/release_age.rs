use super::{
    Body,
    Request,
    ServiceExt,
    StatusCode,
    TempDir,
    Value,
    body_bytes,
    body_json,
    config_for,
    json,
    router,
    sha512_integrity,
};
use std::{
    path::Path,
    sync::Arc,
    time::Duration,
};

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

fn contains_file(dir: &Path, name: &str) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let path = entry.path();
            if path.is_dir() { contains_file(&path, name) } else { entry.file_name() == name }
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

    assert!(
        contains_file(tmp.path(), "dist-tag-history.json"),
        "the fetch records the upstream's dist-tags",
    );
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
    assert!(!contains_file(tmp.path(), "dist-tag-history.json"));
}
