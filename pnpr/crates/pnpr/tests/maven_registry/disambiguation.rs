use super::put_req;
use crate::{
    ecosystem::{
        HostedSource,
        body_bytes,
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
use pnpr_maven::checksums::{
    ArtifactDigests,
    ChecksumAlgorithm,
};
use tempfile::TempDir;
use tower::ServiceExt;

#[tokio::test]
async fn owners_group_and_snapshot_artifact_id_and_denied_delete_stay_intact() {
    let tmp = TempDir::new().unwrap();
    let mut config = mixed_router_config(
        tmp.path().join("storage"),
        Ecosystem::Maven,
        HostedSource {
            name: "internal",
            namespace: "maven",
            access: "$all",
            packages: &[
                "owners/*",
                "owners.example/*",
                "com.example/protected-lib",
                "com.example/*",
            ],
        },
        ("central", "http://127.0.0.1:9/repo/"),
    );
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
    let bob_id = auth.users
        .account_id("bob")
        .await
        .unwrap()
        .unwrap();
    config.routing.hosted.get_mut("internal").unwrap().rules = pnpr::PackageRules::new(
        vec![pnpr_policy::PackageRule {
            pattern: pnpr_registry::PackagePattern::parse(
                "com.example/protected-lib",
                Ecosystem::Maven,
            )
            .unwrap(),
            access: None,
            publish: Some(pnpr_policy::AccessList::from_tokens([bob_id.as_str()])),
            unpublish: None,
        }],
        Some(pnpr::AccessList::from_tokens(["$all"])),
    );

    let alice_bearer = format!("Bearer {alice_token}");
    let bob_bearer = format!("Bearer {bob_token}");
    let app = router_with_auth(config, auth);

    for path in [
        "/maven/owners/demo/1.0/demo-1.0.jar",
        "/maven/~internal/owners/example/demo/1.0/demo-1.0.jar",
    ] {
        let put = app
            .clone()
            .oneshot(put_req(path, b"owners-group-jar".to_vec(), Some(&alice_bearer)))
            .await
            .unwrap();
        assert_eq!(put.status(), StatusCode::CREATED, "PUT {path}");
        let get = app
            .clone()
            .oneshot(
                Request::get(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get.status(), StatusCode::OK, "GET {path}");
        assert_eq!(body_bytes(get.into_body()).await, b"owners-group-jar");
    }

    let snap_art_jar = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/my-lib-SNAPSHOT/1.0.0/my-lib-SNAPSHOT-1.0.0.jar",
            b"snap-named-jar".to_vec(),
            Some(&alice_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(snap_art_jar.status(), StatusCode::CREATED);
    let snap_art_meta = app
        .clone()
        .oneshot(
            Request::get("/maven/com/example/my-lib-SNAPSHOT/maven-metadata.xml")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(snap_art_meta.status(), StatusCode::OK);
    let snap_art_xml = String::from_utf8(body_bytes(snap_art_meta.into_body()).await).unwrap();
    assert!(snap_art_xml.contains("<artifactId>my-lib-SNAPSHOT</artifactId>"), "{snap_art_xml}");

    let uploaded_snap_art_meta = b"<metadata><groupId>com.example</groupId><artifactId>my-lib-SNAPSHOT</artifactId><versioning><versions><version>1.0.0</version></versions></versioning></metadata>";
    let uploaded_snap_art_sha256 = ArtifactDigests::compute_all(uploaded_snap_art_meta)
        .get(ChecksumAlgorithm::Sha256)
        .unwrap()
        .to_owned();
    let put_snap_art_meta = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/my-lib-SNAPSHOT/maven-metadata.xml",
            uploaded_snap_art_meta.to_vec(),
            Some(&alice_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(put_snap_art_meta.status(), StatusCode::CREATED);
    let put_snap_art_sha256 = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/my-lib-SNAPSHOT/maven-metadata.xml.sha256",
            uploaded_snap_art_sha256.into_bytes(),
            Some(&alice_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(put_snap_art_sha256.status(), StatusCode::CREATED);

    let put_fb_jar = app
        .clone()
        .oneshot(put_req(
            "/maven/owners/example/my-lib-SNAPSHOT/1.0.0/my-lib-SNAPSHOT-1.0.0.jar",
            b"fb-jar".to_vec(),
            Some(&alice_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(put_fb_jar.status(), StatusCode::CREATED);
    assert_eq!(
        app.clone()
            .oneshot(put_req(
                "/maven/owners/example/my-lib-SNAPSHOT/example-my-lib-20260401.120000-1.jar",
                b"snap-jar".to_vec(),
                Some(&alice_bearer),
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED,
    );
    let snap_xml = b"<metadata><groupId>owners</groupId><artifactId>example</artifactId><version>my-lib-SNAPSHOT</version><versioning><snapshot><timestamp>20260401.120000</timestamp><buildNumber>1</buildNumber></snapshot><lastUpdated>20260401120000</lastUpdated></versioning></metadata>";
    let snap_sha256 = ArtifactDigests::compute_all(snap_xml)
        .get(ChecksumAlgorithm::Sha256)
        .unwrap()
        .to_owned();
    assert_eq!(
        app.clone()
            .oneshot(put_req(
                "/maven/owners/example/my-lib-SNAPSHOT/maven-metadata.xml",
                snap_xml.to_vec(),
                Some(&alice_bearer),
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED,
    );
    assert_eq!(
        app.clone()
            .oneshot(put_req(
                "/maven/owners/example/my-lib-SNAPSHOT/maven-metadata.xml.sha256",
                snap_sha256.into_bytes(),
                Some(&alice_bearer),
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED,
    );

    let put_protected = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/protected-lib/1.0.0/protected-lib-1.0.0.jar",
            b"protected-bytes".to_vec(),
            Some(&bob_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(put_protected.status(), StatusCode::CREATED);

    let denied_admin_delete = app
        .clone()
        .oneshot(
            Request::delete("/maven/com/example/protected-lib/1.0.0/protected-lib-1.0.0.jar")
                .header(header::AUTHORIZATION, &alice_bearer)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied_admin_delete.status(), StatusCode::FORBIDDEN);

    let still_present = app
        .clone()
        .oneshot(
            Request::get("/maven/com/example/protected-lib/1.0.0/protected-lib-1.0.0.jar")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(still_present.status(), StatusCode::OK);
    assert_eq!(body_bytes(still_present.into_body()).await, b"protected-bytes");
}

#[tokio::test]
async fn disambiguation_does_not_block_public_snapshots_or_long_group_uploads() {
    let mut upstream = mockito::Server::new_async().await;
    let snapshot_xml = b"<metadata><groupId>com.example</groupId><artifactId>lib</artifactId><version>1.0-SNAPSHOT</version><versioning><snapshot><timestamp>20260401.120000</timestamp><buildNumber>1</buildNumber></snapshot><lastUpdated>20260401120000</lastUpdated></versioning></metadata>";
    let upstream_mock = upstream
        .mock("GET", "/com/example/lib/1.0-SNAPSHOT/maven-metadata.xml")
        .with_body(snapshot_xml.as_slice())
        .expect(1)
        .create_async()
        .await;

    let long_group_segments = ["a"; 120].join(".");
    let long_group_path = ["a"; 120].join("/");
    let long_group_pattern = format!("{long_group_segments}/*");

    let tmp = TempDir::new().unwrap();
    let mut config = mixed_router_config(
        tmp.path().join("storage"),
        Ecosystem::Maven,
        HostedSource {
            name: "internal",
            namespace: "maven",
            access: "$all",
            packages: &["com.example.lib/*", long_group_pattern.as_str()],
        },
        ("central", &format!("{}/", upstream.url())),
    );
    let auth = AuthState::in_memory();
    let bob_token = issue_token(&auth, "bob").await;
    let bob_id = auth.users
        .account_id("bob")
        .await
        .unwrap()
        .unwrap();
    config.routing.hosted.get_mut("internal").unwrap().rules = pnpr::PackageRules::new(
        vec![pnpr_policy::PackageRule {
            pattern: pnpr_registry::PackagePattern::parse("com.example.lib/*", Ecosystem::Maven)
                .unwrap(),
            access: Some(pnpr_policy::AccessList::from_tokens([bob_id.as_str()])),
            publish: None,
            unpublish: None,
        }],
        Some(pnpr::AccessList::from_tokens(["$all"])),
    );
    let app = router_with_auth(config, auth);

    let bob_bearer = format!("Bearer {bob_token}");
    let put_shadow_fallback = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/lib/1.0-SNAPSHOT/9.9.9/1.0-SNAPSHOT-9.9.9.jar",
            b"hosted-fallback-jar".to_vec(),
            Some(&bob_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(put_shadow_fallback.status(), StatusCode::CREATED);

    let anon_snap = app
        .clone()
        .oneshot(
            Request::get("/maven/com/example/lib/1.0-SNAPSHOT/maven-metadata.xml")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(anon_snap.status(), StatusCode::OK);
    assert_eq!(body_bytes(anon_snap.into_body()).await, snapshot_xml);
    upstream_mock.assert_async().await;

    let bob_snap = app
        .clone()
        .oneshot(
            Request::get("/maven/com/example/lib/1.0-SNAPSHOT/maven-metadata.xml")
                .header(header::AUTHORIZATION, &bob_bearer)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bob_snap.status(), StatusCode::OK);
    assert_eq!(body_bytes(bob_snap.into_body()).await, snapshot_xml);

    let put_long_jar = app
        .clone()
        .oneshot(put_req(
            &format!("/maven/{long_group_path}/lib/1.0-SNAPSHOT/lib-1.0-SNAPSHOT.jar"),
            b"long-group-jar".to_vec(),
            Some(&bob_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(put_long_jar.status(), StatusCode::CREATED);

    let long_snap_meta = format!(
        "<metadata><groupId>{long_group_segments}</groupId><artifactId>lib</artifactId><version>1.0-SNAPSHOT</version><versioning><snapshot><timestamp>20260401.120001</timestamp><buildNumber>2</buildNumber></snapshot><lastUpdated>20260401120001</lastUpdated></versioning></metadata>",
    );
    let long_snap_sha256 = ArtifactDigests::compute_all(long_snap_meta.as_bytes())
        .get(ChecksumAlgorithm::Sha256)
        .unwrap()
        .to_owned();
    let put_long_meta = app
        .clone()
        .oneshot(put_req(
            &format!("/maven/{long_group_path}/lib/1.0-SNAPSHOT/maven-metadata.xml"),
            long_snap_meta.into_bytes(),
            Some(&bob_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(put_long_meta.status(), StatusCode::CREATED);
    let put_long_sha256 = app
        .clone()
        .oneshot(put_req(
            &format!("/maven/{long_group_path}/lib/1.0-SNAPSHOT/maven-metadata.xml.sha256"),
            long_snap_sha256.into_bytes(),
            Some(&bob_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(put_long_sha256.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn private_upstream_does_not_block_public_hosted_snapshot_artifact_id_metadata() {
    let tmp = TempDir::new().unwrap();
    let mut config = mixed_router_config(
        tmp.path().join("storage"),
        Ecosystem::Maven,
        HostedSource {
            name: "internal",
            namespace: "maven",
            access: "$all",
            packages: &["com.example/my-lib-SNAPSHOT"],
        },
        ("central", "http://127.0.0.1:9/repo/"),
    );
    config.routing.upstreams.get_mut("central").unwrap().rules = pnpr::PackageRules::new(
        Vec::new(),
        Some(pnpr_policy::AccessList::from_tokens(["$authenticated"])),
    );

    let auth = AuthState::in_memory();
    let bob_token = issue_token(&auth, "bob").await;
    let bob_bearer = format!("Bearer {bob_token}");
    let app = router_with_auth(config, auth);

    let put_jar = app
        .clone()
        .oneshot(put_req(
            "/maven/com/example/my-lib-SNAPSHOT/1.0.0/my-lib-SNAPSHOT-1.0.0.jar",
            b"public-hosted-jar".to_vec(),
            Some(&bob_bearer),
        ))
        .await
        .unwrap();
    assert_eq!(put_jar.status(), StatusCode::CREATED);

    let denied_upstream = app
        .clone()
        .oneshot(
            Request::get("/maven/com/example/other-lib/maven-metadata.xml")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied_upstream.status(), StatusCode::UNAUTHORIZED);

    let public_meta = app
        .clone()
        .oneshot(
            Request::get("/maven/com/example/my-lib-SNAPSHOT/maven-metadata.xml")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(public_meta.status(), StatusCode::OK);
    let cache_ctrl = public_meta.headers()[header::CACHE_CONTROL].to_str().unwrap();
    assert!(cache_ctrl.contains("private"), "{cache_ctrl}");
    let xml = String::from_utf8(body_bytes(public_meta.into_body()).await).unwrap();
    assert!(xml.contains("<artifactId>my-lib-SNAPSHOT</artifactId>"), "{xml}");

    let head_public_meta = app
        .clone()
        .oneshot(
            Request::head("/maven/com/example/my-lib-SNAPSHOT/maven-metadata.xml")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(head_public_meta.status(), StatusCode::OK);
    assert!(body_bytes(head_public_meta.into_body()).await.is_empty());

    let mut upstream = mockito::Server::new_async().await;
    let upstream_other_xml = b"<metadata><groupId>com.example</groupId><artifactId>my-lib-SNAPSHOT</artifactId><versioning><versions><version>9.9.9</version></versions></versioning></metadata>";
    let upstream_other_sha256 = ArtifactDigests::compute_all(upstream_other_xml)
        .get(ChecksumAlgorithm::Sha256)
        .unwrap()
        .to_owned();
    let _m_xml = upstream
        .mock("GET", "/com/example/my-lib-SNAPSHOT/maven-metadata.xml")
        .with_body(upstream_other_xml.as_slice())
        .create_async()
        .await;
    let _m_sha256 = upstream
        .mock("GET", "/com/example/my-lib-SNAPSHOT/maven-metadata.xml.sha256")
        .with_body(&upstream_other_sha256)
        .create_async()
        .await;

    let tmp_mixed = TempDir::new().unwrap();
    let mixed_cfg = mixed_router_config(
        tmp_mixed.path().join("storage"),
        Ecosystem::Maven,
        HostedSource {
            name: "internal",
            namespace: "maven",
            access: "$all",
            packages: &["com.example/my-lib-SNAPSHOT"],
        },
        ("central", &format!("{}/", upstream.url())),
    );
    let mixed_auth = AuthState::in_memory();
    let mixed_token = issue_token(&mixed_auth, "bob").await;
    let mixed_app = router_with_auth(mixed_cfg, mixed_auth);
    assert_eq!(
        mixed_app
            .clone()
            .oneshot(put_req(
                "/maven/com/example/my-lib-SNAPSHOT/1.0.0/my-lib-SNAPSHOT-1.0.0.jar",
                b"public-hosted-jar".to_vec(),
                Some(&format!("Bearer {mixed_token}")),
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED,
    );
    let hosted_xml = body_bytes(
        mixed_app
            .clone()
            .oneshot(
                Request::get("/maven/com/example/my-lib-SNAPSHOT/maven-metadata.xml")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body(),
    )
    .await;
    let hosted_sha256 = ArtifactDigests::compute_all(&hosted_xml)
        .get(ChecksumAlgorithm::Sha256)
        .unwrap()
        .to_owned();
    assert_ne!(hosted_sha256, upstream_other_sha256);

    let got_sha256 = mixed_app
        .oneshot(
            Request::get("/maven/com/example/my-lib-SNAPSHOT/maven-metadata.xml.sha256")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(got_sha256.status(), StatusCode::OK);
    assert_eq!(body_bytes(got_sha256.into_body()).await, hosted_sha256.as_bytes());
}
