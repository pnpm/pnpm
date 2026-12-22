//! Package `time` entries are set by the registry clock, never by a publish
//! or package-document update.

use super::{
    add_user_and_get_token,
    body_json,
    router,
    static_config,
};
use crate::npm::publish_doc;
use axum::{
    body::Body,
    http::{
        Request,
        StatusCode,
    },
};
use serde_json::{
    Value,
    json,
};
use tempfile::TempDir;
use tower::ServiceExt;

const BACKDATED: &str = "2000-01-01T00:00:00.000Z";

#[tokio::test]
async fn publish_and_rewrite_ignore_submitted_time() {
    let tmp = TempDir::new().unwrap();
    let (app, token) = signed_in(&tmp).await;
    for version in ["1.0.0", "2.0.0"] {
        let mut body = publish_doc("backdated", version, version.as_bytes());
        body["time"] = json!({ "created": BACKDATED, "modified": BACKDATED, version: BACKDATED });
        publish(&app, &token, "backdated", &body).await;
    }
    let published = read_for_write(&app, &token, "backdated").await;
    let stored_time = published["time"]
        .as_object()
        .unwrap()
        .clone();
    for key in ["created", "modified", "1.0.0", "2.0.0"] {
        let value = stored_time[key].as_str().unwrap();
        assert_ne!(value, BACKDATED, "time.{key} must come from the registry clock");
    }
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;

    let mut rewrite = published.clone();
    rewrite["versions"]
        .as_object_mut()
        .unwrap()
        .remove("1.0.0");
    rewrite["time"] = json!({ "created": BACKDATED, "modified": BACKDATED, "2.0.0": BACKDATED });
    rewrite_document(&app, &token, "backdated", &rewrite).await;

    let mut rewritten = read_for_write(&app, &token, "backdated").await["time"]
        .as_object()
        .unwrap()
        .clone();
    let modified = rewritten.remove("modified").unwrap();
    assert!(
        modified.as_str().unwrap() > stored_time["modified"].as_str().unwrap(),
        "a rewrite that removes a version must move time.modified forward",
    );
    let mut expected = stored_time;
    expected.remove("1.0.0");
    expected.remove("modified");
    assert_eq!(rewritten, expected);
}

#[tokio::test]
async fn a_rewrite_that_removes_no_version_keeps_the_stored_time() {
    let tmp = TempDir::new().unwrap();
    let (app, token) = signed_in(&tmp).await;
    publish(&app, &token, "unchanged", &publish_doc("unchanged", "1.0.0", b"1.0.0")).await;
    let published = read_for_write(&app, &token, "unchanged").await;

    let mut rewrite = published.clone();
    rewrite["time"]["modified"] = json!(BACKDATED);
    rewrite_document(&app, &token, "unchanged", &rewrite).await;

    assert_eq!(read_for_write(&app, &token, "unchanged").await["time"], published["time"]);
}

#[tokio::test]
async fn a_rewrite_that_changes_a_tag_moves_modified() {
    let tmp = TempDir::new().unwrap();
    let (app, token) = signed_in(&tmp).await;
    for version in ["1.0.0", "2.0.0"] {
        publish(&app, &token, "retagged", &publish_doc("retagged", version, version.as_bytes()))
            .await;
    }
    let published = read_for_write(&app, &token, "retagged").await;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;

    let mut rewrite = published.clone();
    rewrite["dist-tags"]["previous"] = json!("1.0.0");
    rewrite_document(&app, &token, "retagged", &rewrite).await;

    let rewritten = read_for_write(&app, &token, "retagged").await;
    assert_eq!(rewritten["dist-tags"]["previous"], "1.0.0");
    assert!(
        rewritten["time"]["modified"].as_str().unwrap()
            > published["time"]["modified"].as_str().unwrap(),
        "a rewrite that changes the package must move time.modified forward",
    );
}

async fn signed_in(tmp: &TempDir) -> (axum::Router, String) {
    let app = router(static_config(tmp.path().to_path_buf()));
    add_user_and_get_token(app, "alice", "secret123").await
}

async fn publish(app: &axum::Router, token: &str, name: &str, body: &Value) {
    let request = Request::put(format!("/npm/{name}"))
        .header("content-type", "application/json")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::from(serde_json::to_vec(body).unwrap()))
        .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
}

async fn read_for_write(app: &axum::Router, token: &str, name: &str) -> Value {
    let request = Request::get(format!("/npm/{name}?write=true"))
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    body_json(response.into_body()).await
}

async fn rewrite_document(app: &axum::Router, token: &str, name: &str, document: &Value) {
    let revision = document["_rev"].as_str().unwrap();
    let request = Request::put(format!("/npm/{name}/-rev/{revision}"))
        .header("content-type", "application/json")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::from(serde_json::to_vec(document).unwrap()))
        .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
}
