use super::{
    basic,
    get,
    oci_config,
    push_blob,
    push_image,
    token,
};
use crate::ecosystem::body_bytes;
use axum::{
    body::Body,
    http::{
        Request,
        StatusCode,
        header,
    },
};
use pnpr::{
    AccessList,
    AuthState,
    router_with_auth,
};
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

#[tokio::test]
async fn reads_of_a_private_repository_are_kept_out_of_shared_caches() {
    let tmp = TempDir::new().unwrap();
    let config = oci_config(tmp.path().to_path_buf(), "$authenticated");
    let accounts = crate::tokens::seeded_auth(&config, &[("alice", "secret123")]);
    let app = router_with_auth(config, accounts);
    let auth = basic(&token(&app).await);
    push_image(&app, &auth, "acme/app", "1.0").await;

    for path in ["/v2/acme/app/manifests/1.0", "/v2/acme/app/tags/list", "/v2/_catalog"] {
        let request = Request::get(path)
            .header(header::AUTHORIZATION, &auth)
            .body(Body::empty())
            .unwrap();
        let response = app
            .clone()
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .map(reqwest::header::HeaderValue::to_str)
                .map(Result::unwrap),
            Some("private, no-store"),
            "{path} must not be storable by a shared cache",
        );
    }
}

#[tokio::test]
async fn deletion_requires_read_access_even_with_a_permissive_unpublish_rule() {
    let tmp = TempDir::new().unwrap();
    let mut config = oci_config(tmp.path().to_path_buf(), "alice");
    let hosted = config.routing.hosted.get_mut("images").unwrap();
    hosted.rules =
        std::mem::take(&mut hosted.rules).with_default_unpublish(AccessList::from_tokens(["$all"]));
    let accounts = crate::tokens::seeded_auth(&config, &[("alice", "secret123")]);
    let app = router_with_auth(config, accounts);
    let auth = basic(&token(&app).await);
    push_image(&app, &auth, "acme/app", "latest").await;
    let digest = push_blob(&app, &auth, "acme/app", b"orphan").await;
    for path in
        ["/v2/acme/app/manifests/latest".to_string(), format!("/v2/acme/app/blobs/{digest}")]
    {
        let response = app
            .clone()
            .oneshot(
                Request::delete(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
    let response = app
        .oneshot(
            Request::get(format!("/v2/acme/app/blobs/{digest}"))
                .header(header::AUTHORIZATION, &auth)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn token_scopes_ignore_unknown_resources_and_count_distinct_repositories() {
    let tmp = TempDir::new().unwrap();
    let mut config = oci_config(tmp.path().to_path_buf(), "$all");
    config.http.oci.bearer_auth = true;
    let accounts = crate::tokens::seeded_auth(&config, &[("alice", "secret123")]);
    let app = router_with_auth(config, accounts);
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    for index in 0..32 {
        query.append_pair("scope", &format!("repository:other/app{index}:pull"));
    }
    query.append_pair("scope", "repository(plugin):other/app0:pull");
    query.append_pair("scope", "registry:catalog:*");
    query.append_pair("scope", "repository:host:5000/app:pull");
    let query = query.finish();
    let response = get(&app, &format!("/v2/token?{query}")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let payload: Value = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::get("/v2/_catalog")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", payload["token"].as_str().unwrap()),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = get(&app, "/v2/token?scope=repository(plugin):acme/app:pull").await;
    assert_eq!(response.status(), StatusCode::OK);
    let payload: Value = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::get("/v2/acme/app/manifests/latest")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", payload["token"].as_str().unwrap()),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = get(&app, &format!("/v2/token?{query}&scope=repository:other/extra:pull")).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn oci_bearer_updates_parent_token_last_used_at() {
    let tmp = TempDir::new().unwrap();
    let mut config = oci_config(tmp.path().to_path_buf(), "$authenticated");
    config.http.oci.bearer_auth = true;
    let auth = AuthState::in_memory();
    let tokens = std::sync::Arc::clone(&auth.tokens);
    let app = router_with_auth(config, auth);

    let raw_parent = token(&app).await;

    // Mint an OCI token with pull scope for acme/app
    let res = app
        .clone()
        .oneshot(
            Request::get("/v2/token?scope=repository:acme/app:pull")
                .header(header::AUTHORIZATION, basic(&raw_parent))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let oci_res: Value = serde_json::from_slice(&body_bytes(res.into_body()).await).unwrap();
    let oci_token = oci_res["token"].as_str().unwrap();

    let aged = crate::tokens::age_last_use(&tokens, &raw_parent).await;

    // A request the scope does not permit is rejected before it counts as a use.
    let req = Request::get("/v2/_catalog")
        .header(header::AUTHORIZATION, format!("Bearer {oci_token}"))
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let parent_mid = tokens
        .lookup_record(&raw_parent)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(parent_mid.last_used_at, aged);

    let req = Request::get("/v2/acme/app/manifests/latest")
        .header(header::AUTHORIZATION, format!("Bearer {oci_token}"))
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    crate::tokens::wait_for_last_use_after(&tokens, &raw_parent, aged).await;
}

#[tokio::test]
async fn only_the_owner_pushes_to_a_claimed_repository() {
    use base64::{
        Engine as _,
        engine::general_purpose::{
            STANDARD,
            URL_SAFE_NO_PAD,
        },
    };

    let tmp = TempDir::new().unwrap();
    let mut config = oci_config(tmp.path().to_path_buf(), "$all");
    config.http.oci.bearer_auth = true;
    let auth = AuthState::in_memory();
    let alice = crate::tokens::issue_token(&auth, "alice").await;
    let bob = crate::tokens::issue_token(&auth, "bob").await;
    let app = router_with_auth(config, auth);
    let alice = format!("Basic {}", STANDARD.encode(format!("alice:{alice}")));
    let bob = format!("Basic {}", STANDARD.encode(format!("bob:{bob}")));
    push_image(&app, &alice, "acme/app", "1.0").await;

    let blob = Request::post("/v2/acme/app/blobs/uploads/")
        .header(header::AUTHORIZATION, &bob)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(blob)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN,
    );
    let manifest = Request::put("/v2/acme/app/manifests/2.0")
        .header(header::AUTHORIZATION, &bob)
        .header(header::CONTENT_TYPE, "application/vnd.oci.image.manifest.v1+json")
        .body(Body::from(super::image_manifest("config", &["layer"])))
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(manifest)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN,
    );

    for (caller, granted) in [(&alice, vec!["pull", "push"]), (&bob, vec!["pull"])] {
        let request = Request::get("/v2/token?scope=repository:acme/app:pull,push")
            .header(header::AUTHORIZATION, caller)
            .body(Body::empty())
            .unwrap();
        let response = app
            .clone()
            .oneshot(request)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
        let token = body["token"]
            .as_str()
            .unwrap()
            .strip_prefix("pnpr_oci_")
            .unwrap();
        let payload = URL_SAFE_NO_PAD
            .decode(token.split_once('.').unwrap().0)
            .unwrap();
        let claims: Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(claims["scopes"]["acme/app"], serde_json::json!(granted), "{caller}");
    }
}

#[tokio::test]
async fn deleting_every_image_keeps_the_repository_owned() {
    use base64::{
        Engine as _,
        engine::general_purpose::STANDARD,
    };

    let tmp = TempDir::new().unwrap();
    let mut config = oci_config(tmp.path().to_path_buf(), "$all");
    let hosted = config.routing.hosted.get_mut("images").unwrap();
    hosted.rules = std::mem::take(&mut hosted.rules)
        .with_default_unpublish(AccessList::from_tokens(["$owners"]));
    let auth = AuthState::in_memory();
    let alice = crate::tokens::issue_token(&auth, "alice").await;
    let bob = crate::tokens::issue_token(&auth, "bob").await;
    let app = router_with_auth(config, auth);
    let alice = format!("Basic {}", STANDARD.encode(format!("alice:{alice}")));
    let bob = format!("Basic {}", STANDARD.encode(format!("bob:{bob}")));
    let digest = push_image(&app, &alice, "acme/app", "1.0").await;
    let delete = Request::delete(format!("/v2/acme/app/manifests/{digest}"))
        .header(header::AUTHORIZATION, &alice)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(delete)
            .await
            .unwrap()
            .status(),
        StatusCode::ACCEPTED,
    );

    let blob = Request::post("/v2/acme/app/blobs/uploads/")
        .header(header::AUTHORIZATION, &bob)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(blob)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN,
    );
    push_image(&app, &alice, "acme/app", "1.0").await;
}

#[tokio::test]
async fn the_owner_shares_a_repository_through_the_owners_endpoint() {
    use base64::{
        Engine as _,
        engine::general_purpose::STANDARD,
    };

    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let alice = crate::tokens::issue_token(&auth, "alice").await;
    let bob = crate::tokens::issue_token(&auth, "bob").await;
    let app = router_with_auth(oci_config(tmp.path().to_path_buf(), "$all"), auth);
    let alice = format!("Basic {}", STANDARD.encode(format!("alice:{alice}")));
    let bob = format!("Basic {}", STANDARD.encode(format!("bob:{bob}")));
    push_image(&app, &alice, "acme/app", "1.0").await;

    let change = |method: &str, caller: &str| {
        Request::builder()
            .method(method)
            .uri("/oci/owners/acme/app")
            .header(header::AUTHORIZATION, caller)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"users":["bob"]}"#))
            .unwrap()
    };
    let status = |request: Request<Body>| {
        let app = app.clone();
        async move {
            app.oneshot(request).await
                .unwrap()
                .status()
        }
    };
    assert_eq!(status(change("PUT", &bob)).await, StatusCode::FORBIDDEN);
    assert_eq!(status(change("PUT", &alice)).await, StatusCode::OK);
    push_image(&app, &bob, "acme/app", "2.0").await;

    let response = app
        .clone()
        .oneshot(
            Request::get("/oci/owners/acme/app")
                .header(header::AUTHORIZATION, &alice)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
    let logins: Vec<_> = body["users"]
        .as_array()
        .unwrap()
        .iter()
        .map(|user| user["login"].as_str().unwrap())
        .collect();
    assert_eq!(logins, ["alice", "bob"]);
    assert_eq!(status(change("DELETE", &alice)).await, StatusCode::OK);
    let blob = Request::post("/v2/acme/app/blobs/uploads/")
        .header(header::AUTHORIZATION, &bob)
        .body(Body::empty())
        .unwrap();
    assert_eq!(status(blob).await, StatusCode::FORBIDDEN);
}
