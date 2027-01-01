use super::{
    maven_config,
    pom_xml,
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
use flate2::read::GzDecoder;
use pnpr::{
    AuthState,
    router_with_auth,
};
use pnpr_maven::checksums::{
    ArtifactDigests,
    ChecksumAlgorithm,
};
use std::io::Read;
use tempfile::TempDir;
use tower::ServiceExt;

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
    let sha256_404 = upstream
        .mock("GET", "/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.jar.sha256")
        .with_status(404)
        .create_async()
        .await;
    let sha512_404 = upstream
        .mock("GET", "/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.jar.sha512")
        .with_status(404)
        .create_async()
        .await;
    let jar_mock = upstream
        .mock("GET", "/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.jar")
        .with_body(jar.as_slice())
        .expect(1)
        .create_async()
        .await;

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
    sha256_404.assert_async().await;
    sha512_404.assert_async().await;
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
async fn upstream_rejects_mismatched_checksum_across_repeats_and_falls_back_past_malformed_sha1() {
    let mut upstream = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let config = maven_config(tmp.path().join("storage"), &format!("{}/", upstream.url()));
    let app = router_with_auth(config, AuthState::in_memory());

    let mismatched_jar = b"corrupted-upstream-jar";
    let wrong_sha1 = ArtifactDigests::compute_all(b"expected-jar")
        .get(ChecksumAlgorithm::Sha1)
        .unwrap()
        .to_owned();
    let _m_256_404 = upstream
        .mock("GET", "/org/example/bad-sum/1.0/bad-sum-1.0.jar.sha256")
        .with_status(404)
        .create_async()
        .await;
    let _m_512_404 = upstream
        .mock("GET", "/org/example/bad-sum/1.0/bad-sum-1.0.jar.sha512")
        .with_status(404)
        .create_async()
        .await;
    let _m_sha1 = upstream
        .mock("GET", "/org/example/bad-sum/1.0/bad-sum-1.0.jar.sha1")
        .with_body(wrong_sha1)
        .create_async()
        .await;
    let m_jar = upstream
        .mock("GET", "/org/example/bad-sum/1.0/bad-sum-1.0.jar")
        .with_body(mismatched_jar.as_slice())
        .expect(2)
        .create_async()
        .await;

    for _ in 0..2 {
        let resp = app
            .clone()
            .oneshot(
                Request::get("/maven/org/example/bad-sum/1.0/bad-sum-1.0.jar")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        if status == StatusCode::OK {
            assert!(axum::body::to_bytes(resp.into_body(), usize::MAX).await.is_err());
        } else {
            assert_eq!(status, StatusCode::BAD_GATEWAY);
        }
    }
    m_jar.assert_async().await;

    let good_jar = b"verified-by-sha256-fallback";
    let good_sha256 = ArtifactDigests::compute_all(good_jar)
        .get(ChecksumAlgorithm::Sha256)
        .unwrap()
        .to_owned();
    let _fb_sha1 = upstream
        .mock("GET", "/org/example/good-sum/1.0/good-sum-1.0.jar.sha1")
        .with_body("not-valid-hex")
        .create_async()
        .await;
    let _fb_sha256 = upstream
        .mock("GET", "/org/example/good-sum/1.0/good-sum-1.0.jar.sha256")
        .with_body(good_sha256)
        .create_async()
        .await;
    let _fb_sha512 = upstream
        .mock("GET", "/org/example/good-sum/1.0/good-sum-1.0.jar.sha512")
        .with_status(404)
        .create_async()
        .await;
    let _fb_jar = upstream
        .mock("GET", "/org/example/good-sum/1.0/good-sum-1.0.jar")
        .with_body(good_jar.as_slice())
        .create_async()
        .await;

    let head_resp = app
        .clone()
        .oneshot(
            Request::head("/maven/org/example/good-sum/1.0/good-sum-1.0.jar")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(head_resp.status(), StatusCode::OK);
    assert_eq!(head_resp.headers()[header::CONTENT_LENGTH], good_jar.len().to_string());

    let ok_resp = app
        .clone()
        .oneshot(
            Request::get("/maven/org/example/good-sum/1.0/good-sum-1.0.jar")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);
    assert_eq!(ok_resp.headers()[header::CONTENT_DISPOSITION], "attachment");
    assert_eq!(body_bytes(ok_resp.into_body()).await, good_jar);
}

#[tokio::test]
async fn uncached_upstream_serves_fresh_snapshot_artifact_and_checksum_sidecar() {
    let mut upstream = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let v1_jar = b"snapshot-jar-v1";
    let v1_sha256 = ArtifactDigests::compute_all(v1_jar)
        .get(ChecksumAlgorithm::Sha256)
        .unwrap()
        .to_owned();
    let mut cached_config =
        maven_config(tmp.path().join("storage"), &format!("{}/", upstream.url()));
    let cached_app = router_with_auth(cached_config.clone(), AuthState::in_memory());

    let m1_sha = upstream
        .mock("GET", "/org/example/snap/1.0-SNAPSHOT/snap-1.0-1.jar.sha256")
        .with_body(v1_sha256)
        .create_async()
        .await;
    let resp_sum1 = cached_app
        .oneshot(
            Request::get("/maven/org/example/snap/1.0-SNAPSHOT/snap-1.0-1.jar.sha256")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_sum1.status(), StatusCode::OK);
    m1_sha.remove_async().await;

    let v2_jar = b"snapshot-jar-v2-updated";
    let v2_sha256 = ArtifactDigests::compute_all(v2_jar)
        .get(ChecksumAlgorithm::Sha256)
        .unwrap()
        .to_owned();
    let _m2_sha = upstream
        .mock("GET", "/org/example/snap/1.0-SNAPSHOT/snap-1.0-1.jar.sha256")
        .with_body(v2_sha256.clone())
        .create_async()
        .await;
    let _m2_jar = upstream
        .mock("GET", "/org/example/snap/1.0-SNAPSHOT/snap-1.0-1.jar")
        .with_body(v2_jar.as_slice())
        .create_async()
        .await;

    cached_config.routing.upstreams
        .values_mut()
        .for_each(|cfg| cfg.caching.tarballs = false);
    let uncached_app = router_with_auth(cached_config, AuthState::in_memory());

    let resp_sum2 = uncached_app
        .clone()
        .oneshot(
            Request::get("/maven/org/example/snap/1.0-SNAPSHOT/snap-1.0-1.jar.sha256")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_sum2.status(), StatusCode::OK);
    assert_eq!(body_bytes(resp_sum2.into_body()).await, v2_sha256.as_bytes());

    let resp_jar2 = uncached_app
        .oneshot(
            Request::get("/maven/org/example/snap/1.0-SNAPSHOT/snap-1.0-1.jar")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_jar2.status(), StatusCode::OK);
    assert_eq!(body_bytes(resp_jar2.into_body()).await, v2_jar);
}

#[tokio::test]
async fn upstream_artifact_is_complete_when_compressed_on_a_cache_miss() {
    let mut upstream = mockito::Server::new_async().await;
    let tmp = TempDir::new().unwrap();
    let config = maven_config(tmp.path().join("storage"), &format!("{}/", upstream.url()));
    let app = router_with_auth(config, AuthState::in_memory());

    let pom = pom_xml("org.example", "lib", "1.0.0");
    let sha256 = ArtifactDigests::compute_all(&pom)
        .get(ChecksumAlgorithm::Sha256)
        .unwrap()
        .to_owned();
    let _sha256_mock = upstream
        .mock("GET", "/org/example/lib/1.0.0/lib-1.0.0.pom.sha256")
        .with_body(sha256)
        .create_async()
        .await;
    let pom_mock = upstream
        .mock("GET", "/org/example/lib/1.0.0/lib-1.0.0.pom")
        .with_body(&pom)
        .expect(1)
        .create_async()
        .await;

    for source in ["upstream", "cache"] {
        let response = app
            .clone()
            .oneshot(
                Request::get("/maven/org/example/lib/1.0.0/lib-1.0.0.pom")
                    .header(header::ACCEPT_ENCODING, "gzip")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{source}");
        assert_eq!(response.headers()[header::CONTENT_ENCODING], "gzip", "{source}");
        let gzipped = body_bytes(response.into_body()).await;
        let mut decoded = Vec::new();
        GzDecoder::new(&gzipped[..]).read_to_end(&mut decoded).unwrap();
        assert_eq!(decoded, pom, "{source}");
    }
    pom_mock.assert_async().await;
}
