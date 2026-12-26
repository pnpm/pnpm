//! `WWW-Authenticate: Cargo login_url=...` challenges on 401 responses,
//! including 401s rejected by the authentication layer itself.

use super::{
    cargo_config,
    crate_archive,
    metadata,
    publish_body,
    publish_request,
};
use crate::{
    ecosystem::{
        HostedSource,
        mixed_router_config,
    },
    tokens::issue_token,
};
use axum::{
    body::Body,
    http::{
        Request,
        StatusCode,
        header,
    },
};
use pnpr::{
    AuthState,
    Ecosystem,
    router_with_auth,
};
use tempfile::TempDir;
use tower::ServiceExt;

#[tokio::test]
async fn a_401_on_a_private_cargo_registry_carries_the_login_url_challenge() {
    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let token = issue_token(&auth, "alice").await;
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$authenticated"),
        auth,
    );
    let archive = crate_archive("demo", "0.1.0");
    let response = app
        .clone()
        .oneshot(publish_request(Some(&token), publish_body(&metadata("demo", "0.1.0"), &archive)))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // The path-less base's challenge points at the default target's `me`.
    // An anonymous owner change is a 401 (anonymous reads are masked 404).
    let response = app
        .clone()
        .oneshot(
            Request::put("/cargo/api/v1/crates/demo/owners")
                .body(Body::from(r#"{"users":["alice"]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.headers()[header::WWW_AUTHENTICATE],
        r#"Cargo login_url="http://pnpr.test/cargo/me""#,
    );

    let response = app
        .clone()
        .oneshot(
            Request::put("/cargo/~crates/api/v1/crates/demo/owners")
                .body(Body::from(r#"{"users":["alice"]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.headers()[header::WWW_AUTHENTICATE],
        r#"Cargo login_url="http://pnpr.test/cargo/~crates/me""#,
    );
}

#[tokio::test]
async fn a_401_on_a_public_cargo_registry_has_no_cargo_challenge() {
    let tmp = TempDir::new().unwrap();
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$all"),
        AuthState::in_memory(),
    );
    let archive = crate_archive("demo", "0.1.0");
    let body = publish_body(&metadata("demo", "0.1.0"), &archive);

    let response = app
        .clone()
        .oneshot(publish_request(None, body))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(
        response
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .is_none(),
    );
}

#[tokio::test]
async fn an_auth_layer_401_on_a_private_cargo_registry_still_carries_the_challenge() {
    let tmp = TempDir::new().unwrap();
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$authenticated"),
        AuthState::in_memory(),
    );
    let archive = crate_archive("demo", "0.1.0");
    let body = publish_body(&metadata("demo", "0.1.0"), &archive);

    // A malformed workload token is rejected by the authentication layer
    // before any handler runs; the challenge must still be attached.
    let response = app
        .clone()
        .oneshot(publish_request(Some("pnpr_workload_not-a-jwt"), body))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.headers()[header::WWW_AUTHENTICATE],
        r#"Cargo login_url="http://pnpr.test/cargo/me""#,
    );
}

#[tokio::test]
async fn an_expired_session_401_on_a_private_cargo_registry_still_carries_the_challenge() {
    let tmp = TempDir::new().unwrap();
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$authenticated"),
        AuthState::in_memory(),
    );
    let archive = crate_archive("demo", "0.1.0");
    let body = publish_body(&metadata("demo", "0.1.0"), &archive);

    // The session store fails closed on a `pnpr_oidc_` token it no longer
    // holds, as it does for an expired session; the 401 it rejects with must
    // still carry the challenge.
    let response = app
        .clone()
        .oneshot(publish_request(Some("pnpr_oidc_expired-session"), body))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.headers()[header::WWW_AUTHENTICATE],
        r#"Cargo login_url="http://pnpr.test/cargo/me""#,
    );
}

#[tokio::test]
async fn a_percent_encoded_registry_name_is_decoded_for_the_challenge() {
    let tmp = TempDir::new().unwrap();
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$authenticated"),
        AuthState::in_memory(),
    );
    let archive = crate_archive("demo", "0.1.0");
    let body = publish_body(&metadata("demo", "0.1.0"), &archive);

    let response = app
        .clone()
        .oneshot(
            Request::put("/cargo/~%63rates/api/v1/crates/new")
                .header(header::AUTHORIZATION, "pnpr_workload_not-a-jwt")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.headers()[header::WWW_AUTHENTICATE],
        r#"Cargo login_url="http://pnpr.test/cargo/~crates/me""#,
    );
}

#[tokio::test]
async fn a_registry_name_that_decodes_to_several_segments_gets_no_challenge() {
    let tmp = TempDir::new().unwrap();
    let config = mixed_router_config(
        tmp.path().to_path_buf(),
        Ecosystem::Cargo,
        HostedSource {
            name: "cargo/crates",
            namespace: "crates",
            access: "$authenticated",
            packages: &["demo"],
        },
        ("cratesio", "http://upstream.invalid/"),
    );
    let app = router_with_auth(config, AuthState::in_memory());

    let response = app
        .clone()
        .oneshot(
            Request::put("/cargo/~cargo%2Fcrates/api/v1/crates/new")
                .header(header::AUTHORIZATION, "pnpr_workload_not-a-jwt")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(
        response
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .is_none(),
    );
}
