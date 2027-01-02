//! What a `cache` grant that covers some packages of an upstream lets its
//! caller have fetched.

use super::{
    body_json,
    config_for,
    drain_resolve_response,
};
use crate::tokens::issue_token;
use axum::{
    Router,
    body::Body,
    http::{
        Request,
        StatusCode,
    },
};
use pnpr::{
    Config,
    router_with_auth,
};
use pnpr_policy::{
    Action,
    Grant,
    GrantSpec,
};
use pnpr_registry::Ecosystem;
use serde_json::{
    Value,
    json,
};
use std::{
    path::PathBuf,
    time::Duration,
};
use tempfile::TempDir;
use tower::ServiceExt;

const AUDIT_BULK: &str = "/npm/~npmjs/-/npm/v1/security/advisories/bulk";
const AUDIT_QUICK: &str = "/npm/~npmjs/-/npm/v1/security/audits/quick";

fn grant(name: &str, include: &[&str], subject: &str, actions: &[Action]) -> Grant {
    let spec = GrantSpec {
        name: name.to_string(),
        include: include
            .iter()
            .map(ToString::to_string)
            .collect(),
        exclude: Vec::new(),
        subjects: actions
            .iter()
            .map(|action| (subject.to_string(), *action))
            .collect(),
    };
    Grant::compile(&spec, Ecosystem::Npm).expect("test grant compiles")
}

/// `warmer` has every package fetched, and `reader` only `@approved/*`.
/// `reader` reads every package and `outsider` only `@approved/*`.
fn granted_config(upstream: &str, storage: PathBuf) -> Config {
    let mut config = config_for(upstream, storage);
    let npmjs = config.routing.upstreams.get_mut("npmjs").unwrap();
    npmjs.public = false;
    npmjs.headers.insert("x-api-key", "upstream-test-token".parse().unwrap());
    npmjs.rules.set_grants(vec![
        grant("warmer", &[], "warmer", &[Action::Read, Action::Cache]),
        grant("reads", &[], "reader", &[Action::Read]),
        grant("approved", &["@approved/*"], "reader", &[Action::Cache]),
        grant("outsider", &["@approved/*"], "outsider", &[Action::Read, Action::Cache]),
    ]);
    config
}

struct Callers {
    app: Router,
    warmer: String,
    reader: String,
    outsider: String,
}

async fn callers(config: Config) -> Callers {
    let auth = crate::tokens::seeded_auth(
        &config,
        &[("warmer", "password"), ("reader", "password"), ("outsider", "password")],
    );
    let warmer = issue_token(&auth, "warmer").await;
    let reader = issue_token(&auth, "reader").await;
    let outsider = issue_token(&auth, "outsider").await;
    Callers { app: router_with_auth(config, auth), warmer, reader, outsider }
}

async fn get(app: &Router, path: &str, token: &str) -> StatusCode {
    let request = Request::get(path)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    app.clone()
        .oneshot(request)
        .await
        .unwrap()
        .status()
}

async fn post(app: &Router, path: &str, token: &str, body: &Value) -> (StatusCode, Value) {
    let request = Request::post(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    (response.status(), body_json(response.into_body()).await)
}

async fn mock_packument(
    upstream: &mut mockito::Server,
    package: &str,
    fetches: usize,
) -> mockito::Mock {
    let (_, tgz) = super::package_tar_and_tgz("{}");
    let packument = json!({
        "name": package,
        "dist-tags": { "latest": "1.0.0" },
        "versions": { "1.0.0": {
            "name": package,
            "version": "1.0.0",
            "dist": {
                "tarball": format!("{}/{package}/-/pkg-1.0.0.tgz", upstream.url()),
                "integrity": super::sha512_integrity(&tgz),
            },
        } },
    });
    upstream
        .mock("GET", mockito::Matcher::Regex(format!("^/{}$", package.replace('/', "(/|%2[fF])"))))
        .with_header("content-type", "application/json")
        .with_body(packument.to_string())
        .expect(fetches)
        .create_async()
        .await
}

#[tokio::test]
async fn a_cache_grant_on_some_packages_fetches_no_others() {
    let mut upstream = mockito::Server::new_async().await;
    let approved = mock_packument(&mut upstream, "@approved/pkg", 1).await;
    let frozen = mock_packument(&mut upstream, "@frozen/secret", 1).await;
    let tmp = TempDir::new().unwrap();
    let mut config = granted_config(&upstream.url(), tmp.path().to_path_buf());
    config.http.packument_ttl = Duration::ZERO;
    let Callers { app, warmer, reader, .. } = callers(config).await;

    assert_eq!(get(&app, "/npm/~npmjs/@approved%2fpkg", &reader).await, StatusCode::OK);
    approved.assert_async().await;

    let secret = "/npm/~npmjs/@frozen%2fsecret";
    assert_eq!(get(&app, secret, &reader).await, StatusCode::FORBIDDEN);
    assert_eq!(get(&app, secret, &warmer).await, StatusCode::OK);
    assert_eq!(get(&app, secret, &reader).await, StatusCode::OK, "the cache holds it, however old");
    frozen.assert_async().await;
}

#[tokio::test]
async fn a_bulk_audit_is_forwarded_only_when_every_package_may_be_fetched() {
    let mut upstream = mockito::Server::new_async().await;
    let audit = upstream
        .mock("POST", "/-/npm/v1/security/advisories/bulk")
        .match_body(r#"{"@approved/pkg":["1.0.0"]}"#)
        .with_header("content-type", "application/json")
        .with_body("{}")
        .expect(1)
        .create_async()
        .await;
    let tmp = TempDir::new().unwrap();
    let Callers { app, reader, .. } =
        callers(granted_config(&upstream.url(), tmp.path().to_path_buf())).await;

    let approved = json!({ "@approved/pkg": ["1.0.0"] });
    assert_eq!(post(&app, AUDIT_BULK, &reader, &approved).await.0, StatusCode::OK);
    let mixed = json!({ "@approved/pkg": ["1.0.0"], "@frozen/secret": ["1.0.0"] });
    assert_eq!(post(&app, AUDIT_BULK, &reader, &mixed).await.0, StatusCode::FORBIDDEN);
    audit.assert_async().await;
}

#[tokio::test]
async fn a_legacy_audit_redacts_a_project_name_the_caller_may_not_have_fetched() {
    let mut upstream = mockito::Server::new_async().await;
    let audit = upstream
        .mock("POST", "/-/npm/v1/security/audits/quick")
        .match_body(mockito::Matcher::PartialJson(json!({
            "name": "pnpr-audit",
            "dependencies": { "@approved/pkg": { "version": "1.0.0" } },
        })))
        .with_header("content-type", "application/json")
        .with_body(json!({ "advisories": {}, "metadata": {} }).to_string())
        .expect(1)
        .create_async()
        .await;
    let tmp = TempDir::new().unwrap();
    let Callers { app, reader, .. } =
        callers(granted_config(&upstream.url(), tmp.path().to_path_buf())).await;

    let project = json!({
        "name": "my-project",
        "dependencies": { "@approved/pkg": { "version": "1.0.0" } },
    });
    let (status, body) = post(&app, AUDIT_QUICK, &reader, &project).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    audit.assert_async().await;
}

async fn resolve_secret(app: &Router, token: &str) -> String {
    let request = Request::post("/-/pnpr/v0/resolve")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(
            json!({
                "dependencies": { "@frozen/secret": "1.0.0" },
                "registry": "http://example.test/npm/~npmjs/",
                "preferFrozenLockfile": false,
            })
            .to_string(),
        ))
        .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    String::from_utf8(drain_resolve_response(response).await.1).unwrap()
}

async fn assert_cached_resolution_stays_private(config: Config) {
    let Callers { app, warmer, reader, outsider } = callers(config).await;
    assert_eq!(get(&app, "/npm/~npmjs/@frozen%2fsecret", &warmer).await, StatusCode::OK);
    let resolved = resolve_secret(&app, &reader).await;
    assert!(resolved.contains(r#""type":"done""#), "{resolved}");
    let denied = resolve_secret(&app, &outsider).await;
    assert!(denied.contains(r#""type":"error""#), "{denied}");
}

#[tokio::test]
async fn a_resolution_from_the_cache_is_not_replayed_to_a_caller_who_may_not_read_it() {
    let mut upstream = mockito::Server::new_async().await;
    mock_packument(&mut upstream, "@frozen/secret", 2).await;

    let tmp = TempDir::new().unwrap();
    let config = granted_config(&upstream.url(), tmp.path().to_path_buf());
    assert_cached_resolution_stays_private(config).await;

    // The reader has `cache` on no package at all.
    let tmp = TempDir::new().unwrap();
    let config = granted_config(&upstream.url(), tmp.path().to_path_buf());
    config.routing.upstreams["npmjs"].rules.set_grants(vec![
        grant("warmer", &[], "warmer", &[Action::Read, Action::Cache]),
        grant("reads", &[], "reader", &[Action::Read]),
        grant("outsider", &["@approved/*"], "outsider", &[Action::Read, Action::Cache]),
    ]);
    assert_cached_resolution_stays_private(config).await;
}
