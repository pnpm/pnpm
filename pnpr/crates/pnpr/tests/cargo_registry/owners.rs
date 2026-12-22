use super::{
    cargo_config,
    crate_archive,
    metadata,
    publish_body,
    publish_request,
};
use crate::{
    ecosystem::body_bytes,
    tokens::issue_token,
};
use axum::{
    Router,
    body::Body,
    http::{
        Request,
        StatusCode,
        header,
    },
};
use pnpr::{
    AuthState,
    router_with_auth,
};
use serde_json::{
    Value,
    json,
};
use tempfile::TempDir;
use tower::ServiceExt;

async fn owner_request(
    app: &Router,
    method: &str,
    path: &str,
    token: &str,
    users: &[&str],
) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header(header::AUTHORIZATION, token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "users": users }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
    (status, body)
}

async fn logins(app: &Router, path: &str, token: &str) -> Vec<String> {
    let response = app
        .clone()
        .oneshot(
            Request::get(path)
                .header(header::AUTHORIZATION, token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
    body["users"]
        .as_array()
        .unwrap()
        .iter()
        .map(|user| {
            user["login"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

async fn publish(app: &Router, token: &str, version: &str) -> StatusCode {
    let body = publish_body(&metadata("demo", version), &crate_archive("demo", version));
    app.clone()
        .oneshot(publish_request(Some(token), body))
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn cargo_owner_lists_adds_and_removes_owners() {
    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let alice = issue_token(&auth, "alice").await;
    let bob = issue_token(&auth, "bob").await;
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$all"),
        auth,
    );
    let owners = "/cargo/api/v1/crates/demo/owners";
    assert_eq!(publish(&app, &alice, "0.1.0").await, StatusCode::OK);
    assert_eq!(logins(&app, owners, &bob).await, ["alice"]);

    let (status, body) = owner_request(&app, "PUT", owners, &bob, &["bob"]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body["errors"][0]["detail"].is_string(), "{body}");

    let (status, body) = owner_request(&app, "PUT", owners, &alice, &["bob"]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], true);
    assert!(body["msg"].is_string(), "{body}");
    let named = "/cargo/~crates/api/v1/crates/demo/owners";
    assert_eq!(logins(&app, named, &alice).await, ["alice", "bob"]);
    assert_eq!(publish(&app, &bob, "0.2.0").await, StatusCode::OK);

    let (status, body) = owner_request(&app, "DELETE", owners, &bob, &["alice"]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], true);
    assert_eq!(logins(&app, owners, &bob).await, ["bob"]);
    assert_eq!(publish(&app, &alice, "0.3.0").await, StatusCode::FORBIDDEN);
    let (status, _) = owner_request(&app, "PUT", owners, &alice, &["alice"]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn owner_changes_require_an_annotate_grant() {
    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let owner = issue_token(&auth, "publisher").await;
    let admin = issue_token(&auth, "administrator").await;
    let mut config = cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$all");
    config.identity.admins.insert(
        auth.users
            .account_id("administrator")
            .await
            .unwrap()
            .unwrap(),
    );
    let rules = config.routing.hosted["crates"].rules.clone();
    let app = router_with_auth(config, auth);
    assert_eq!(publish(&app, &owner, "0.1.0").await, StatusCode::OK);
    rules.replace(
        pnpr_policy::RuleTable::default().with_default_publish(pnpr::AccessList::default()),
    );
    let owners = "/cargo/api/v1/crates/demo/owners";
    for token in [&owner, &admin] {
        for method in ["PUT", "DELETE"] {
            let (status, _) = owner_request(&app, method, owners, token, &["administrator"]).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
    }
    assert_eq!(logins(&app, owners, &owner).await, ["publisher"]);
}

#[tokio::test]
async fn cargo_owner_rejects_an_unknown_user_and_removing_the_last_owner() {
    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let alice = issue_token(&auth, "alice").await;
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$all"),
        auth,
    );
    let owners = "/cargo/api/v1/crates/demo/owners";
    assert_eq!(publish(&app, &alice, "0.1.0").await, StatusCode::OK);

    let (status, body) = owner_request(&app, "PUT", owners, &alice, &["nobody"]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["errors"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("unknown user"),
        "{body}",
    );
    let (status, body) = owner_request(&app, "DELETE", owners, &alice, &["alice"]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["errors"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("at least one owner"),
        "{body}",
    );
    assert_eq!(logins(&app, owners, &alice).await, ["alice"]);
}

#[tokio::test]
async fn cargo_owner_of_an_unpublished_crate_is_not_found() {
    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let alice = issue_token(&auth, "alice").await;
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$all"),
        auth,
    );
    for method in ["GET", "PUT", "DELETE"] {
        let (status, body) =
            owner_request(&app, method, "/cargo/api/v1/crates/demo/owners", &alice, &["alice"])
                .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method}");
        assert!(body["errors"][0]["detail"].is_string(), "{method} {body}");
    }
}

#[tokio::test]
async fn cargo_owner_changes_need_a_signed_in_caller() {
    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let alice = issue_token(&auth, "alice").await;
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$all"),
        auth,
    );
    assert_eq!(publish(&app, &alice, "0.1.0").await, StatusCode::OK);
    for method in ["PUT", "DELETE"] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri("/cargo/api/v1/crates/demo/owners")
                    .body(Body::from(r#"{"users":["alice"]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{method}");
    }
}

#[tokio::test]
async fn a_listed_account_id_removes_that_owner_even_when_it_is_also_a_login() {
    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let alice = issue_token(&auth, "alice").await;
    issue_token(&auth, "bob").await;
    let bob_id = auth.users
        .account_id("bob")
        .await
        .unwrap()
        .unwrap();
    // An active account whose login is bob's account ID.
    issue_token(&auth, &bob_id).await;
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$all"),
        auth,
    );
    let owners = "/cargo/api/v1/crates/demo/owners";
    assert_eq!(publish(&app, &alice, "0.1.0").await, StatusCode::OK);
    let (status, _) = owner_request(&app, "PUT", owners, &alice, &["bob", &bob_id]).await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = owner_request(&app, "DELETE", owners, &alice, &[&bob_id]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(logins(&app, owners, &alice).await, ["alice", bob_id.as_str()]);
}

#[tokio::test]
async fn a_removed_owner_can_no_longer_yank() {
    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let alice = issue_token(&auth, "alice").await;
    let bob = issue_token(&auth, "bob").await;
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$all"),
        auth,
    );
    let owners = "/cargo/api/v1/crates/demo/owners";
    assert_eq!(publish(&app, &alice, "0.1.0").await, StatusCode::OK);
    owner_request(&app, "PUT", owners, &alice, &["bob"]).await;
    let yank = |token: &str| {
        Request::delete("/cargo/api/v1/crates/demo/0.1.0/yank")
            .header(header::AUTHORIZATION, token)
            .body(Body::empty())
            .unwrap()
    };
    let status = app
        .clone()
        .oneshot(yank(&bob))
        .await
        .unwrap()
        .status();
    assert_eq!(status, StatusCode::OK);
    owner_request(&app, "DELETE", owners, &alice, &["bob"]).await;
    let status = app
        .clone()
        .oneshot(yank(&bob))
        .await
        .unwrap()
        .status();
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn cargo_owner_limits_how_many_users_one_request_names() {
    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let alice = issue_token(&auth, "alice").await;
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$all"),
        auth,
    );
    let owners = "/cargo/api/v1/crates/demo/owners";
    assert_eq!(publish(&app, &alice, "0.1.0").await, StatusCode::OK);
    let names: Vec<String> = (0..101)
        .map(|index| format!("user-{index}"))
        .collect();
    let names: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .collect();
    let (status, body) = owner_request(&app, "DELETE", owners, &alice, &names).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["errors"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("at most 100"),
        "{body}",
    );
}
