use super::{
    access_rule,
    await_no_tgz,
    blocking_packument_mock,
    body_bytes,
    body_json,
    config_for,
    enable_osv,
    foo_packument,
    mock_packument_for_tarball,
    osv_database,
    public_cache_blob,
    public_cache_blobs,
    sha512_integrity,
    upstream_endpoint_config,
};
use crate::tokens::issue_token;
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
    PackageRules,
    router,
    router_with_auth,
};
use serde_json::{
    Value,
    json,
};
use std::time::{
    Duration,
    SystemTime,
};
use tempfile::TempDir;
use tower::ServiceExt;

/// The per-package ACL applies to the path-less `dist-tags` reader even when the
/// package routes to an upstream: an unauthorized caller is denied before the
/// upstream is ever queried, so a restricted package's tags don't leak.
#[tokio::test]
async fn upstream_dist_tags_enforce_package_access() {
    let mut upstream = mockito::Server::new_async().await;
    let mock = upstream
        .mock("GET", "/restricted")
        .with_body(
            json!({
                "name": "restricted",
                "dist-tags": { "latest": "1.0.0" },
                "versions": { "1.0.0": { "name": "restricted", "version": "1.0.0" } },
            })
            .to_string(),
        )
        // The ACL must short-circuit the read before any upstream fetch.
        .expect(0)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    // The gate lives on the upstream registry's own `packages:` rules: an
    // access-restricted name can't be read even through a public upstream.
    config.routing.upstreams.get_mut("npmjs").expect("default `npmjs` upstream").rules =
        PackageRules::new(vec![access_rule("restricted", "$authenticated")], None);
    let app = router(config);

    let response = app
        .oneshot(
            Request::get("/npm/-/package/restricted/dist-tags")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    mock.assert_async().await;
}

#[tokio::test]
async fn upstream_auth_and_custom_headers_are_forwarded_upstream() {
    let mut upstream = mockito::Server::new_async().await;
    // The mock only matches when both headers are present, so a passing
    // request proves the resolved per-upstream headers reached upstream.
    let mock = upstream
        .mock("GET", "/foo")
        .match_header("authorization", "Bearer secret-token")
        .match_header("x-org", "acme")
        .with_status(200)
        .with_body(json!({ "name": "foo", "versions": {} }).to_string())
        .expect(1)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    let upstream = config.routing.upstreams.get_mut("npmjs").expect("default `npmjs` upstream");
    upstream.headers.insert("authorization", "Bearer secret-token".parse().unwrap());
    upstream.headers.insert("x-org", "acme".parse().unwrap());
    // A credentialed upstream must be access-gated (server construction
    // enforces it), so the read authenticates as an admitted caller.
    upstream.set_access(AccessList::from_tokens(["$authenticated"]));
    let auth = crate::tokens::seeded_auth(&config, &[("alice", "password"), ("bob", "password")]);
    let token = issue_token(&auth, "alice").await;
    let app = router_with_auth(config, auth);

    let response = app
        .oneshot(
            Request::get("/npm/foo")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    mock.assert_async().await;
}

#[tokio::test]
async fn tarball_is_proxied_and_cached() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = b"fake-tarball-bytes";
    let packument_mock = mock_packument_for_tarball(&mut upstream, "foo", "1.0.0", bytes).await;
    let mock = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_status(200)
        .with_header("content-type", "application/octet-stream")
        .with_body(bytes)
        .expect(1)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let app = router(config_for(&upstream.url(), storage.clone()));

    let first = app
        .clone()
        .oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(body_bytes(first.into_body()).await, bytes);

    // A fresh instance over the same storage and origin serves the cached
    // copy; the `expect(1)` mocks prove the upstream is never asked twice.
    let second = router(config_for(&upstream.url(), storage))
        .oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(body_bytes(second.into_body()).await, bytes);

    packument_mock.assert_async().await;
    mock.assert_async().await;
}

#[tokio::test]
async fn upstream_endpoint_serves_packument_with_endpoint_rewritten_tarballs() {
    let mut upstream = mockito::Server::new_async().await;
    let packument = json!({
        "name": "foo",
        "dist-tags": { "latest": "1.0.0" },
        "versions": { "1.0.0": { "name": "foo", "version": "1.0.0", "dist": {
            "tarball": format!("{}/foo/-/foo-1.0.0.tgz", upstream.url()),
            "integrity": "sha512-deadbeef",
        } } },
    });
    let mock = upstream
        .mock("GET", "/foo")
        .with_status(200)
        .with_body(packument.to_string())
        .expect(1)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let config = upstream_endpoint_config(&upstream.url(), tmp.path().to_path_buf(), "alice");
    let auth = crate::tokens::seeded_auth(&config, &[("alice", "password"), ("bob", "password")]);
    let token = issue_token(&auth, "alice").await;
    let app = router_with_auth(config, auth);

    let response = app
        .oneshot(
            Request::get("/npm/~npmjs/foo")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    // Private content must not be cached or replayed by an intermediary.
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .unwrap(),
        "private, no-store",
    );
    assert_eq!(
        response
            .headers()
            .get(header::VARY)
            .unwrap(),
        "Accept, Authorization",
    );
    let body: Value = serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
    // `dist.tarball` is rewritten back onto the same `/~npmjs/` endpoint, so the
    // URL is canonical for the client's configured registry (integrity-only).
    assert_eq!(
        body["versions"]["1.0.0"]["dist"]["tarball"],
        "http://example.test/npm/~npmjs/foo@1.0.0",
    );
    mock.assert_async().await;
}

#[tokio::test]
async fn upstream_endpoint_rejects_unauthorized_caller() {
    let tmp = TempDir::new().unwrap();
    let config = upstream_endpoint_config("http://127.0.0.1:1", tmp.path().to_path_buf(), "alice");
    let app = router(config);
    // No grant lets an anonymous caller read through the upstream, and the
    // request fails closed before any upstream fetch.
    let response = app
        .oneshot(
            Request::get("/npm/~npmjs/foo")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn upstream_endpoint_tarball_is_verified_and_cached_per_upstream() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = b"private-upstream-tarball";
    let packument = json!({
        "name": "foo",
        "dist-tags": { "latest": "1.0.0" },
        "versions": { "1.0.0": { "name": "foo", "version": "1.0.0", "dist": {
            "tarball": format!("{}/foo/-/foo-1.0.0.tgz", upstream.url()),
            "integrity": sha512_integrity(bytes),
        } } },
    });
    // The packument and verified tarball are cached in the upstream's private
    // namespace, so two tarball requests hit the upstream exactly once each,
    // the second is served from the private cache, never re-fetched.
    let packument_mock = upstream
        .mock("GET", "/foo")
        .with_status(200)
        .with_body(packument.to_string())
        .expect(1)
        .create_async()
        .await;
    let tarball_mock = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_status(200)
        .with_header("content-type", "application/octet-stream")
        .with_body(bytes)
        .expect(1)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let config = upstream_endpoint_config(&upstream.url(), tmp.path().to_path_buf(), "alice");
    let auth = crate::tokens::seeded_auth(&config, &[("alice", "password"), ("bob", "password")]);
    let token = issue_token(&auth, "alice").await;
    let app = router_with_auth(config, auth);

    for _ in 0..2 {
        let response = app
            .clone()
            .oneshot(
                Request::get("/npm/~npmjs/foo/-/foo-1.0.0.tgz")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_bytes(response.into_body()).await, bytes);
    }

    packument_mock.assert_async().await;
    tarball_mock.assert_async().await;
}

#[tokio::test]
async fn upstream_cache_does_not_leak_to_the_public_path() {
    // The public `**` route proxies through the default `npmjs` upstream to the
    // public upstream; a separate access-bearing `corp` upstream serves a
    // *different* upstream at `/~corp/`. After the private `/~corp/foo` tarball
    // is cached, the public `/foo` request must still serve the public bytes,
    // proving the private upstream's cache is namespaced, not shared.
    let mut public_upstream = mockito::Server::new_async().await;
    let mut private_upstream = mockito::Server::new_async().await;
    let public_bytes = b"public-foo-tarball";
    let private_bytes = b"private-corp-foo-tarball";

    for (server, body) in
        [(&mut public_upstream, &public_bytes[..]), (&mut private_upstream, &private_bytes[..])]
    {
        let packument = json!({
            "name": "foo",
            "dist-tags": { "latest": "1.0.0" },
            "versions": { "1.0.0": { "name": "foo", "version": "1.0.0", "dist": {
                "tarball": format!("{}/foo/-/foo-1.0.0.tgz", server.url()),
                "integrity": sha512_integrity(body),
            } } },
        });
        server
            .mock("GET", "/foo")
            .with_body(packument.to_string())
            .create_async()
            .await;
        server
            .mock("GET", "/foo/-/foo-1.0.0.tgz")
            .with_header("content-type", "application/octet-stream")
            .with_body(body)
            .create_async()
            .await;
    }

    let tmp = TempDir::new().unwrap();
    let mut config = config_for(&public_upstream.url(), tmp.path().to_path_buf());
    let mut corp = config.routing.upstreams
        .get("npmjs")
        .expect("default `npmjs` upstream")
        .clone();
    corp.url = private_upstream.url();
    corp.set_access(AccessList::from_tokens(["alice"]));
    config.routing.upstreams.insert("corp".to_string(), corp);
    let auth = crate::tokens::seeded_auth(&config, &[("alice", "password"), ("bob", "password")]);
    let token = issue_token(&auth, "alice").await;
    let app = router_with_auth(config, auth);

    // Prime the private cache via the `/~corp/` endpoint.
    let private = app
        .clone()
        .oneshot(
            Request::get("/npm/~corp/foo/-/foo-1.0.0.tgz")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(private.status(), StatusCode::OK);
    assert_eq!(body_bytes(private.into_body()).await, private_bytes);

    // The public path must serve the public upstream's bytes, never the
    // private upstream's cached copy.
    let public = app
        .oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(public.status(), StatusCode::OK);
    assert_eq!(body_bytes(public.into_body()).await, public_bytes);
}

/// Repointing a registry's `url:` must abandon the previous origin's cache: the
/// namespace is keyed by the origin, so a warm entry fetched from the old
/// upstream (packument or tarball, including via the cache-first tarball
/// path) can never answer for the new one under the same registry name.
#[tokio::test]
async fn repointing_an_upstream_url_abandons_the_old_origins_cache() {
    let mut old_origin = mockito::Server::new_async().await;
    let mut new_origin = mockito::Server::new_async().await;
    let old_bytes = b"old-origin-foo-tarball";
    let new_bytes = b"new-origin-foo-tarball";

    for (server, body) in [(&mut old_origin, &old_bytes[..]), (&mut new_origin, &new_bytes[..])] {
        let packument = json!({
            "name": "foo",
            "dist-tags": { "latest": "1.0.0" },
            "versions": { "1.0.0": { "name": "foo", "version": "1.0.0", "dist": {
                "tarball": format!("{}/foo/-/foo-1.0.0.tgz", server.url()),
                "integrity": sha512_integrity(body),
            } } },
        });
        server
            .mock("GET", "/foo")
            .with_body(packument.to_string())
            .create_async()
            .await;
        server
            .mock("GET", "/foo/-/foo-1.0.0.tgz")
            .with_header("content-type", "application/octet-stream")
            .with_body(body)
            .create_async()
            .await;
    }

    // Prime the cache from the old origin.
    let tmp = TempDir::new().unwrap();
    let app = router(config_for(&old_origin.url(), tmp.path().to_path_buf()));
    let primed = app
        .oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(primed.status(), StatusCode::OK);
    assert_eq!(body_bytes(primed.into_body()).await, old_bytes);

    // Same storage, same registry name, new `url:`, the fresh entries must come
    // from the new origin, not the still-fresh cache of the old one.
    let app = router(config_for(&new_origin.url(), tmp.path().to_path_buf()));
    let repointed = app
        .oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(repointed.status(), StatusCode::OK);
    assert_eq!(body_bytes(repointed.into_body()).await, new_bytes);
}

#[tokio::test]
async fn upstream_endpoint_cache_false_streams_without_caching() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = b"uncached-private-upstream-tarball";
    let packument = json!({
        "name": "foo",
        "dist-tags": { "latest": "1.0.0" },
        "versions": { "1.0.0": { "name": "foo", "version": "1.0.0", "dist": {
            "tarball": format!("{}/foo/-/foo-1.0.0.tgz", upstream.url()),
            "integrity": sha512_integrity(bytes),
        } } },
    });
    // A `cache: false` upstream endpoint persists nothing, so each request
    // re-fetches the packument and tarball, the mocks are hit twice.
    let packument_mock = upstream
        .mock("GET", "/foo")
        .with_body(packument.to_string())
        .expect(2)
        .create_async()
        .await;
    let tarball_mock = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_header("content-type", "application/octet-stream")
        .with_body(bytes)
        .expect(2)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let mut config = upstream_endpoint_config(&upstream.url(), tmp.path().to_path_buf(), "alice");
    config.routing.upstreams.get_mut("npmjs").expect("default `npmjs` upstream").caching.tarballs =
        false;
    let auth = crate::tokens::seeded_auth(&config, &[("alice", "password"), ("bob", "password")]);
    let token = issue_token(&auth, "alice").await;
    let app = router_with_auth(config, auth);

    for _ in 0..2 {
        let response = app
            .clone()
            .oneshot(
                Request::get("/npm/~npmjs/foo/-/foo-1.0.0.tgz")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_bytes(response.into_body()).await, bytes);
    }

    packument_mock.assert_async().await;
    tarball_mock.assert_async().await;
}

#[tokio::test]
async fn osv_refuses_vulnerable_tarball_before_upstream_fetch() {
    let mut upstream = mockito::Server::new_async().await;
    let mock = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_status(200)
        .with_body("vulnerable tarball")
        .expect(0)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let osv = osv_database("foo", &["1.0.0"]);
    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    config.features.resolver.enabled = false;
    enable_osv(&mut config, osv.path());
    let app = router(config);

    let response = app
        .oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = String::from_utf8(body_bytes(response.into_body()).await).unwrap();
    assert!(body.contains("GHSA-registry"), "{body}");

    mock.assert_async().await;
}

#[tokio::test]
async fn osv_tarball_screening_preserves_access_gate() {
    let mut upstream = mockito::Server::new_async().await;
    let mock = upstream
        .mock("GET", "/@pnpm.e2e/needs-auth/-/needs-auth-1.0.0.tgz")
        .with_status(200)
        .with_body("private vulnerable tarball")
        .expect(0)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let osv = osv_database("@pnpm.e2e/needs-auth", &["1.0.0"]);
    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    config.features.resolver.enabled = false;
    enable_osv(&mut config, osv.path());
    let app = router(config);

    let response = app
        .oneshot(
            Request::get("/npm/@pnpm.e2e/needs-auth/-/needs-auth-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    mock.assert_async().await;
}

#[tokio::test]
async fn osv_refuses_vulnerable_tarball_from_cache() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = b"cached vulnerable tarball";
    let packument_mock = mock_packument_for_tarball(&mut upstream, "foo", "1.0.0", bytes).await;
    let mock = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_status(200)
        .with_body(bytes)
        .expect(1)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let cache_dir = tmp.path().to_path_buf();
    let warming_app = router(config_for(&upstream.url(), cache_dir.clone()));

    let warmed = warming_app
        .oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(warmed.status(), StatusCode::OK);
    assert_eq!(body_bytes(warmed.into_body()).await, bytes);

    let osv = osv_database("foo", &["1.0.0"]);
    let mut config = config_for(&upstream.url(), cache_dir);
    config.features.resolver.enabled = false;
    enable_osv(&mut config, osv.path());
    let screened_app = router(config);

    let response = screened_app
        .oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    packument_mock.assert_async().await;
    mock.assert_async().await;
}

#[tokio::test]
async fn osv_refuses_vulnerable_cached_tarball_under_noncanonical_name() {
    // A cache hit must still be OSV-screened on the tarball's *resolved*
    // version, not just the filename-carried one. Here version 1.0.0 declares
    // a non-canonical tarball basename `foo-0.0.1.tgz`, so the request filename
    // resolves to 1.0.0, and a cached tarball for a now-blocked 1.0.0 must not
    // slip past on the filename's unblocked "0.0.1".
    let mut upstream = mockito::Server::new_async().await;
    let bytes = b"cached vulnerable tarball";
    let packument = json!({
        "name": "foo",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "foo",
                "version": "1.0.0",
                "dist": {
                    "tarball": format!("{}/foo/-/foo-0.0.1.tgz", upstream.url()),
                    "integrity": sha512_integrity(bytes),
                },
            },
        },
    });
    let packument_mock = upstream
        .mock("GET", "/foo")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(packument.to_string())
        .expect(1)
        .create_async()
        .await;
    let tarball_mock = upstream
        .mock("GET", "/foo/-/foo-0.0.1.tgz")
        .with_status(200)
        .with_body(bytes)
        .expect(1)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let cache_dir = tmp.path().to_path_buf();
    let warming_app = router(config_for(&upstream.url(), cache_dir.clone()));
    let warmed = warming_app
        .oneshot(
            Request::get("/npm/foo/-/foo-0.0.1.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(warmed.status(), StatusCode::OK);
    assert_eq!(body_bytes(warmed.into_body()).await, bytes);

    // The warm-up must have written the tarball to the proxy cache, so the
    // screened request below genuinely exercises the cache-hit path rather than
    // silently falling back to a miss that would be refused anyway.
    let cached_tarball = public_cache_blob(&cache_dir, "foo", "foo-0.0.1.tgz");
    assert!(
        cached_tarball.is_file(),
        "warm-up must populate the proxy cache at {cached_tarball:?}",
    );

    // Block the resolved version 1.0.0; the filename carries the unblocked
    // 0.0.1, so only a resolved-version screen on the cache hit can refuse.
    let osv = osv_database("foo", &["1.0.0"]);
    let mut config = config_for(&upstream.url(), cache_dir);
    config.features.resolver.enabled = false;
    enable_osv(&mut config, osv.path());
    for immutable in [false, true] {
        config.routing.upstreams.get_mut("npmjs").unwrap().caching.immutable_tarballs = immutable;
        let response = router(config.clone())
            .oneshot(
                Request::get("/npm/foo/-/foo-0.0.1.tgz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    packument_mock.assert_async().await;
    tarball_mock.assert_async().await;
}

#[tokio::test]
async fn upstream_404_is_propagated() {
    let mut upstream = mockito::Server::new_async().await;
    let _mock = upstream
        .mock("GET", "/missing")
        .with_status(404)
        .with_body("Not Found")
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let app = router(config_for(&upstream.url(), tmp.path().to_path_buf()));

    let response = app
        .oneshot(
            Request::get("/npm/missing")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn upstream_5xx_maps_to_bad_gateway() {
    let mut upstream = mockito::Server::new_async().await;
    let _mock = upstream
        .mock("GET", "/broken")
        .with_status(500)
        .with_body("kaboom")
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let app = router(config_for(&upstream.url(), tmp.path().to_path_buf()));

    let response = app
        .oneshot(
            Request::get("/npm/broken")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn unreachable_upstream_maps_to_service_unavailable() {
    // Port 0 is never a listening port, so connecting to it is refused
    // outright, exercising the `is_connect()` branch of the status
    // mapping without depending on DNS. Probing for a free ephemeral
    // port instead would race: the suite's mockito servers bind ephemeral
    // ports throughout the run and can claim the probed one before the
    // request goes out, turning the refusal into a success.
    let dead_upstream = "http://127.0.0.1:0".to_string();

    let tmp = TempDir::new().unwrap();
    let app = router(config_for(&dead_upstream, tmp.path().to_path_buf()));

    let response = app
        .oneshot(
            Request::get("/npm/foo")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn tarball_filename_for_other_package_is_rejected() {
    // A non-canonical filename is admitted only when the package's own
    // packument declares that basename in some version's `dist.tarball` (the
    // preserved-upstream-basename case). `foo`'s packument declares only
    // `foo-1.0.0.tgz`, so another package's filename is a definitive 404,
    // never fetched, never cached under `foo`.
    let mut upstream = mockito::Server::new_async().await;
    upstream
        .mock("GET", "/foo")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(foo_packument(&upstream.url()).to_string())
        .create_async()
        .await;
    let tmp = TempDir::new().unwrap();
    let app = router(config_for(&upstream.url(), tmp.path().to_path_buf()));

    let response = app
        .clone()
        .oneshot(
            Request::get("/npm/foo/-/bar-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // A filename that is not even a safe path segment stays an early 400,
    // before any packument or tarball I/O.
    let unsafe_name = app
        .oneshot(
            Request::get("/npm/foo/-/..%5Cescape.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unsafe_name.status(), StatusCode::BAD_REQUEST);
}

/// An upstream may host a version under a basename that doesn't follow the
/// canonical `<name>-<version>.tgz` shape (e.g. esprima-fb's zero-padded
/// `3001.0001.0000-dev-harmony-fb`). The rewrite preserves that basename in
/// the served packument, so the serve path must accept it back and bind it
/// to the declaring version's integrity; otherwise the version is
/// un-fetchable through the very URL this server advertised.
#[tokio::test]
async fn non_canonical_upstream_tarball_basename_is_served() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = b"exotic-basename-tarball";
    let exotic = "legacy_foo_build.tgz";
    let packument = json!({
        "name": "foo",
        "dist-tags": { "latest": "3001.1.0-exotic" },
        "versions": { "3001.1.0-exotic": {
            "name": "foo",
            "version": "3001.1.0-exotic",
            "dist": {
                "tarball": format!("{}/foo/-/{exotic}", upstream.url()),
                "integrity": sha512_integrity(bytes),
            },
        } },
    });
    upstream
        .mock("GET", "/foo")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(packument.to_string())
        .create_async()
        .await;
    let tarball_mock = upstream
        .mock("GET", format!("/foo/-/{exotic}").as_str())
        .with_status(200)
        .with_body(bytes)
        .expect(1)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let app = router(config_for(&upstream.url(), tmp.path().to_path_buf()));

    // The served packument advertises the `<name>@<version>` route on this server.
    let served = app
        .clone()
        .oneshot(
            Request::get("/npm/foo")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let doc = body_json(served.into_body()).await;
    let advertised = doc["versions"]["3001.1.0-exotic"]["dist"]["tarball"].as_str().unwrap();
    assert!(advertised.ends_with("/npm/foo@3001.1.0-exotic"), "got {advertised}");

    // Fetching `<name>@<version>` or `/-/<exotic>` resolves the upstream
    // packument's declared filename and serves the verified bytes.
    let version_response = app
        .clone()
        .oneshot(
            Request::get("/npm/foo@3001.1.0-exotic")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(version_response.status(), StatusCode::OK);
    assert_eq!(body_bytes(version_response.into_body()).await, bytes);

    let response = app
        .oneshot(
            Request::get(format!("/npm/foo/-/{exotic}").as_str())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response.into_body()).await, bytes);
    tarball_mock.assert_async().await;
}

#[tokio::test]
async fn scoped_tarball_is_proxied() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = b"scoped-tarball-bytes";
    let _packument_mock =
        mock_packument_for_tarball(&mut upstream, "@types/node", "20.0.0", bytes).await;
    let mock = upstream
        .mock("GET", "/@types/node/-/node-20.0.0.tgz")
        .with_status(200)
        .with_body(bytes)
        .expect(1)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let app = router(config_for(&upstream.url(), tmp.path().to_path_buf()));

    let response = app
        .oneshot(
            Request::get("/npm/@types/node/-/node-20.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response.into_body()).await, bytes);
    mock.assert_async().await;
}

#[tokio::test]
async fn scoped_tarball_filename_is_canonicalized_before_fetch_and_cache() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = b"scoped-tarball-full-name";
    let packument_mock =
        mock_packument_for_tarball(&mut upstream, "@types/node", "20.0.0", bytes).await;
    let mock = upstream
        .mock("GET", "/@types/node/-/node-20.0.0.tgz")
        .with_status(200)
        .with_body(bytes)
        .expect(1)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let app = router(config_for(&upstream.url(), storage.clone()));

    let noncanonical = app
        .clone()
        .oneshot(
            Request::get("/npm/@types/node/-/%40types%2Fnode-20.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(noncanonical.status(), StatusCode::OK);
    assert_eq!(body_bytes(noncanonical.into_body()).await, bytes);

    let canonical = app
        .oneshot(
            Request::get("/npm/@types/node/-/node-20.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(canonical.status(), StatusCode::OK);
    assert_eq!(body_bytes(canonical.into_body()).await, bytes);
    assert!(public_cache_blob(&storage, "@types/node", "node-20.0.0.tgz").exists());
    assert!(!public_cache_blobs(&storage, "@types/node").join("@types").exists());
    packument_mock.assert_async().await;
    mock.assert_async().await;
}

#[tokio::test]
async fn upstream_pnpr_version_route_tarball_is_proxied() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = b"chained-pnpr-tarball";
    let packument = json!({
        "name": "@scope/foo",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "@scope/foo",
                "version": "1.0.0",
                "dist": {
                    "tarball": format!("{}/@scope/foo@1.0.0", upstream.url()),
                    "integrity": sha512_integrity(bytes),
                },
            },
        },
    });
    let packument_mock = upstream
        .mock("GET", "/@scope%2Ffoo")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(packument.to_string())
        .expect(1)
        .create_async()
        .await;
    let tarball_mock = upstream
        .mock("GET", "/@scope/foo@1.0.0")
        .with_status(200)
        .with_body(bytes)
        .expect(1)
        .create_async()
        .await;

    let tmp = TempDir::new().unwrap();
    let app = router(config_for(&upstream.url(), tmp.path().to_path_buf()));

    let served = app
        .clone()
        .oneshot(
            Request::get("/npm/@scope/foo")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let doc = body_json(served.into_body()).await;
    assert_eq!(
        doc["versions"]["1.0.0"]["dist"]["tarball"],
        "http://example.test/npm/@scope/foo@1.0.0",
    );

    let response = app
        .clone()
        .oneshot(
            Request::get("/npm/@scope/foo@1.0.0")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response.into_body()).await, bytes);

    let filename_response = app
        .oneshot(
            Request::get("/npm/@scope/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(filename_response.status(), StatusCode::OK);
    assert_eq!(body_bytes(filename_response.into_body()).await, bytes);

    packument_mock.assert_async().await;
    tarball_mock.assert_async().await;
}

/// `maxTarballSize` caps a tarball fetched from an upstream: one that
/// declares more is refused before any of it is streamed, and the same tarball
/// is served once the cap is raised past it. The response carries no reason,
/// like every upstream failure; the cap is what tells the two runs apart.
#[tokio::test]
async fn upstream_tarball_over_max_tarball_size_is_refused_until_the_cap_is_raised() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = vec![0xAB_u8; 8 * 1024];
    let _packument_mock = mock_packument_for_tarball(&mut upstream, "big", "1.0.0", &bytes).await;
    let tarball_mock = upstream
        .mock("GET", "/big/-/big-1.0.0.tgz")
        .with_status(200)
        .with_header("content-type", "application/octet-stream")
        .with_body(&bytes)
        .expect(2)
        .create_async()
        .await;
    let tmp = TempDir::new().unwrap();
    let request = || {
        Request::get("/npm/big/-/big-1.0.0.tgz")
            .body(Body::empty())
            .unwrap()
    };

    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    config.http.max_tarball_bytes = 4 * 1024;
    let refused = router(config)
        .oneshot(request())
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::BAD_GATEWAY);
    assert!(!public_cache_blob(tmp.path(), "big", "big-1.0.0.tgz").exists(), "nothing is cached");

    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    config.http.max_tarball_bytes = 16 * 1024;
    let served = router(config)
        .oneshot(request())
        .await
        .unwrap();
    assert_eq!(served.status(), StatusCode::OK);
    assert_eq!(body_bytes(served.into_body()).await, bytes);
    tarball_mock.assert_async().await;
}

/// A cached upstream that declares no size is already streaming to the client
/// when the tarball crosses `maxTarballSize`, so the cap can only cut the body
/// off: the status is 200, reading the body fails, and nothing is cached.
#[tokio::test]
async fn cached_upstream_tarball_of_undeclared_size_is_cut_off_at_max_tarball_size() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = vec![0xAB_u8; 8 * 1024];
    let _packument_mock = mock_packument_for_tarball(&mut upstream, "big", "1.0.0", &bytes).await;
    let chunked = bytes.clone();
    let tarball_mock = upstream
        .mock("GET", "/big/-/big-1.0.0.tgz")
        .with_status(200)
        .with_header("content-type", "application/octet-stream")
        .with_chunked_body(move |writer| writer.write_all(&chunked))
        .expect(1)
        .create_async()
        .await;
    let tmp = TempDir::new().unwrap();
    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    config.http.max_tarball_bytes = 4 * 1024;

    let response = router(config)
        .oneshot(
            Request::get("/npm/big/-/big-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        axum::body::to_bytes(response.into_body(), usize::MAX).await.is_err(),
        "crossing the cap mid-stream must surface as a body error",
    );
    tarball_mock.assert_async().await;
    assert!(
        await_no_tgz(&public_cache_blobs(tmp.path(), "big"), Duration::from_secs(1)).await,
        "the cut-off tarball is never cached",
    );
}

/// A `cache: false` upstream spools the tarball to a temporary file before it
/// is served, so the same cap applies there.
#[tokio::test]
async fn uncached_upstream_tarball_over_max_tarball_size_is_refused() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = vec![0xCD_u8; 8 * 1024];
    let _packument_mock = mock_packument_for_tarball(&mut upstream, "big", "1.0.0", &bytes).await;
    let _mock = upstream
        .mock("GET", "/big/-/big-1.0.0.tgz")
        .with_status(200)
        .with_header("content-type", "application/octet-stream")
        .with_body(&bytes)
        .create_async()
        .await;
    let tmp = TempDir::new().unwrap();
    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    config.routing.upstreams.get_mut("npmjs").expect("default `npmjs` upstream").caching.tarballs =
        false;
    config.http.max_tarball_bytes = 4 * 1024;

    let refused = router(config)
        .oneshot(
            Request::get("/npm/big/-/big-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::BAD_GATEWAY);
}

/// An expired packument must not hold up a cached tarball: the bytes are
/// served while the background revalidation is still blocked upstream, which
/// fetches the packument once and never re-fetches the tarball.
#[tokio::test]
async fn cached_tarball_is_served_before_expired_metadata_revalidates() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = b"foo tarball";
    let packument = foo_packument(&upstream.url()).to_string();
    let metadata = upstream
        .mock("GET", "/foo")
        .with_header("content-type", "application/json")
        .with_body(&packument)
        .expect(1)
        .create_async()
        .await;
    let archive = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_status(200)
        .with_header("content-type", "application/octet-stream")
        .with_body(bytes)
        .expect(1)
        .create_async()
        .await;
    let tmp = TempDir::new().unwrap();
    let mut config = config_for(&upstream.url(), tmp.path().to_path_buf());
    let warm = router(config.clone());
    assert_eq!(
        warm.clone()
            .oneshot(
                Request::get("/npm/foo")
                    .body(Body::empty())
                    .unwrap()
            )
            .await
            .unwrap()
            .status(),
        StatusCode::OK,
    );
    let response = warm
        .oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response.into_body()).await, bytes);
    metadata.assert_async().await;
    archive.assert_async().await;
    metadata.remove_async().await;
    archive.remove_async().await;

    let (mut started, release, revalidated) =
        blocking_packument_mock(&mut upstream, "/foo", packument.into_bytes()).await;
    let no_archive = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .expect(0)
        .create_async()
        .await;
    config.routing.upstreams.get_mut("npmjs").unwrap().caching.packument_ttl = Some(Duration::ZERO);
    let app = router(config);

    let response = tokio::time::timeout(
        Duration::from_secs(5),
        app.clone()
            .oneshot(
                Request::get("/npm/foo/-/foo-1.0.0.tgz")
                    .body(Body::empty())
                    .unwrap(),
            ),
    )
    .await
    .expect("the cached tarball arrives while upstream metadata is still blocked")
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response.into_body()).await, bytes);
    tokio::time::timeout(Duration::from_secs(10), started.recv()).await
        .expect("background metadata revalidation starts")
        .unwrap();
    release.send(()).unwrap();
    revalidated.assert_async().await;
    no_archive.assert_async().await;
}

#[tokio::test]
async fn a_background_refresh_that_removes_the_version_evicts_the_cached_tarball() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = b"foo tarball";
    let metadata = upstream
        .mock("GET", "/foo")
        .with_header("content-type", "application/json")
        .with_body(foo_packument(&upstream.url()).to_string())
        .expect(1)
        .create_async()
        .await;
    let archive = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_body(bytes)
        .expect(1)
        .create_async()
        .await;
    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let mut config = config_for(&upstream.url(), storage.clone());
    let warm = router(config.clone());
    let response = warm
        .oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response.into_body()).await, bytes);
    metadata.assert_async().await;
    archive.assert_async().await;
    metadata.remove_async().await;
    archive.remove_async().await;

    let removed = upstream
        .mock("GET", "/foo")
        .with_header("content-type", "application/json")
        .with_body(json!({"name": "foo", "versions": {}}).to_string())
        .expect_at_least(1)
        .create_async()
        .await;
    let no_archive = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .expect(0)
        .create_async()
        .await;
    config.routing.upstreams.get_mut("npmjs").unwrap().caching.packument_ttl = Some(Duration::ZERO);
    let app = router(config);

    let response = tokio::time::timeout(
        Duration::from_secs(5),
        app.clone()
            .oneshot(
                Request::get("/npm/foo/-/foo-1.0.0.tgz")
                    .body(Body::empty())
                    .unwrap(),
            ),
    )
    .await
    .expect("the cached tarball arrives before revalidation")
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response.into_body()).await, bytes);
    tokio::time::timeout(Duration::from_secs(10), async {
        while !removed.matched_async().await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("background revalidation fetches the packument");
    removed.assert_async().await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while public_cache_blob(&storage, "foo", "foo-1.0.0.tgz").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the removed version's cached tarball is evicted");
    let response = app
        .oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    no_archive.assert_async().await;
}

/// An authoritative upstream refusal during background revalidation must purge
/// the cached package, so later downloads cannot keep serving stale bytes.
#[tokio::test]
async fn a_denied_background_refresh_purges_the_cached_tarball() {
    let mut upstream = mockito::Server::new_async().await;
    let bytes = b"foo tarball";
    let metadata = upstream
        .mock("GET", "/foo")
        .with_header("content-type", "application/json")
        .with_body(foo_packument(&upstream.url()).to_string())
        .expect(1)
        .create_async()
        .await;
    let archive = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_body(bytes)
        .expect(1)
        .create_async()
        .await;
    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let mut config = config_for(&upstream.url(), storage.clone());
    let warm = router(config.clone());
    let response = warm
        .oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response.into_body()).await, bytes);
    metadata.assert_async().await;
    archive.assert_async().await;
    metadata.remove_async().await;
    archive.remove_async().await;

    let denied = upstream
        .mock("GET", "/foo")
        .with_status(403)
        .expect_at_least(1)
        .create_async()
        .await;
    let no_archive = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .expect(0)
        .create_async()
        .await;
    config.routing.upstreams.get_mut("npmjs").unwrap().caching.packument_ttl = Some(Duration::ZERO);
    let app = router(config);

    let response = tokio::time::timeout(
        Duration::from_secs(5),
        app.clone()
            .oneshot(
                Request::get("/npm/foo/-/foo-1.0.0.tgz")
                    .body(Body::empty())
                    .unwrap(),
            ),
    )
    .await
    .expect("the cached tarball arrives before revalidation")
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response.into_body()).await, bytes);
    tokio::time::timeout(Duration::from_secs(10), async {
        while !denied.matched_async().await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("background revalidation observes the refusal");
    tokio::time::timeout(Duration::from_secs(10), async {
        while public_cache_blob(&storage, "foo", "foo-1.0.0.tgz").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("an authoritative refusal purges the cached tarball");
    let response = app
        .oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(response.status(), StatusCode::OK, "a 403 must not be answered from stale cache");
    no_archive.assert_async().await;
}

#[tokio::test]
async fn an_old_cached_tarball_waits_for_metadata_refresh() {
    let mut upstream = mockito::Server::new_async().await;
    let old_bytes = b"old foo tarball";
    let mut initial_doc = foo_packument(&upstream.url());
    initial_doc["versions"]["1.0.0"]["dist"]["integrity"] = json!(sha512_integrity(old_bytes));
    let initial = upstream
        .mock("GET", "/foo")
        .with_header("content-type", "application/json")
        .with_body(initial_doc.to_string())
        .expect(1)
        .create_async()
        .await;
    let old_archive = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_body(old_bytes)
        .expect(1)
        .create_async()
        .await;
    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let mut config = config_for(&upstream.url(), storage.clone());
    let warm = router(config.clone());
    let response = warm
        .oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response.into_body()).await, old_bytes);
    initial.assert_async().await;
    old_archive.assert_async().await;
    initial.remove_async().await;
    old_archive.remove_async().await;

    let new_bytes = b"new foo tarball";
    let mut updated = foo_packument(&upstream.url());
    updated["versions"]["1.0.0"]["dist"]["integrity"] = json!(sha512_integrity(new_bytes));
    let refreshed = upstream
        .mock("GET", "/foo")
        .with_header("content-type", "application/json")
        .with_body(updated.to_string())
        .expect(1)
        .create_async()
        .await;
    let new_archive = upstream
        .mock("GET", "/foo/-/foo-1.0.0.tgz")
        .with_body(new_bytes)
        .expect(1)
        .create_async()
        .await;

    let blob = public_cache_blob(&storage, "foo", "foo-1.0.0.tgz");
    std::fs::File::options()
        .write(true)
        .open(&blob)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_hours(2))
        .unwrap();
    config.storage.cache.max_age = Some(Duration::from_hours(1));
    config.routing.upstreams.get_mut("npmjs").unwrap().caching.packument_ttl = Some(Duration::ZERO);
    let app = router(config);

    let response = tokio::time::timeout(
        Duration::from_secs(10),
        app.oneshot(
            Request::get("/npm/foo/-/foo-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        ),
    )
    .await
    .expect("the old archive waits for the metadata refresh")
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response.into_body()).await, new_bytes);
    refreshed.assert_async().await;
    new_archive.assert_async().await;
}
