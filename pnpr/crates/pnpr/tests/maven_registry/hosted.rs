use super::{
    basic_auth,
    maven_config,
    pom_xml,
    put_req,
};
use crate::{
    ecosystem::body_bytes,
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
    router_with_auth,
};
use pnpr_maven::checksums::{
    ArtifactDigests,
    ChecksumAlgorithm,
};
use serde_json::{
    Value,
    json,
};
use tempfile::TempDir;
use tower::ServiceExt;

#[tokio::test]
async fn hosted_maven_publish_download_checksums_metadata_and_immutability() {
    let tmp = TempDir::new().unwrap();
    let config = maven_config(tmp.path().join("storage"), "http://127.0.0.1:9/repo/");
    let auth = AuthState::in_memory();
    let alice_token = issue_token(&auth, "alice").await;
    let bearer = format!("Bearer {alice_token}");
    let basic = basic_auth("alice", &alice_token);
    let app = router_with_auth(config, auth);

    let jar = b"PK\x03\x04fake-jar-payload";
    let pom = pom_xml("com.example", "demo-lib", "1.0.0");
    let jar_digests = ArtifactDigests::compute_all(jar);
    let pom_digests = ArtifactDigests::compute_all(&pom);

    let unauth = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/demo-lib/1.0.0/demo-lib-1.0.0.jar",
            jar.to_vec(),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(unauth.headers()[header::WWW_AUTHENTICATE], r#"Basic realm="pnpr""#);

    let uploaded_meta = b"<metadata><groupId>com.example</groupId><artifactId>demo-lib</artifactId><versioning><versions><version>1.0.0</version></versions></versioning></metadata>";
    let uploaded_meta_digests = ArtifactDigests::compute_all(uploaded_meta);

    for (path, bytes, auth_hdr) in [
        ("/maven/com/example/demo-lib/1.0.0/demo-lib-1.0.0.jar", jar.to_vec(), basic.as_str()),
        (
            "/maven/com/example/demo-lib/1.0.0/demo-lib-1.0.0.jar.sha1",
            jar_digests
                .get(ChecksumAlgorithm::Sha1)
                .unwrap()
                .as_bytes()
                .to_vec(),
            basic.as_str(),
        ),
        (
            "/maven/com/example/demo-lib/1.0.0/demo-lib-1.0.0.jar.md5",
            jar_digests
                .get(ChecksumAlgorithm::Md5)
                .unwrap()
                .as_bytes()
                .to_vec(),
            basic.as_str(),
        ),
        ("/maven/com/example/demo-lib/1.0.0/demo-lib-1.0.0.pom", pom.clone(), bearer.as_str()),
        (
            "/maven/com/example/demo-lib/1.0.0/demo-lib-1.0.0.pom.sha256",
            pom_digests
                .get(ChecksumAlgorithm::Sha256)
                .unwrap()
                .as_bytes()
                .to_vec(),
            bearer.as_str(),
        ),
        ("/maven/com/example/demo-lib/maven-metadata.xml", uploaded_meta.to_vec(), bearer.as_str()),
        (
            "/maven/com/example/demo-lib/maven-metadata.xml.sha1",
            uploaded_meta_digests
                .get(ChecksumAlgorithm::Sha1)
                .unwrap()
                .as_bytes()
                .to_vec(),
            bearer.as_str(),
        ),
    ] {
        let resp = app
            .clone()
            .oneshot(put_req(path, bytes, Some(auth_hdr)))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED, "PUT {path}");
    }

    let bad_sum = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/demo-lib/1.0.0/demo-lib-1.0.0.jar.sha1",
            b"0000000000000000000000000000000000000000".to_vec(),
            Some(&bearer),
        ))
        .await
        .unwrap();
    assert_eq!(bad_sum.status(), StatusCode::BAD_REQUEST);

    let wrong_pom = pom_xml("com.example", "other-lib", "1.0.0");
    let spoofed = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/demo-lib/1.0.0/demo-lib-1.0.0.pom",
            wrong_pom,
            Some(&bearer),
        ))
        .await
        .unwrap();
    assert_eq!(spoofed.status(), StatusCode::BAD_REQUEST);

    let jar_resp = app
        .clone()
        .oneshot(
            Request::get("/maven/com/example/demo-lib/1.0.0/demo-lib-1.0.0.jar")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(jar_resp.status(), StatusCode::OK);
    assert_eq!(jar_resp.headers()[header::CONTENT_DISPOSITION], "attachment");
    assert_eq!(jar_resp.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    let etag = jar_resp.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(body_bytes(jar_resp.into_body()).await, jar);

    let pom_resp = app
        .clone()
        .oneshot(
            Request::get("/maven/com/example/demo-lib/1.0.0/demo-lib-1.0.0.pom")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pom_resp.status(), StatusCode::OK);
    assert_eq!(pom_resp.headers()[header::CONTENT_DISPOSITION], "attachment");
    assert_eq!(pom_resp.headers()[header::CONTENT_SECURITY_POLICY], "default-src 'none'; sandbox");
    assert_eq!(pom_resp.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");

    let not_modified = app
        .clone()
        .oneshot(
            Request::get("/maven/com/example/demo-lib/1.0.0/demo-lib-1.0.0.jar")
                .header(header::IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);

    let head_resp = app
        .clone()
        .oneshot(
            Request::head("/maven/com/example/demo-lib/1.0.0/demo-lib-1.0.0.jar")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(head_resp.status(), StatusCode::OK);
    assert_eq!(head_resp.headers()[header::CONTENT_LENGTH], jar.len().to_string());
    assert!(body_bytes(head_resp.into_body()).await.is_empty());

    let sha512_resp = app
        .clone()
        .oneshot(
            Request::get("/maven/com/example/demo-lib/1.0.0/demo-lib-1.0.0.jar.sha512")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sha512_resp.status(), StatusCode::OK);
    assert_eq!(
        body_bytes(sha512_resp.into_body()).await,
        jar_digests
            .get(ChecksumAlgorithm::Sha512)
            .unwrap()
            .as_bytes(),
    );

    let meta_resp = app
        .clone()
        .oneshot(
            Request::get("/maven/com/example/demo-lib/maven-metadata.xml")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(meta_resp.status(), StatusCode::OK);
    assert_eq!(meta_resp.headers()[header::CONTENT_SECURITY_POLICY], "default-src 'none'; sandbox");
    let meta_xml = String::from_utf8(body_bytes(meta_resp.into_body()).await).unwrap();
    assert!(meta_xml.contains("<release>1.0.0</release>"));
    assert!(meta_xml.contains("<version>1.0.0</version>"));

    let conflict = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/demo-lib/1.0.0/demo-lib-1.0.0.jar",
            b"tampered-jar".to_vec(),
            Some(&bearer),
        ))
        .await
        .unwrap();
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn snapshots_allow_updates_and_named_registry_and_owners_and_admin_delete_work() {
    let tmp = TempDir::new().unwrap();
    let mut config = maven_config(tmp.path().join("storage"), "http://127.0.0.1:9/repo/");
    let auth = AuthState::in_memory();
    let alice_token = issue_token(&auth, "alice").await;
    let bob_token = issue_token(&auth, "bob").await;
    config.identity.admins.insert(
        auth.users
            .account_id("alice")
            .await
            .unwrap()
            .unwrap(),
    );
    let alice_bearer = format!("Bearer {alice_token}");
    let bob_bearer = format!("Bearer {bob_token}");
    let app = router_with_auth(config, auth);

    let snap_v1 = b"snapshot-jar-build-1";
    let resp = app
        .clone()
        .oneshot(put_req(
            "/maven/~internal/com/example/snap-lib/1.2.0-SNAPSHOT/snap-lib-1.2.0-SNAPSHOT.jar",
            snap_v1.to_vec(),
            Some(&alice_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let snap_v2 = b"snapshot-jar-build-2-updated";
    let resp = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/snap-lib/1.2.0-SNAPSHOT/snap-lib-1.2.0-SNAPSHOT.jar",
            snap_v2.to_vec(),
            Some(&alice_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let snap_meta = br#"<?xml version="1.0" encoding="UTF-8"?>
<metadata modelVersion="1.1.0">
  <groupId>com.example</groupId>
  <artifactId>snap-lib</artifactId>
  <version>1.2.0-SNAPSHOT</version>
  <versioning>
    <snapshot><timestamp>20261207.120000</timestamp><buildNumber>2</buildNumber></snapshot>
    <lastUpdated>20261207120000</lastUpdated>
  </versioning>
</metadata>"#;
    let snap_meta_digests = ArtifactDigests::compute_all(snap_meta);
    for _ in 0..2 {
        let put_snap_meta = app
            .clone()
            .oneshot(put_req(
                "/maven/com/example/snap-lib/1.2.0-SNAPSHOT/maven-metadata.xml",
                snap_meta.to_vec(),
                Some(&alice_bearer),
            ))
            .await
            .unwrap();
        assert_eq!(put_snap_meta.status(), StatusCode::CREATED);
    }

    let put_snap_sha256 = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/snap-lib/1.2.0-SNAPSHOT/maven-metadata.xml.sha256",
            snap_meta_digests
                .get(ChecksumAlgorithm::Sha256)
                .unwrap()
                .as_bytes()
                .to_vec(),
            Some(&alice_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(put_snap_sha256.status(), StatusCode::CREATED);

    let got_snap_meta = app
        .clone()
        .oneshot(
            Request::get("/maven/com/example/snap-lib/1.2.0-SNAPSHOT/maven-metadata.xml")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(got_snap_meta.status(), StatusCode::OK);
    let snap_meta_body = String::from_utf8(body_bytes(got_snap_meta.into_body()).await).unwrap();
    assert!(snap_meta_body.contains("<timestamp>20261207.120000</timestamp>"));
    assert!(snap_meta_body.contains("<buildNumber>2</buildNumber>"));

    let got_snap = app
        .clone()
        .oneshot(
            Request::get("/maven/com/example/snap-lib/1.2.0-SNAPSHOT/snap-lib-1.2.0-SNAPSHOT.jar")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(got_snap.status(), StatusCode::OK);
    assert_eq!(body_bytes(got_snap.into_body()).await, snap_v2);

    let bob_denied = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/snap-lib/1.2.0-SNAPSHOT/snap-lib-1.2.0-SNAPSHOT.jar",
            b"bob-attempt".to_vec(),
            Some(&bob_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(bob_denied.status(), StatusCode::FORBIDDEN);

    let add_owner = app
        .clone()
        .oneshot(
            Request::put("/maven/-/owners/com.example/snap-lib")
                .header(header::AUTHORIZATION, &alice_bearer)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"users":["bob"]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(add_owner.status(), StatusCode::OK);

    let list_owners = app
        .clone()
        .oneshot(
            Request::get("/maven/~internal/-/owners/com.example/snap-lib")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_owners.status(), StatusCode::OK);
    let owners_json: Value =
        serde_json::from_slice(&body_bytes(list_owners.into_body()).await).unwrap();
    assert_eq!(
        owners_json["users"]
            .as_array()
            .unwrap()
            .len(),
        2,
    );

    let rel_jar = b"release-1.0.0-jar";
    let put_rel = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/snap-lib/1.0.0/snap-lib-1.0.0.jar",
            rel_jar.to_vec(),
            Some(&bob_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(put_rel.status(), StatusCode::CREATED);

    let bob_delete = app
        .clone()
        .oneshot(
            Request::delete("/maven/com/example/snap-lib/1.0.0/snap-lib-1.0.0.jar")
                .header(header::AUTHORIZATION, &bob_bearer)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bob_delete.status(), StatusCode::FORBIDDEN);

    let alice_delete = app
        .clone()
        .oneshot(
            Request::delete("/maven/com/example/snap-lib/1.0.0/snap-lib-1.0.0.jar")
                .header(header::AUTHORIZATION, &alice_bearer)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(alice_delete.status(), StatusCode::NO_CONTENT);

    let reupload = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/snap-lib/1.0.0/snap-lib-1.0.0.jar",
            rel_jar.to_vec(),
            Some(&alice_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(reupload.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn resolver_refuses_maven_requests_as_unsupported_for_pnpm() {
    let tmp = TempDir::new().unwrap();
    let config = maven_config(tmp.path().join("storage"), "http://127.0.0.1:9/repo/");
    let auth = AuthState::in_memory();
    let token = issue_token(&auth, "alice").await;
    let app = router_with_auth(config, auth);
    let body = json!({
        "ecosystem": "maven",
        "dependencies": []
    });
    let resp = app
        .oneshot(
            Request::post("/-/pnpr/v0/resolve")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(resp.status(), StatusCode::OK);
    let bytes = body_bytes(resp.into_body()).await;
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("maven"), "{text}");
}

#[tokio::test]
async fn snapshot_metadata_rejects_last_updated_that_is_not_a_maven_timestamp() {
    let tmp = TempDir::new().unwrap();
    let config = maven_config(tmp.path().join("storage"), "http://127.0.0.1:9/repo/");
    let auth = AuthState::in_memory();
    let bearer = format!("Bearer {}", issue_token(&auth, "alice").await);
    let app = router_with_auth(config, auth);

    let resp = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/snap-lib/1.0.0-SNAPSHOT/snap-lib-1.0.0-SNAPSHOT.jar",
            b"snapshot-jar".to_vec(),
            Some(&bearer),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let snapshot_metadata = |last_updated: &str| {
        format!(
            r"<metadata>
  <groupId>com.example</groupId>
  <artifactId>snap-lib</artifactId>
  <version>1.0.0-SNAPSHOT</version>
  <versioning><lastUpdated>{last_updated}</lastUpdated></versioning>
</metadata>",
        )
        .into_bytes()
    };
    for (last_updated, expected) in [
        ("2026120712000000000000000000000000", StatusCode::BAD_REQUEST),
        ("2026-12-07T12:00", StatusCode::BAD_REQUEST),
        ("20261207120000", StatusCode::CREATED),
    ] {
        let resp = app
            .clone()
            .oneshot(put_req(
                "/maven/com/example/snap-lib/1.0.0-SNAPSHOT/maven-metadata.xml",
                snapshot_metadata(last_updated),
                Some(&bearer),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), expected, "lastUpdated {last_updated}");
    }
}
