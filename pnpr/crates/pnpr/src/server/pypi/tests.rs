use super::{
    super::{
        AppState,
        state::AppInner,
        workers::Workers,
    },
    ECOSYSTEM,
    publication::{
        PypiTarget,
        verify_upload,
    },
};
use axum::body::Bytes;
use pnpr_config::Config;
use pnpr_fixtures::MockConfigPresets as _;
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_pypi::Upload;
use std::{
    sync::Arc,
    time::Duration,
};

#[tokio::test]
async fn distribution_checks_wait_for_an_archive_check_slot() {
    let tmp = tempfile::TempDir::new().unwrap();
    let config = Config::static_serve("127.0.0.1:0".parse().unwrap(), tmp.path().to_path_buf());
    let mut inner = AppInner::new(config, pnpr_auth::AuthState::in_memory(), None).unwrap();
    inner.archive_checks = Workers::new(0);
    let state = AppState { inner: Arc::new(inner) };
    let target = PypiTarget {
        key: CanonicalPackageName::parse("demo", ECOSYSTEM).unwrap(),
        namespace: "example".to_string(),
        registry: "python".to_string(),
        publisher: Identity::user("alice"),
    };
    let upload = Upload {
        name: "demo".to_string(),
        version: "0.1.0".to_string(),
        filetype: "sdist".to_string(),
        filename: "demo-0.1.0.tar.gz".to_string(),
        content: Bytes::from_static(b"invalid"),
        sha256_digest: None,
        requires_python: None,
    };
    let check = verify_upload(&state, target, upload);
    assert!(tokio::time::timeout(Duration::from_millis(100), check).await.is_err());
}
