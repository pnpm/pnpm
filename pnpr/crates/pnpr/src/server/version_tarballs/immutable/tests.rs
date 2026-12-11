use crate::server::routing::state_and_router;
use axum::{
    body::Body,
    http::{
        Request,
        StatusCode,
    },
};
use pnpr_auth::AuthState;
use std::time::Duration;
use tower::ServiceExt;

fn config(dir: &std::path::Path, upstream: &str) -> pnpr_config::Config {
    let path = dir.join("pnpr.yaml");
    std::fs::write(&path, format!("storage: ./store\nroutes:\n  allowedPrivateNetworks: [127.0.0.0/8]\nregistries:\n  mirror:\n    type: upstream\n    url: {upstream}\n    public: true\n    packumentTtl: 0s\n    immutableTarballs: true\ndefaultRegistry: mirror\n")).unwrap();
    pnpr_fixtures::load_seeded_config(
        &path,
        "127.0.0.1:0".parse().unwrap(),
        Some("http://example.test".to_string()),
    )
}

async fn get(app: &axum::Router, uri: &str) -> (StatusCode, Vec<u8>) {
    let response = app
        .clone()
        .oneshot(
            Request::get(uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, body.to_vec())
}

#[tokio::test]
async fn a_full_stored_pool_waits_instead_of_refreshing_metadata() {
    let mut upstream = mockito::Server::new_async().await;
    let archive = b"archive";
    let integrity = ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha512)
        .chain(archive)
        .result();
    let packument = serde_json::json!({
        "name": "foo",
        "versions": {"1.0.0": {"name": "foo", "version": "1.0.0", "dist": {
            "tarball": format!("{}/foo/-/foo-1.0.0.tgz", upstream.url()),
            "integrity": integrity.to_string(),
        }}},
    });
    let metadata = upstream
        .mock("GET", "/foo")
        .with_body(packument.to_string())
        .expect(1)
        .create_async()
        .await;
    let download = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_body(archive)
        .expect(1)
        .create_async()
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let config = config(tmp.path(), &upstream.url());
    let (_, warm) = state_and_router(config.clone(), AuthState::in_memory(), None).unwrap();
    assert_eq!(get(&warm, "/npm/foo/-/foo-1.0.0.tgz").await, (StatusCode::OK, archive.to_vec()));
    for uri in ["/npm/foo/-/foo-1.0.0.tgz", "/npm/foo@1.0.0"] {
        let (state, app) = state_and_router(config.clone(), AuthState::in_memory(), None).unwrap();
        let admissions = &state.inner.packuments.admissions;
        let held: Vec<_> = std::iter::from_fn(|| admissions.try_acquire_stored()).collect();
        let request = tokio::spawn({
            let uri = uri.to_owned();
            async move { get(&app, &uri).await }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(held);
        assert_eq!(request.await.unwrap(), (StatusCode::OK, archive.to_vec()), "{uri}");
    }
    metadata.assert_async().await;
    download.assert_async().await;
}
