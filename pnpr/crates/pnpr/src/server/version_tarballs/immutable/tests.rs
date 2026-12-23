use crate::server::{
    AppState,
    package_responses::processing::admission::{
        DocumentSource,
        SourceAdmission,
    },
    request_access::upstream_cache_namespace,
    routing::state_and_router,
    upstream_packuments::lock_upstream_package,
};
use axum::{
    body::Body,
    http::{
        Request,
        StatusCode,
    },
};
use pnpr_auth::AuthState;
use pnpr_package_name::{
    CanonicalPackageName,
    Ecosystem,
};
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

async fn drain_stored_admissions(state: &AppState) -> Vec<SourceAdmission> {
    let admissions = &state.inner.packuments.admissions;
    let mut held = Vec::new();
    while let Ok(admission) =
        tokio::time::timeout(Duration::from_millis(10), admissions.acquire(DocumentSource::Stored))
            .await
    {
        held.push(admission);
    }
    held
}

struct Warmed {
    upstream: mockito::ServerGuard,
    metadata: mockito::Mock,
    download: mockito::Mock,
    config: pnpr_config::Config,
    _storage: tempfile::TempDir,
}

const ARCHIVE: &[u8] = b"archive";

/// `foo@1.0.0` downloaded once, with its metadata expired.
async fn warmed() -> Warmed {
    let mut upstream = mockito::Server::new_async().await;
    let integrity = ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha512)
        .chain(ARCHIVE)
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
        .with_body(ARCHIVE)
        .expect(1)
        .create_async()
        .await;
    let storage = tempfile::tempdir().unwrap();
    let config = config(storage.path(), &upstream.url());
    let (_, warm) = state_and_router(config.clone(), AuthState::in_memory(), None).unwrap();
    assert_eq!(get(&warm, "/npm/foo/-/foo-1.0.0.tgz").await, (StatusCode::OK, ARCHIVE.to_vec()));
    Warmed { upstream, metadata, download, config, _storage: storage }
}

#[tokio::test]
async fn a_full_stored_pool_waits_instead_of_refreshing_metadata() {
    let warmed = warmed().await;
    for uri in ["/npm/foo/-/foo-1.0.0.tgz", "/npm/foo@1.0.0"] {
        let (state, app) =
            state_and_router(warmed.config.clone(), AuthState::in_memory(), None).unwrap();
        let held = drain_stored_admissions(&state).await;
        let request = tokio::spawn({
            let uri = uri.to_owned();
            async move { get(&app, &uri).await }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(held);
        assert_eq!(request.await.unwrap(), (StatusCode::OK, ARCHIVE.to_vec()), "{uri}");
    }
    warmed.metadata.assert_async().await;
    warmed.download.assert_async().await;
    drop(warmed.upstream);
}

#[tokio::test]
async fn downloads_queued_on_a_package_lock_hold_no_stored_admission() {
    let warmed = warmed().await;
    let (state, app) =
        state_and_router(warmed.config.clone(), AuthState::in_memory(), None).unwrap();
    let namespace = upstream_cache_namespace(&state, "mirror");
    let name = CanonicalPackageName::parse("foo", Ecosystem::Npm).unwrap();
    let lock = lock_upstream_package(&state, &namespace, &name).await;
    let requests: Vec<_> = (0..200)
        .map(|index| {
            let app = app.clone();
            let uri = if index % 2 == 0 { "/npm/foo@1.0.0" } else { "/npm/foo/-/foo-1.0.0.tgz" };
            tokio::spawn(async move { get(&app, uri).await })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let unrelated = tokio::time::timeout(
        Duration::from_secs(1),
        state.inner.packuments.admissions.acquire(DocumentSource::Stored),
    )
    .await;
    assert!(unrelated.is_ok());
    drop(unrelated);
    drop(lock);
    for request in requests {
        assert_eq!(request.await.unwrap(), (StatusCode::OK, ARCHIVE.to_vec()));
    }
    warmed.metadata.assert_async().await;
    warmed.download.assert_async().await;
    drop(warmed.upstream);
}

#[tokio::test]
async fn a_rewrite_that_keeps_the_stamp_still_changes_the_snapshot() {
    let warmed = warmed().await;
    let (state, _) = state_and_router(warmed.config.clone(), AuthState::in_memory(), None).unwrap();
    let namespace = upstream_cache_namespace(&state, "mirror");
    let name = CanonicalPackageName::parse("foo", Ecosystem::Npm).unwrap();
    let package = super::ImmutablePackage::for_upstream(&state, "mirror", &name).unwrap();
    let dists = &state.inner.proxy.dists.tarball_dists;

    let finished = package.snapshot().await.unwrap();
    assert!(finished.stamp.is_some());
    assert!(package.is_unchanged(&finished).await.unwrap());
    drop(dists.invalidate_until_dropped(namespace.clone(), &name));
    assert!(!package.is_unchanged(&finished).await.unwrap());

    let rewrite = dists.invalidate_until_dropped(namespace, &name);
    let in_progress = package.snapshot().await.unwrap();
    drop(rewrite);
    assert!(!package.is_unchanged(&in_progress).await.unwrap());
    assert_eq!(package.document_stamp().await.unwrap(), finished.stamp);
    drop(warmed.upstream);
}
