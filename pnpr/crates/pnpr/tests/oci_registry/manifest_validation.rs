use super::{
    app,
    basic,
    digest_of,
    get,
    image_manifest,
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
use serde_json::{
    Value,
    json,
};
use tempfile::TempDir;
use tower::ServiceExt;

#[tokio::test]
async fn a_manifest_pushed_under_the_wrong_digest_is_refused() {
    let tmp = TempDir::new().unwrap();
    let app = app(&tmp);
    let auth = basic(&token(&app).await);
    push_blob(&app, &auth, "acme/app", b"config").await;
    push_blob(&app, &auth, "acme/app", b"layer").await;

    let wrong = digest_of(b"not the manifest");
    let request = Request::put(format!("/v2/acme/app/manifests/{wrong}"))
        .header(header::AUTHORIZATION, &auth)
        .header(header::CONTENT_TYPE, "application/vnd.oci.image.manifest.v1+json")
        .body(Body::from(image_manifest("config", &["layer"])))
        .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let payload: Value = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
    assert_eq!(payload["errors"][0]["code"], "DIGEST_INVALID");
}

#[tokio::test]
async fn a_manifest_whose_descriptor_size_is_wrong_is_refused() {
    let tmp = TempDir::new().unwrap();
    let app = app(&tmp);
    let auth = basic(&token(&app).await);
    push_blob(&app, &auth, "acme/app", b"config").await;
    push_blob(&app, &auth, "acme/app", b"layer").await;

    // The blobs are there, but the manifest lies about how long the layer is,
    // which a client that verifies descriptors would refuse to pull.
    let manifest = serde_json::to_vec(&json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": { "digest": digest_of(b"config"), "size": 6 },
        "layers": [{ "digest": digest_of(b"layer"), "size": 9999 }],
    }))
    .unwrap();
    let request = Request::put("/v2/acme/app/manifests/1.0")
        .header(header::AUTHORIZATION, &auth)
        .header(header::CONTENT_TYPE, "application/vnd.oci.image.manifest.v1+json")
        .body(Body::from(manifest))
        .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let payload: Value = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
    assert_eq!(payload["errors"][0]["code"], "MANIFEST_INVALID");
}

#[tokio::test]
async fn a_repeated_descriptor_with_a_wrong_size_is_refused() {
    let tmp = TempDir::new().unwrap();
    let app = app(&tmp);
    let auth = basic(&token(&app).await);
    push_blob(&app, &auth, "acme/app", b"config").await;
    push_blob(&app, &auth, "acme/app", b"layer").await;

    let manifest = serde_json::to_vec(&json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": { "digest": digest_of(b"config"), "size": 6 },
        "layers": [
            { "digest": digest_of(b"layer"), "size": 5 },
            { "digest": digest_of(b"layer"), "size": 9999 },
        ],
    }))
    .unwrap();
    let request = Request::put("/v2/acme/app/manifests/1.0")
        .header(header::AUTHORIZATION, &auth)
        .header(header::CONTENT_TYPE, "application/vnd.oci.image.manifest.v1+json")
        .body(Body::from(manifest))
        .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let payload: Value = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
    assert_eq!(payload["errors"][0]["code"], "MANIFEST_INVALID");
}

#[tokio::test]
async fn a_reference_that_is_neither_tag_nor_digest_is_refused() {
    let tmp = TempDir::new().unwrap();
    let app = app(&tmp);
    let auth = basic(&token(&app).await);
    push_image(&app, &auth, "acme/app", "1.0").await;

    // `sha256:short` parses as neither, and storing it verbatim would leave a
    // digest-shaped entry in the tag list.
    for reference in ["sha256:short", ".leading-dot", "-leading-dash"] {
        let request = Request::put(format!("/v2/acme/app/manifests/{reference}"))
            .header(header::AUTHORIZATION, &auth)
            .header(header::CONTENT_TYPE, "application/vnd.oci.image.manifest.v1+json")
            .body(Body::from(image_manifest("config", &["layer"])))
            .unwrap();
        let response = app
            .clone()
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{reference} should not be a tag");
    }

    let response = get(&app, "/v2/acme/app/tags/list").await;
    let payload: Value = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
    assert_eq!(payload["tags"], json!(["1.0"]));
}

#[tokio::test]
async fn a_manifest_repeating_one_descriptor_is_not_thousands_of_lookups() {
    let tmp = TempDir::new().unwrap();
    let app = app(&tmp);
    let auth = basic(&token(&app).await);
    push_blob(&app, &auth, "acme/app", b"config").await;
    push_blob(&app, &auth, "acme/app", b"layer").await;

    // One digest repeated far past any real image. It is looked up once, so
    // this is accepted rather than turned into a lookup per entry.
    let layer = json!({ "digest": digest_of(b"layer"), "size": 5 });
    let manifest = serde_json::to_vec(&json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": { "digest": digest_of(b"config"), "size": 6 },
        "layers": vec![layer; 20_000],
    }))
    .unwrap();
    let request = Request::put("/v2/acme/app/manifests/1.0")
        .header(header::AUTHORIZATION, &auth)
        .header(header::CONTENT_TYPE, "application/vnd.oci.image.manifest.v1+json")
        .body(Body::from(manifest))
        .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
}
