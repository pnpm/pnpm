//! Integration tests for the YAML-driven access rules: a registry's
//! `packages:` map (`access` / `publish` values on pattern keys) compiles
//! into that registry's runtime rules and gates requests, including the
//! `$all` and `$authenticated` rules and the explicit-entry 401/403 answers.
//! Static-mode (no upstream) to keep the tests hermetic.

use axum::{
    body::{
        Body,
        to_bytes,
    },
    http::{
        Request,
        StatusCode,
    },
};
use pnpr::{
    Config,
    router,
};
use serde_json::{
    Value,
    json,
};
use std::net::{
    Ipv4Addr,
    SocketAddr,
    SocketAddrV4,
};
use tempfile::TempDir;
use tower::ServiceExt;

fn listen() -> SocketAddr {
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 4873))
}

/// Write a `config.yaml` (with `packages_block` spliced onto the `local`
/// hosted registry) into a fresh tempdir and load it through the real
/// `from_yaml` path, so the test exercises YAML parsing → rules compilation
/// end to end.
fn config_from_yaml(packages_block: &str) -> (TempDir, Config) {
    let dir = TempDir::new().unwrap();
    let storage = dir.path().join("storage");
    std::fs::create_dir_all(&storage).unwrap();
    // Route everything to one local hosted over the flat storage root (an
    // empty `namespace`), so the path-less base resolves and the
    // registry's own `packages:` rules gate the request. The callers pass a
    // top-level-shaped block ("packages:\n  '<key>': ..."); nest it under
    // the registry by re-indenting.
    let nested: String = packages_block
        .strip_prefix("packages:\n")
        .expect("callers pass a packages: block")
        .lines()
        .map(|line| format!("    {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let yaml = format!(
        "storage: {}\nauth:\n  users:\n    maxUsers: 100\nregistries:\n  \
         local:\n    type: hosted\n    namespace: \"\"\n    access: $all\n    packages:\n{nested}\n  \
         main:\n    type: router\n    sources: [local]\n\
         defaultRegistry: main\n",
        storage.display(),
    );
    let path = dir.path().join("config.yaml");
    std::fs::write(&path, yaml).unwrap();
    let config =
        pnpr_fixtures::load_seeded_config(&path, listen(), Some("http://example.test".to_string()));
    (dir, config)
}

fn get(path: &str) -> Request<Body> {
    Request::get(path)
        .body(Body::empty())
        .unwrap()
}

fn get_auth(path: &str, token: &str) -> Request<Body> {
    Request::get(path)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

async fn status_of(app: axum::Router, req: Request<Body>) -> StatusCode {
    app.oneshot(req).await.unwrap().status()
}

async fn add_user_and_get_token(app: &axum::Router, username: &str, password: &str) -> String {
    let path = format!("/-/user/org.couchdb.user:{username}");
    let body = json!({
        "name": username,
        "password": password,
        "email": "u@e.test",
        "type": "user",
        "roles": [],
    });
    let req = Request::put(&path)
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let payload: Value = serde_json::from_slice(&bytes).unwrap();
    payload["token"]
        .as_str()
        .expect("token in response")
        .to_string()
}

#[tokio::test]
async fn authenticated_access_token_from_yaml_gates_anonymous_reads() {
    let (_dir, config) = config_from_yaml(
        "packages:\n  '@secret/*':\n    access: $authenticated\n  '**':\n    access: $all\n",
    );
    let app = router(config);

    // `@secret/*` requires auth: an anonymous read is 401.
    assert_eq!(status_of(app.clone(), get("/npm/@secret/thing")).await, StatusCode::UNAUTHORIZED);
    // A `**` ($all) package is readable anonymously; it's just absent
    // on disk, so 404, which proves the access check passed.
    assert_eq!(status_of(app, get("/npm/lodash")).await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn signing_in_never_loses_read_access() {
    let (_dir, config) = config_from_yaml(
        "packages:\n  '@secret/*':\n    access: $authenticated\n  '@closed/*':\n    access: []\n  \
         '**':\n    access: $all\n",
    );
    let app = router(config);
    let token = add_user_and_get_token(&app, "alice", "secret123").await;

    // 404 = allowed but absent.
    for (path, anonymous, signed_in) in [
        ("/npm/lodash", StatusCode::NOT_FOUND, StatusCode::NOT_FOUND),
        ("/npm/@secret/x", StatusCode::UNAUTHORIZED, StatusCode::NOT_FOUND),
        ("/npm/@closed/x", StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN),
    ] {
        assert_eq!(status_of(app.clone(), get(path)).await, anonymous, "{path}");
        assert_eq!(status_of(app.clone(), get_auth(path, &token)).await, signed_in, "{path}");
    }
}

#[tokio::test]
async fn account_id_in_access_list_grants_only_that_user() {
    let auth = pnpr::AuthState::in_memory();
    let (_, alice_id) = auth.users.add_or_login("alice", "secret123").await.unwrap();
    assert_ne!(alice_id, "alice");
    let (_dir, config) = config_from_yaml(&format!(
        "packages:\n  '@team/*':\n    access: {alice_id}\n  '**':\n    access: $all\n",
    ));
    let app = pnpr::router_with_auth(config, auth);

    // Anonymous: no creds for a name-gated package → 401.
    assert_eq!(status_of(app.clone(), get("/npm/@team/x")).await, StatusCode::UNAUTHORIZED);

    // A different authenticated user is not `alice` → 403.
    let bob = add_user_and_get_token(&app, "bob", "secret123").await;
    assert_eq!(status_of(app.clone(), get_auth("/npm/@team/x", &bob)).await, StatusCode::FORBIDDEN);

    // `alice` is on the list → access granted (404 = allowed but absent).
    let alice = add_user_and_get_token(&app, "alice", "secret123").await;
    assert_eq!(status_of(app, get_auth("/npm/@team/x", &alice)).await, StatusCode::NOT_FOUND);
}
