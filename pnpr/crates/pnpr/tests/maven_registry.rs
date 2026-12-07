//! The Maven 2 repository surface: hosted artifact & checksum uploads,
//! `maven-metadata.xml`, immutable releases, mutable `-SNAPSHOT` updates,
//! coordinate verification, package ownership, admin deletion, and upstream proxy.

use crate::{
    ecosystem as common,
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
use base64::{
    Engine as _,
    engine::general_purpose::STANDARD as BASE64_STANDARD,
};
use common::{
    HostedSource,
    body_bytes,
    mixed_router_config,
};
use pnpr::{
    AuthState,
    Config,
    Ecosystem,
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
use std::path::PathBuf;
use tempfile::TempDir;
use tower::ServiceExt;

fn maven_config(storage: PathBuf, upstream_url: &str) -> Config {
    mixed_router_config(
        storage,
        Ecosystem::Maven,
        HostedSource {
            name: "internal",
            namespace: "maven",
            access: "$all",
            packages: &["com.example/*"],
        },
        ("central", upstream_url),
    )
}

fn pom_xml(group_id: &str, artifact_id: &str, version: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<project xmlns="http://maven.apache.org/POM/4.0.0">
  <modelVersion>4.0.0</modelVersion>
  <groupId>{group_id}</groupId>
  <artifactId>{artifact_id}</artifactId>
  <version>{version}</version>
  <packaging>jar</packaging>
</project>
"#,
    )
    .into_bytes()
}

fn put_req(path: &str, body: Vec<u8>, auth_header: Option<&str>) -> Request<Body> {
    let mut builder = Request::put(path);
    if let Some(auth) = auth_header {
        builder = builder.header(header::AUTHORIZATION, auth);
    }
    builder.body(Body::from(body)).unwrap()
}

fn basic_auth(user: &str, pass: &str) -> String {
    format!("Basic {}", BASE64_STANDARD.encode(format!("{user}:{pass}")))
}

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

    // Unauthenticated PUT gets 401 with Basic challenge.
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

    // Deploy JAR, sidecar checksums, POM, and maven-metadata.xml via Basic auth & Bearer.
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
    ] {
        let resp = app
            .clone()
            .oneshot(put_req(path, bytes, Some(auth_hdr)))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED, "PUT {path}");
    }

    // Mismatched checksum upload is rejected.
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

    // Coordinate spoofing in POM is rejected.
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

    // Downloading the JAR, HEAD, sidecar checksums, ETag / 304, and maven-metadata.xml work.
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
    let etag = jar_resp.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(body_bytes(jar_resp.into_body()).await, jar);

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
    let meta_xml = String::from_utf8(body_bytes(meta_resp.into_body()).await).unwrap();
    assert!(meta_xml.contains("<release>1.0.0</release>"));
    assert!(meta_xml.contains("<version>1.0.0</version>"));

    // Overwriting an immutable release file with different content is rejected.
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

    // Publish first snapshot via named hosted registry `/maven/~internal/`.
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

    // Overwriting the non-timestamped -SNAPSHOT file updates stored bytes cleanly.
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

    // Upload snapshot maven-metadata.xml and read it back.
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

    // Non-owner Bob cannot overwrite Alice's package (`$owners` default).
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

    // Alice adds Bob as an owner via `/maven/owners/com.example/snap-lib`.
    let add_owner = app
        .clone()
        .oneshot(
            Request::put("/maven/owners/com.example/snap-lib")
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
            Request::get("/maven/~internal/owners/com.example/snap-lib")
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

    // Publish a release file then delete it as admin (Alice is first seeded admin in InMemory Auth).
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

    // Re-uploading a deleted release filename is permanently rejected.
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
async fn upstream_proxy_caches_metadata_verifies_sha_and_rejects_unverified_artifacts() {
    let mut upstream = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let config = maven_config(tmp.path().join("storage"), &format!("{}/", upstream.url()));
    let app = router_with_auth(config, AuthState::in_memory());

    let jar = b"upstream-maven-artifact-bytes";
    let digests = ArtifactDigests::compute_all(jar);
    let sha1 = digests
        .get(ChecksumAlgorithm::Sha1)
        .unwrap()
        .to_owned();
    let meta = b"<metadata><groupId>org.apache.commons</groupId><artifactId>commons-lang3</artifactId><versioning><release>3.14.0</release><versions><version>3.14.0</version></versions></versioning></metadata>";

    let meta_mock = upstream
        .mock("GET", "/org/apache/commons/commons-lang3/maven-metadata.xml")
        .with_body(meta.as_slice())
        .expect(1)
        .create_async()
        .await;
    let sha1_mock = upstream
        .mock("GET", "/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.jar.sha1")
        .with_body(format!("{sha1}  commons-lang3-3.14.0.jar\n"))
        .expect(1)
        .create_async()
        .await;
    let jar_mock = upstream
        .mock("GET", "/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.jar")
        .with_body(jar.as_slice())
        .expect(1)
        .create_async()
        .await;

    // Missing Gradle `.module` file returns 404 when absent upstream.
    let module_sha1 = upstream
        .mock("GET", "/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.module.sha1")
        .with_status(404)
        .create_async()
        .await;
    let module_sha256 = upstream
        .mock("GET", "/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.module.sha256")
        .with_status(404)
        .create_async()
        .await;
    let module_sha512 = upstream
        .mock("GET", "/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.module.sha512")
        .with_status(404)
        .create_async()
        .await;
    let module_file = upstream
        .mock("GET", "/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.module")
        .with_status(404)
        .create_async()
        .await;

    // Artifact present upstream WITHOUT any SHA sidecar fails with 502 Bad Gateway.
    let unverified_sha1 = upstream
        .mock("GET", "/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.pom.sha1")
        .with_status(404)
        .create_async()
        .await;
    let unverified_sha256 = upstream
        .mock("GET", "/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.pom.sha256")
        .with_status(404)
        .create_async()
        .await;
    let unverified_sha512 = upstream
        .mock("GET", "/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.pom.sha512")
        .with_status(404)
        .create_async()
        .await;
    let unverified_pom = upstream
        .mock("GET", "/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.pom")
        .with_status(200)
        .with_body(pom_xml("org.apache.commons", "commons-lang3", "3.14.0"))
        .create_async()
        .await;

    // Fetch metadata twice (second is served from cache, mock expect(1)).
    for _ in 0..2 {
        let resp = app
            .clone()
            .oneshot(
                Request::get("/maven/org/apache/commons/commons-lang3/maven-metadata.xml")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(body_bytes(resp.into_body()).await, meta);
    }

    // Fetch verified JAR twice (second is served from cache, mock expect(1)).
    for _ in 0..2 {
        let resp = app
            .clone()
            .oneshot(
                Request::get(
                    "/maven/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.jar",
                )
                .body(Body::empty())
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(body_bytes(resp.into_body()).await, jar);
    }

    let missing_mod = app
        .clone()
        .oneshot(
            Request::get(
                "/maven/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.module",
            )
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_mod.status(), StatusCode::NOT_FOUND);

    let bad_pom = app
        .clone()
        .oneshot(
            Request::get("/maven/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.pom")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_pom.status(), StatusCode::BAD_GATEWAY);

    meta_mock.assert_async().await;
    sha1_mock.assert_async().await;
    jar_mock.assert_async().await;
    module_sha1.assert_async().await;
    module_sha256.assert_async().await;
    module_sha512.assert_async().await;
    module_file.assert_async().await;
    unverified_sha1.assert_async().await;
    unverified_sha256.assert_async().await;
    unverified_sha512.assert_async().await;
    unverified_pom.assert_async().await;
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
