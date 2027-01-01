use super::{
    super::{
        AppState,
        state::AppInner,
        workers::Workers,
    },
    ECOSYSTEM,
    error_response,
    publication::{
        CrateTarget,
        verify_crate_archive,
    },
};
use axum::{
    body::Bytes,
    http::{
        StatusCode,
        header,
    },
};
use pnpr_config::Config;
use pnpr_error::RegistryError;
use pnpr_fixtures::MockConfigPresets as _;
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use std::{
    sync::Arc,
    time::Duration,
};

#[tokio::test]
async fn open_circuit_response_preserves_retry_after_and_cargo_json() {
    let response = error_response(RegistryError::UpstreamUnavailable {
        upstream: "example-upstream".to_string(),
        retry_after: Duration::from_secs(12),
    });
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()[header::RETRY_AFTER], "12");
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
    let bytes = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(
        body["errors"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("example-upstream"),
    );
}

#[tokio::test]
async fn crate_checks_wait_for_an_archive_check_slot() {
    let tmp = tempfile::TempDir::new().unwrap();
    let config = Config::static_serve("127.0.0.1:0".parse().unwrap(), tmp.path().to_path_buf());
    let mut inner = AppInner::new(config, pnpr_auth::AuthState::in_memory(), None).unwrap();
    inner.archive_checks = Workers::new(0);
    let state = AppState { inner: Arc::new(inner) };
    let target = CrateTarget {
        key: CanonicalPackageName::parse("demo", ECOSYSTEM).unwrap(),
        namespace: "example".to_string(),
        registry: "crates".to_string(),
        publisher: Identity::user("alice"),
    };
    let metadata =
        serde_json::from_value(serde_json::json!({ "name": "demo", "vers": "0.1.0" })).unwrap();
    let check = verify_crate_archive(&state, target, metadata, Bytes::from_static(b"invalid"));
    assert!(tokio::time::timeout(Duration::from_millis(100), check).await.is_err());
}
