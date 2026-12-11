use super::{
    AuthState,
    Body,
    Ecosystem,
    Request,
    ServiceExt,
    StatusCode,
    TempDir,
    Value,
    body_bytes,
    cargo_config,
    common,
    crate_archive,
    find_file,
    header,
    json,
    metadata,
    publish_body,
    publish_request,
    router_with_auth,
    sha256_hex,
};
use crate::tokens::issue_token;
use pnpr_storage::layout::blob_segment;

#[tokio::test]
async fn config_json_points_downloads_and_the_api_back_at_the_registry() {
    let tmp = TempDir::new().unwrap();
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$all"),
        AuthState::in_memory(),
    );

    let response = app
        .clone()
        .oneshot(
            Request::get("/cargo/index/config.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let config: Value = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
    assert_eq!(
        config,
        json!({ "dl": "http://pnpr.test/cargo/api/v1/crates", "api": "http://pnpr.test/cargo" }),
    );

    // A registry addressed by name advertises its own endpoint.
    for registry in ["crates", "main"] {
        let response = app
            .clone()
            .oneshot(
                Request::get(format!("/cargo/~{registry}/index/config.json"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{registry}");
        assert!(!response.headers().contains_key(header::CACHE_CONTROL), "{registry}");
        let config: Value =
            serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
        assert_eq!(config["api"], format!("http://pnpr.test/cargo/~{registry}"));
    }

    let response = app
        .clone()
        .oneshot(
            Request::get("/npm/~main/-/whoami")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let response = app
        .oneshot(
            Request::get("/npm/~crates/index/config.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn search_hides_a_private_registry_from_an_anonymous_caller() {
    for url in ["/cargo/api/v1/crates?q=demo", "/cargo/api/v1/crates?browse=true"] {
        let tmp = TempDir::new().unwrap();
        let auth = AuthState::in_memory();
        let token = issue_token(&auth, "alice").await;
        let app = router_with_auth(
            cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$authenticated"),
            auth,
        );
        let response = app
            .clone()
            .oneshot(publish_request(
                Some(&token),
                publish_body(&metadata("demo", "0.1.0"), &crate_archive("demo", "0.1.0")),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let response = app
            .clone()
            .oneshot(
                Request::get(url)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
        assert_eq!(body, json!({ "crates": [], "meta": { "total": 0 } }));

        let response = app
            .oneshot(
                Request::get(url)
                    .header(header::AUTHORIZATION, &token)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
        assert_eq!(body["crates"][0]["name"], "demo");
    }
}

#[tokio::test]
async fn crate_names_are_case_insensitive_in_the_index_path() {
    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let token = issue_token(&auth, "alice").await;
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$all"),
        auth,
    );
    let archive = crate_archive("Inflector", "0.11.4");
    let response = app
        .clone()
        .oneshot(publish_request(
            Some(&token),
            publish_body(&metadata("Inflector", "0.11.4"), &archive),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // `cargo` requests the lowercase path; the entry keeps the published case.
    let response = app
        .clone()
        .oneshot(
            Request::get("/cargo/index/in/fl/inflector")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let index = String::from_utf8(body_bytes(response.into_body()).await).unwrap();
    let line: Value = serde_json::from_str(index.lines().next().unwrap()).unwrap();
    assert_eq!(line["name"], "Inflector");

    for name in ["Inflector", "inflector", "INFLECTOR"] {
        let response = app
            .clone()
            .oneshot(
                Request::get(format!("/cargo/api/v1/crates/{name}/0.11.4/download"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_bytes(response.into_body()).await, archive);
    }
}

#[tokio::test]
async fn private_hosted_registry_advertises_auth_required_and_masks_anonymous_reads() {
    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let token = issue_token(&auth, "alice").await;
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$authenticated"),
        auth,
    );
    let response = app
        .clone()
        .oneshot(
            Request::get("/cargo/index/config.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let config: Value = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
    assert_eq!(config["auth-required"], true);

    let response = app
        .clone()
        .oneshot(publish_request(
            Some(&token),
            publish_body(&metadata("demo", "0.1.0"), &crate_archive("demo", "0.1.0")),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // The registry-level default masks the crate from anonymous callers.
    let response = app
        .clone()
        .oneshot(
            Request::get("/cargo/index/de/mo/demo")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = app
        .clone()
        .oneshot(
            Request::get("/cargo/api/v1/crates/demo/0.1.0/download")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // With the raw token `cargo` sends once `auth-required` is set, both serve.
    for path in ["/cargo/index/de/mo/demo", "/cargo/api/v1/crates/demo/0.1.0/download"] {
        let response = app
            .clone()
            .oneshot(
                Request::get(path)
                    .header(header::AUTHORIZATION, &token)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
    }
}

#[tokio::test]
async fn proxies_the_sparse_index_and_verified_downloads_through_an_upstream() {
    let mut upstream = mockito::Server::new_async().await;
    let archive = crate_archive("sample_crate", "1.0.0");
    let config_mock = upstream
        .mock("GET", "/config.json")
        .with_body(
            json!({ "dl": format!("{}/dl/{{crate}}/{{version}}", upstream.url()), "api": upstream.url() })
                .to_string(),
        )
        .expect(1)
        .create_async()
        .await;
    let index_line = json!({
        "name": "sample_crate",
        "vers": "1.0.0",
        "deps": [],
        "cksum": sha256_hex(&archive),
        "features": {},
        "yanked": false,
        "v": 1,
    });
    let index_mock = upstream
        .mock("GET", "/sa/mp/sample_crate")
        .with_body(format!("{index_line}\n"))
        .expect(1)
        .create_async()
        .await;
    let download_mock = upstream
        .mock("GET", "/dl/sample_crate/1.0.0")
        .with_body(archive.clone())
        .expect(1)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), &upstream.url(), "$all"),
        AuthState::in_memory(),
    );

    // The index file is proxied verbatim.
    let response = app
        .clone()
        .oneshot(
            Request::get("/cargo/index/sa/mp/sample_crate")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let index = String::from_utf8(body_bytes(response.into_body()).await).unwrap();
    assert_eq!(index.trim(), index_line.to_string());

    // The download is bound to the index checksum and cached.
    for _ in 0..2 {
        let response = app
            .clone()
            .oneshot(
                Request::get("/cargo/api/v1/crates/sample_crate/1.0.0/download")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_bytes(response.into_body()).await, archive);
    }
    config_mock.assert_async().await;
    index_mock.assert_async().await;
    download_mock.assert_async().await;
    let cache = tmp.path().join(".pnpr-cache");
    assert!(
        find_file(&cache, &blob_segment("sample-crate", "sample_crate-1.0.0.crate")).is_some(),
        "download is cached",
    );

    // An unknown crate is a definitive 404, and the cache holds nothing for it.
    let missing = upstream
        .mock("GET", "/no/pe/nope")
        .with_status(404)
        .create_async()
        .await;
    let response = app
        .oneshot(
            Request::get("/cargo/index/no/pe/nope")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    missing.assert_async().await;
}

/// A `cache: false` upstream spools each download through a verified temp
/// file, so the response carries its length and the cache holds nothing.
#[tokio::test]
async fn an_uncached_upstream_streams_verified_downloads_without_caching() {
    let mut upstream = mockito::Server::new_async().await;
    let archive = crate_archive("sample_crate", "1.0.0");
    upstream
        .mock("GET", "/config.json")
        .with_body(json!({ "dl": format!("{}/dl", upstream.url()) }).to_string())
        .create_async()
        .await;
    upstream
        .mock("GET", "/sa/mp/sample_crate")
        .with_body(format!(
            "{}\n",
            json!({
                "name": "sample_crate",
                "vers": "1.0.0",
                "deps": [],
                "cksum": sha256_hex(&archive),
                "features": {},
                "yanked": false,
                "v": 1,
            }),
        ))
        .create_async()
        .await;
    let download_mock = upstream
        .mock("GET", "/dl/sample_crate/1.0.0/download")
        .with_body(archive.clone())
        .expect(2)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let mut config = cargo_config(tmp.path().to_path_buf(), &upstream.url(), "$all");
    config.routing.upstreams.get_mut("cratesio").expect("`cratesio` upstream").caching.tarballs =
        false;
    let app = router_with_auth(config, AuthState::in_memory());

    for _ in 0..2 {
        let response = app
            .clone()
            .oneshot(
                Request::get("/cargo/api/v1/crates/sample_crate/1.0.0/download")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_LENGTH], archive.len().to_string());
        assert_eq!(body_bytes(response.into_body()).await, archive);
    }
    download_mock.assert_async().await;
    let cache = tmp.path().join(".pnpr-cache");
    assert!(
        find_file(&cache, &blob_segment("sample-crate", "sample_crate-1.0.0.crate")).is_none(),
        "a cache: false upstream persists no download",
    );
}

#[tokio::test]
async fn a_download_that_fails_the_index_checksum_is_never_cached() {
    let mut upstream = mockito::Server::new_async().await;
    let archive = crate_archive("serde", "1.0.0");
    upstream
        .mock("GET", "/config.json")
        .with_body(json!({ "dl": format!("{}/dl", upstream.url()) }).to_string())
        .create_async()
        .await;
    upstream
        .mock("GET", "/se/rd/serde")
        .with_body(format!(
            "{}\n",
            json!({
                "name": "serde",
                "vers": "1.0.0",
                "deps": [],
                "cksum": sha256_hex(b"something else"),
                "features": {},
                "yanked": false,
            }),
        ))
        .create_async()
        .await;
    // A `dl` template without markers gets `/{crate}/{version}/download` appended.
    upstream
        .mock("GET", "/dl/serde/1.0.0/download")
        .with_body(archive)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), &upstream.url(), "$all"),
        AuthState::in_memory(),
    );
    let response = app
        .oneshot(
            Request::get("/cargo/api/v1/crates/serde/1.0.0/download")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(axum::body::to_bytes(response.into_body(), usize::MAX).await.is_err());
    assert!(
        find_file(&tmp.path().join(".pnpr-cache"), &blob_segment("serde", "serde-1.0.0.crate"))
            .is_none(),
    );
}

#[tokio::test]
async fn cached_crates_follow_current_index_checksums_and_removals() {
    common::assert_cache_tracks_metadata(Ecosystem::Cargo).await;
}

#[tokio::test]
async fn upstream_sparse_index_rejects_invalid_utf8_before_serving_or_downloading() {
    let mut upstream = mockito::Server::new_async().await;
    let valid_index = json!({
        "name": "serde", "vers": "1.0.0", "cksum": "0".repeat(64),
        "deps": [], "features": {}, "extra": "X",
    })
    .to_string();
    let mut index = valid_index.as_bytes().to_vec();
    let invalid_byte = index
        .iter_mut()
        .find(|byte| **byte == b'X')
        .unwrap();
    *invalid_byte = 0xff;
    let index_mock = upstream
        .mock("GET", "/se/rd/serde")
        .with_body(index)
        .expect(2)
        .create_async()
        .await;
    let config_mock = upstream
        .mock("GET", "/config.json")
        .expect(0)
        .create_async()
        .await;
    let tmp = TempDir::new().unwrap();
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), &upstream.url(), "$all"),
        AuthState::in_memory(),
    );
    for path in ["/cargo/index/se/rd/serde", "/cargo/api/v1/crates/serde/1.0.0/download"] {
        let response = app
            .clone()
            .oneshot(
                Request::get(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    }
    index_mock.assert_async().await;
    index_mock.remove_async().await;
    let corrected = upstream
        .mock("GET", "/se/rd/serde")
        .with_body(valid_index.clone())
        .expect(1)
        .create_async()
        .await;
    let response = app
        .clone()
        .oneshot(
            Request::get("/cargo/index/se/rd/serde")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response.into_body()).await, valid_index.as_bytes());
    let cached_index = find_file(&tmp.path().join(".pnpr-cache"), "document.json").unwrap();
    tokio::fs::write(cached_index, [0xff]).await.unwrap();
    let response = app
        .oneshot(
            Request::get("/cargo/index/se/rd/serde")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    corrected.assert_async().await;
    config_mock.assert_async().await;
}

#[tokio::test]
async fn hosted_claims_cover_cargo_separator_aliases() {
    for (claim, published, aliases) in [
        ("demo-crate", "demo_crate", ["demo-crate", "demo_crate"]),
        ("Demo_Crate", "demo_crate", ["demo-crate", "demo_crate"]),
        ("_demo_crate", "_demo_crate", ["_demo_crate", "_demo-crate"]),
    ] {
        let tmp = TempDir::new().unwrap();
        let auth = AuthState::in_memory();
        let token = issue_token(&auth, "publisher").await;
        let mut upstream = mockito::Server::new_async().await;
        let upstream_requests = upstream
            .mock("GET", mockito::Matcher::Any)
            .expect(0)
            .create_async()
            .await;
        let yaml = format!(
            "
registries:
  crates:
    type: hosted
    ecosystem: cargo
    namespace: crates
    access: $all
    packages:
      {claim}: {{}}
  cratesio:
    type: upstream
    ecosystem: cargo
    url: {upstream_url}
    public: true
  main:
    type: router
    sources: [crates, cratesio]
defaultRegistry: main
",
            upstream_url = upstream.url(),
        );
        let config_path = tmp.path().join("pnpr.yaml");
        std::fs::write(&config_path, format!("storage: storage\n{yaml}")).unwrap();
        let config = pnpr_fixtures::load_seeded_config(
            &config_path,
            "127.0.0.1:4873".parse().unwrap(),
            None,
        );
        let app = router_with_auth(config, auth);
        for name in aliases {
            let response = app
                .clone()
                .oneshot(
                    Request::get(format!("/cargo/index/{}", pnpr_cargo::sparse_index_path(name)))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
        }
        let archive = crate_archive(published, "0.1.0");
        let response = app
            .clone()
            .oneshot(publish_request(
                Some(&token),
                publish_body(&metadata(published, "0.1.0"), &archive),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let other = aliases
            .into_iter()
            .find(|alias| *alias != published)
            .unwrap();
        let alternate_case = published.to_ascii_uppercase();
        for rejected in [other, alternate_case.as_str()] {
            let response = app
                .clone()
                .oneshot(publish_request(
                    Some(&token),
                    publish_body(&metadata(rejected, "0.2.0"), &crate_archive(rejected, "0.2.0")),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let error: Value =
                serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
            assert!(
                error["errors"][0]["detail"]
                    .as_str()
                    .unwrap()
                    .contains(published),
            );
        }
        for name in aliases {
            let response = app
                .clone()
                .oneshot(
                    Request::get(format!("/cargo/index/{}", pnpr_cargo::sparse_index_path(name)))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let index = String::from_utf8(body_bytes(response.into_body()).await).unwrap();
            assert_eq!(index.lines().count(), 1);
            let entry: Value = serde_json::from_str(index.lines().next().unwrap()).unwrap();
            assert_eq!(entry["name"], published);
            let response = app
                .clone()
                .oneshot(
                    Request::get(format!("/cargo/api/v1/crates/{name}/0.1.0/download"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(body_bytes(response.into_body()).await, archive);
        }
        for query in ["demo", aliases[0], aliases[1]] {
            let response = app
                .clone()
                .oneshot(
                    Request::get(format!("/cargo/api/v1/crates?q={query}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let result: Value =
                serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
            assert_eq!(result["meta"]["total"], 1);
            assert_eq!(result["crates"][0]["name"], published);
        }
        upstream_requests.assert_async().await;
    }
}

#[tokio::test]
async fn upstream_index_cache_keeps_separator_spellings_separate() {
    for names in [["demo_crate", "demo-crate"], ["demo-crate", "demo_crate"]] {
        let mut upstream = mockito::Server::new_async().await;
        let config_mock = upstream
            .mock("GET", "/config.json")
            .with_body(
                json!({"dl": format!("{}/dl/{{crate}}/{{version}}", upstream.url())}).to_string(),
            )
            .expect(1)
            .create_async()
            .await;
        let tmp = TempDir::new().unwrap();
        let app = router_with_auth(
            cargo_config(tmp.path().to_path_buf(), &upstream.url(), "$all"),
            AuthState::in_memory(),
        );
        let mut mocks = Vec::new();
        for name in names {
            let archive = crate_archive(name, "0.1.0");
            let entry = json!({"name": name, "vers": "0.1.0", "deps": [], "features": {}, "cksum": sha256_hex(&archive)});
            mocks.push(
                upstream
                    .mock("GET", format!("/de/mo/{name}").as_str())
                    .with_body(format!("{entry}\n"))
                    .expect(1)
                    .create_async()
                    .await,
            );
            mocks.push(
                upstream
                    .mock("GET", format!("/dl/{name}/0.1.0").as_str())
                    .with_body(archive)
                    .expect(1)
                    .create_async()
                    .await,
            );
        }
        for name in names.into_iter().cycle().take(4) {
            let response = app
                .clone()
                .oneshot(
                    Request::get(format!("/cargo/index/de/mo/{name}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let entry: Value =
                serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
            assert_eq!(entry["name"], name);
            let response = app
                .clone()
                .oneshot(
                    Request::get(format!("/cargo/api/v1/crates/{name}/0.1.0/download"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(body_bytes(response.into_body()).await, crate_archive(name, "0.1.0"));
        }
        for mock in mocks {
            mock.assert_async().await;
        }
        config_mock.assert_async().await;
    }
}

#[tokio::test]
async fn missing_upstream_separator_alias_does_not_replace_cached_index() {
    let present_case = ("demo_crate", StatusCode::OK);
    let absent_case = ("demo-crate", StatusCode::NOT_FOUND);
    for names in [[present_case, absent_case], [absent_case, present_case]] {
        let mut upstream = mockito::Server::new_async().await;
        let present = upstream
            .mock("GET", "/de/mo/demo_crate")
            .with_body("{\"name\":\"demo_crate\",\"vers\":\"0.1.0\"}\n")
            .expect(1)
            .create_async()
            .await;
        let absent = upstream
            .mock("GET", "/de/mo/demo-crate")
            .with_status(404)
            .expect(2)
            .create_async()
            .await;
        let tmp = TempDir::new().unwrap();
        let app = router_with_auth(
            cargo_config(tmp.path().to_path_buf(), &upstream.url(), "$all"),
            AuthState::in_memory(),
        );
        for (name, expected) in names.into_iter().cycle().take(4) {
            let response = app
                .clone()
                .oneshot(
                    Request::get(format!("/cargo/index/de/mo/{name}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), expected);
        }
        present.assert_async().await;
        absent.assert_async().await;
    }
}

#[tokio::test]
async fn a_401_on_a_private_cargo_registry_carries_the_login_url_challenge() {
    let tmp = TempDir::new().unwrap();
    let auth = AuthState::in_memory();
    let token = issue_token(&auth, "alice").await;
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$authenticated"),
        auth,
    );
    let archive = crate_archive("demo", "0.1.0");
    let response = app
        .clone()
        .oneshot(publish_request(Some(&token), publish_body(&metadata("demo", "0.1.0"), &archive)))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // The path-less base's challenge points at the default target's `me`.
    // An anonymous owner change is a 401 (anonymous reads are masked 404).
    let response = app
        .clone()
        .oneshot(
            Request::put("/cargo/api/v1/crates/demo/owners")
                .body(Body::from(r#"{"users":["alice"]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.headers()[header::WWW_AUTHENTICATE],
        r#"Cargo login_url="http://pnpr.test/cargo/me""#,
    );

    // A named registry's 401 names that registry's own base.
    let response = app
        .clone()
        .oneshot(
            Request::put("/cargo/~crates/api/v1/crates/demo/owners")
                .body(Body::from(r#"{"users":["alice"]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.headers()[header::WWW_AUTHENTICATE],
        r#"Cargo login_url="http://pnpr.test/cargo/~crates/me""#,
    );
}

#[tokio::test]
async fn a_401_on_a_public_cargo_registry_has_no_cargo_challenge() {
    let tmp = TempDir::new().unwrap();
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$all"),
        AuthState::in_memory(),
    );
    let archive = crate_archive("demo", "0.1.0");
    let body = publish_body(&metadata("demo", "0.1.0"), &archive);

    let response = app
        .clone()
        .oneshot(publish_request(None, body))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(
        response
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .is_none(),
    );
}

#[tokio::test]
async fn an_auth_layer_401_on_a_private_cargo_registry_still_carries_the_challenge() {
    let tmp = TempDir::new().unwrap();
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$authenticated"),
        AuthState::in_memory(),
    );
    let archive = crate_archive("demo", "0.1.0");
    let body = publish_body(&metadata("demo", "0.1.0"), &archive);

    // A malformed workload token is rejected by the authentication layer
    // before any handler runs; the challenge must still be attached.
    let response = app
        .clone()
        .oneshot(publish_request(Some("pnpr_workload_not-a-jwt"), body))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.headers()[header::WWW_AUTHENTICATE],
        r#"Cargo login_url="http://pnpr.test/cargo/me""#,
    );
}

#[tokio::test]
async fn a_percent_encoded_registry_name_is_decoded_for_the_challenge() {
    let tmp = TempDir::new().unwrap();
    let app = router_with_auth(
        cargo_config(tmp.path().to_path_buf(), "http://upstream.invalid/", "$authenticated"),
        AuthState::in_memory(),
    );
    let archive = crate_archive("demo", "0.1.0");
    let body = publish_body(&metadata("demo", "0.1.0"), &archive);

    let response = app
        .clone()
        .oneshot(
            Request::put("/cargo/~%63rates/api/v1/crates/new")
                .header(header::AUTHORIZATION, "pnpr_workload_not-a-jwt")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.headers()[header::WWW_AUTHENTICATE],
        r#"Cargo login_url="http://pnpr.test/cargo/~crates/me""#,
    );
}
