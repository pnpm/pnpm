use super::{
    add_user_and_get_token,
    body_json,
    put_json,
    router,
    static_config,
    static_config_with_packages,
};
use crate::{
    npm::{
        npm_tgz,
        publish_doc,
    },
    storage as common,
};
use axum::{
    body::Body,
    http::{
        Request,
        StatusCode,
    },
};
use base64::{
    Engine,
    engine::general_purpose::STANDARD as BASE64,
};
use serde_json::{
    Value,
    json,
};
use tempfile::TempDir;
use tower::ServiceExt;

#[tokio::test]
async fn adduser_creates_user_and_returns_token() {
    let tmp = TempDir::new().unwrap();
    let app = router(static_config(tmp.path().to_path_buf()));
    let (_, token) = add_user_and_get_token(app, "alice", "secret123").await;
    assert!(!token.is_empty(), "token should be non-empty");
}

#[tokio::test]
async fn adduser_returns_token_on_repeat_login() {
    let tmp = TempDir::new().unwrap();
    let app = router(static_config(tmp.path().to_path_buf()));
    let (app, first) = add_user_and_get_token(app, "alice", "secret123").await;
    let (_, second) = add_user_and_get_token(app, "alice", "secret123").await;
    assert!(!first.is_empty() && !second.is_empty());
    // We mint a fresh token each call. The important property is
    // that *both* tokens work, not that they're identical.
    assert_ne!(first, second);
}

#[tokio::test]
async fn adduser_rejects_wrong_password_for_existing_user() {
    let tmp = TempDir::new().unwrap();
    let app = router(static_config(tmp.path().to_path_buf()));
    let (app, _) = add_user_and_get_token(app, "alice", "secret123").await;

    let path = "/-/user/org.couchdb.user:alice";
    let body = json!({
        "name": "alice", "password": "incorrect",
        "email": "foo@bar.net", "type": "user", "roles": []
    });
    let response = app
        .oneshot(put_json(path, body))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn bearer_token_grants_access_to_protected_package() {
    let storage = common::build_storage();
    let app = router(static_config(storage.path().to_path_buf()));
    let (app, token) = add_user_and_get_token(app, "alice", "secret123").await;

    let response = app
        .oneshot(
            Request::get("/npm/@pnpm.e2e/needs-auth")
                .header("Authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn basic_auth_is_rejected_for_protected_package() {
    let storage = common::build_storage();
    let app = router(static_config(storage.path().to_path_buf()));
    let (app, _) = add_user_and_get_token(app, "alice", "secret123").await;

    // pnpr does not accept Basic credentials on requests: the header is
    // ignored (treated as anonymous), so a protected package is rejected.
    // Clients must authenticate with a bearer token.
    let basic = BASE64.encode(b"alice:secret123");
    let response = app
        .oneshot(
            Request::get("/npm/@pnpm.e2e/needs-auth")
                .header("Authorization", format!("Basic {basic}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn authenticated_publish_writes_manifest_and_tarball() {
    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let app = router(static_config(storage.clone()));
    let (app, token) = add_user_and_get_token(app, "alice", "secret123").await;

    let bytes = &npm_tgz("mypkg", "1.0.0", b"fake-tarball-bytes");
    let body = publish_doc("mypkg", "1.0.0", bytes);
    let request = Request::put("/npm/mypkg")
        .header("content-type", "application/json")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();

    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    // Packument on disk
    let on_disk_packument =
        pnpr_fixtures::read_hosted_document(&storage, "", pnpr_storage::Ecosystem::Npm, "mypkg")
            .ok_or("no hosted document")
            .expect("packument written");
    let packument: Value = serde_json::from_slice(&on_disk_packument).unwrap();
    assert_eq!(packument["name"], "mypkg");
    assert_eq!(packument["versions"]["1.0.0"]["version"], "1.0.0");
    assert_eq!(packument["dist-tags"]["latest"], "1.0.0");
    assert!(packument.get("_attachments").is_none(), "_attachments should not be persisted");

    // Tarball on disk
    let on_disk_tarball =
        crate::storage::hosted_file(&storage, "mypkg", "mypkg-1.0.0.tgz").expect("tarball written");
    assert_eq!(on_disk_tarball, *bytes);

    // Subsequent GET serves it back with the public URL rewritten.
    let response = app
        .oneshot(
            Request::get("/npm/mypkg")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let served = body_json(response.into_body()).await;
    assert_eq!(
        served["versions"]["1.0.0"]["dist"]["tarball"],
        "http://example.test/npm/mypkg@1.0.0",
    );
}

#[tokio::test]
async fn dist_tag_set_requires_auth_before_body_parsing() {
    let tmp = TempDir::new().unwrap();
    let app = router(static_config(tmp.path().to_path_buf()));
    let request = Request::put("/npm/-/package/anything/dist-tags/latest")
        .header("content-type", "application/json")
        .body(Body::from("not json"))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn unpublish_policy_denies_publish_authorized_package_delete() {
    let tmp = TempDir::new().unwrap();
    let (config, storage) = static_config_with_packages(
        &tmp,
        "  'unpub-policy':
    access: $all
    publish: $authenticated
    unpublish: admin",
    );
    let app = router(config);
    let (app, alice) = add_user_and_get_token(app, "alice", "secret123").await;
    let (app, admin) = add_user_and_get_token(app, "admin", "secret123").await;

    let body = publish_doc("unpub-policy", "1.0.0", b"contents");
    let request = Request::put("/npm/unpub-policy")
        .header("content-type", "application/json")
        .header("Authorization", format!("Bearer {alice}"))
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request)
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED,
    );
    assert!(
        pnpr_fixtures::read_hosted_document(
            &storage,
            "",
            pnpr_storage::Ecosystem::Npm,
            "unpub-policy"
        )
        .is_some(),
    );

    let request = Request::delete("/npm/unpub-policy/-rev/anything")
        .header("Authorization", format!("Bearer {alice}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN,
    );
    assert!(
        pnpr_fixtures::read_hosted_document(
            &storage,
            "",
            pnpr_storage::Ecosystem::Npm,
            "unpub-policy"
        )
        .is_some(),
    );

    let response = app
        .clone()
        .oneshot(
            Request::get("/npm/unpub-policy")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let document = body_json(response.into_body()).await;
    let revision = document["_rev"].as_str().unwrap();
    for _ in 0..2 {
        let request = Request::delete(format!("/npm/unpub-policy/-rev/{revision}"))
            .header("Authorization", format!("Bearer {admin}"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            app.clone()
                .oneshot(request)
                .await
                .unwrap()
                .status(),
            StatusCode::CREATED,
        );
    }
    assert!(
        pnpr_fixtures::read_hosted_document(
            &storage,
            "",
            pnpr_storage::Ecosystem::Npm,
            "unpub-policy"
        )
        .is_none(),
    );
}

#[tokio::test]
async fn unpublish_policy_denies_publish_authorized_tarball_delete() {
    let tmp = TempDir::new().unwrap();
    let (config, storage) = static_config_with_packages(
        &tmp,
        "  'tarball-policy':
    access: $all
    publish: $authenticated
    unpublish: admin",
    );
    let app = router(config);
    let (app, alice) = add_user_and_get_token(app, "alice", "secret123").await;
    let (app, admin) = add_user_and_get_token(app, "admin", "secret123").await;

    let body = publish_doc("tarball-policy", "1.0.0", b"contents");
    let request = Request::put("/npm/tarball-policy")
        .header("content-type", "application/json")
        .header("Authorization", format!("Bearer {alice}"))
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request)
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED,
    );
    assert!(
        crate::storage::hosted_file(&storage, "tarball-policy", "tarball-policy-1.0.0.tgz")
            .is_some(),
    );

    let request = Request::delete("/npm/tarball-policy/-/tarball-policy-1.0.0.tgz/-rev/anything")
        .header("Authorization", format!("Bearer {alice}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN,
    );
    assert!(
        crate::storage::hosted_file(&storage, "tarball-policy", "tarball-policy-1.0.0.tgz")
            .is_some(),
    );

    let request = Request::delete("/npm/tarball-policy/-/tarball-policy-1.0.0.tgz/-rev/anything")
        .header("Authorization", format!("Bearer {admin}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request)
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED,
    );
    assert!(
        crate::storage::hosted_file(&storage, "tarball-policy", "tarball-policy-1.0.0.tgz")
            .is_none(),
    );
}
