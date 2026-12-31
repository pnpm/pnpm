use pnpm_network::{
    AuthHeaders,
    RetryOpts,
    ThrottledClient,
};
use std::time::Duration;

use super::{
    ABBREVIATED_META_CONTENT_TYPE,
    ACCEPT_ABBREVIATED_DOC,
    FetchFullMetadataOptions,
    FetchFullMetadataOutcome,
    fetch_full_metadata,
    is_unpublished_packument,
    metadata_response_is_uncacheable,
    warn_if_request_is_slow,
};

#[test]
fn any_cache_control_field_can_forbid_reuse() {
    use reqwest::header::{
        CACHE_CONTROL,
        HeaderMap,
        HeaderValue,
    };

    let mut headers = HeaderMap::new();
    headers.append(CACHE_CONTROL, HeaderValue::from_static("public"));
    headers.append(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    assert!(metadata_response_is_uncacheable(&headers));

    let mut cacheable = HeaderMap::new();
    cacheable.append(CACHE_CONTROL, HeaderValue::from_static("public, max-age=300"));
    assert!(!metadata_response_is_uncacheable(&cacheable));
}

#[test]
fn cache_control_directives_match_the_typescript_parser() {
    use reqwest::header::{
        CACHE_CONTROL,
        HeaderMap,
        HeaderValue,
    };

    let is_uncacheable = |value: &'static str| {
        let mut headers = HeaderMap::new();
        headers.insert(CACHE_CONTROL, HeaderValue::from_static(value));
        metadata_response_is_uncacheable(&headers)
    };
    assert!(is_uncacheable("max-age=0, private, must-revalidate"));
    assert!(is_uncacheable("MAX-AGE = 00"));
    assert!(is_uncacheable("No-Store"));
    assert!(!is_uncacheable(r#"no-cache="set-cookie""#));
    assert!(!is_uncacheable("public, max-age=300"));
    assert!(!metadata_response_is_uncacheable(&HeaderMap::new()));
}

#[test]
fn warns_when_metadata_request_exceeds_configured_timeout() {
    static WARNINGS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    fn record_warning(message: &str) {
        WARNINGS
            .lock()
            .expect("warning recorder lock poisoned")
            .push(message.to_string());
    }

    let http_client = ThrottledClient::default();
    http_client.set_warning_handler(record_warning);
    WARNINGS
        .lock()
        .expect("warning recorder lock poisoned")
        .clear();

    warn_if_request_is_slow(
        &http_client,
        Duration::from_millis(10_001),
        "https://user:pass@registry.example.test/pkg?token=secret#fragment\u{1b}",
    );
    warn_if_request_is_slow(
        &http_client,
        Duration::from_secs(10),
        "https://registry.example.test/not-slow",
    );

    assert_eq!(
        *WARNINGS.lock().expect("warning recorder lock poisoned"),
        ["Request took 10001ms: https://registry.example.test/pkg"],
    );
}

/// The time a request waits for a concurrency permit is pnpm's own
/// queueing, not the registry being slow, so it does not count toward
/// `fetchWarnTimeoutMs`.
#[tokio::test]
async fn time_queued_for_a_permit_does_not_count_as_a_slow_request() {
    static WARNINGS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    fn record_warning(message: &str) {
        WARNINGS
            .lock()
            .expect("warning recorder lock poisoned")
            .push(message.to_string());
    }

    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{"name":"acme","dist-tags":{"latest":"1.0.0"},"versions":{"1.0.0":{"name":"acme","version":"1.0.0","dist":{"tarball":"https://registry/acme-1.0.0.tgz","shasum":"0000000000000000000000000000000000000000"}}}}"#,
        )
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::for_installs(
        &pnpm_network::ProxyConfig::default(),
        &pnpm_network::TlsConfig::default(),
        &pnpm_network::PerRegistryTls::default(),
        &pnpm_network::NetworkSettings {
            network_concurrency: 1,
            fetch_warn_timeout: Duration::from_millis(200),
            ..pnpm_network::NetworkSettings::default()
        },
    )
    .expect("client builds");
    http_client.set_warning_handler(record_warning);
    let auth_headers = AuthHeaders::default();
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: false,
        etag: None,
        modified: None,
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: no_retry_opts(),
        },
    };

    let held = http_client.acquire().await;
    let release_after_the_threshold = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        drop(held);
    };
    let fetch = fetch_full_metadata("acme", &opts);
    let (outcome, ()) = tokio::join!(fetch, release_after_the_threshold);

    expect_modified(outcome.expect("server returns 200"));
    mock.assert_async().await;
    assert_eq!(*WARNINGS.lock().expect("warning recorder lock poisoned"), Vec::<String>::new());
}

/// The two constants repeat the media type as separate literals (Rust
/// cannot build one string const from another without a macro), so
/// guard against them drifting apart: the `Accept` header must offer
/// the same media type the response detection recognizes.
#[test]
fn accept_header_offers_the_detected_abbreviated_media_type() {
    assert!(ACCEPT_ABBREVIATED_DOC.contains(ABBREVIATED_META_CONTENT_TYPE));
}

/// Unwrap a [`FetchFullMetadataOutcome::Modified`], panicking on
/// `NotModified`. Used by the success-path tests below where the
/// mock always responds 200.
fn expect_modified(outcome: FetchFullMetadataOutcome) -> pnpm_registry::Package {
    match outcome {
        FetchFullMetadataOutcome::Modified(pkg) => *pkg,
        FetchFullMetadataOutcome::NotModified => {
            panic!("expected Modified outcome, got NotModified")
        }
    }
}

fn no_retry_opts() -> RetryOpts {
    RetryOpts { retries: 0, ..Default::default() }
}

fn fast_retry_opts() -> RetryOpts {
    RetryOpts {
        retries: 1,
        min_timeout: Duration::from_millis(1),
        max_timeout: Duration::from_millis(1),
        ..Default::default()
    }
}

#[tokio::test]
async fn fetch_full_metadata_targets_full_endpoint_with_auth() {
    let mut server = mockito::Server::new_async().await;
    let body = r#"{
        "name": "acme",
        "dist-tags": { "latest": "1.0.0" },
        "modified": "2025-01-15T12:00:00.000Z",
        "time": { "1.0.0": "2025-01-10T08:30:00.000Z" },
        "versions": {
            "1.0.0": {
                "name": "acme",
                "version": "1.0.0",
                "_npmUser": {
                    "name": "alice",
                    "trustedPublisher": { "id": "github", "oidcConfigId": "release" }
                },
                "dist": {
                    "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": "https://registry/acme-1.0.0.tgz",
                    "attestations": {
                        "provenance": { "predicateType": "https://slsa.dev/provenance/v1" }
                    }
                }
            }
        }
    }"#;
    let mock = server
        .mock("GET", "/acme")
        .match_header("accept", "application/json; q=1.0, */*")
        .match_header("authorization", "Bearer top-secret")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::from_creds_map([(
        pnpm_network::nerf_dart(&registry),
        "Bearer top-secret".to_owned(),
    )]);
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: true,
        etag: None,
        modified: None,
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: no_retry_opts(),
        },
    };

    let pkg =
        expect_modified(fetch_full_metadata("acme", &opts).await.expect("server returns 200"));
    assert_eq!(pkg.name, "acme");
    assert_eq!(pkg.published_at("1.0.0"), Some("2025-01-10T08:30:00.000Z"));
    let version = pkg.versions.get("1.0.0").expect("version present");
    assert!(
        version.npm_user
            .as_ref()
            .and_then(|user| user.trusted_publisher.as_ref())
            .is_some(),
    );
    assert!(
        version.dist.attestations
            .as_ref()
            .and_then(|att| att.provenance.as_ref())
            .is_some(),
    );
    mock.assert_async().await;
}

#[tokio::test]
async fn fetch_full_metadata_uses_package_scope_auth() {
    let mut server = mockito::Server::new_async().await;
    let body = r#"{
        "name": "@scope/pkg",
        "dist-tags": { "latest": "1.0.0" },
        "modified": "2025-01-15T12:00:00.000Z",
        "versions": {
            "1.0.0": {
                "name": "@scope/pkg",
                "version": "1.0.0",
                "dist": {
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": "https://registry/@scope/pkg-1.0.0.tgz"
                }
            }
        }
    }"#;
    let mock = server
        .mock("GET", "/@scope%2Fpkg")
        .match_header("authorization", "Bearer scoped-token")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::from_creds_map([(
        format!("{}@scope", pnpm_network::nerf_dart(&registry)),
        "Bearer scoped-token".to_owned(),
    )]);
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: false,
        etag: None,
        modified: None,
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: no_retry_opts(),
        },
    };

    let pkg = expect_modified(
        fetch_full_metadata("@scope/pkg", &opts).await.expect("server returns 200"),
    );
    assert_eq!(pkg.name, "@scope/pkg");
    mock.assert_async().await;
}

#[tokio::test]
async fn custom_registry_headers_are_scoped_to_the_metadata_origin() {
    struct PrivateRegistry;
    impl pnpm_network::UpstreamRouteHook for PrivateRegistry {
        fn authorize(&self, _: &str, _: Option<&str>) -> Option<String> {
            None
        }

        fn request_headers(&self, _: &str, _: Option<&str>) -> reqwest::header::HeaderMap {
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert("x-api-key", reqwest::header::HeaderValue::from_static("example-key"));
            headers
        }
    }

    let mut registry = mockito::Server::new_async().await;
    let mut mirror = mockito::Server::new_async().await;
    let destination = mirror
        .mock("GET", "/pkg")
        .match_header("x-api-key", mockito::Matcher::Missing)
        .with_status(304)
        .expect(1)
        .create_async()
        .await;
    let source = registry
        .mock("GET", "/pkg")
        .match_header("x-api-key", "example-key")
        .with_status(302)
        .with_header("location", "/metadata/pkg")
        .expect(2)
        .create_async()
        .await;
    let metadata = registry
        .mock("GET", "/metadata/pkg")
        .match_header("x-api-key", "example-key")
        .with_status(302)
        .with_header("location", &format!("{}/pkg", mirror.url()))
        .expect(2)
        .create_async()
        .await;
    let auth = AuthHeaders::default().with_route_hook(std::sync::Arc::new(PrivateRegistry));
    for allow_mirror in [false, true] {
        let registry_origin = reqwest::Url::parse(&registry.url()).unwrap().origin();
        let http = ThrottledClient::new_for_installs_with_redirect_guard(move |url| {
            allow_mirror || url.origin() == registry_origin
        });
        let options = FetchFullMetadataOptions {
            registry: &registry.url(),
            full_metadata: false,
            etag: Some("example"),
            modified: None,
            http: crate::MetadataHttpClient {
                http_client: &http,
                auth_headers: &auth,
                retry_opts: no_retry_opts(),
            },
        };
        let result = fetch_full_metadata("pkg", &options).await;
        if allow_mirror {
            assert!(matches!(result, Ok(FetchFullMetadataOutcome::NotModified)));
        } else {
            assert!(
                matches!(result, Err(crate::FetchMetadataError::Network { error, .. }) if error.is_redirect()),
            );
        }
    }
    metadata.assert_async().await;
    source.assert_async().await;
    destination.assert_async().await;
}

#[tokio::test]
async fn fetch_full_metadata_surfaces_5xx_as_network_error() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .with_status(503)
        .with_header("retry-after", "3")
        .expect(1)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: true,
        etag: None,
        modified: None,
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: no_retry_opts(),
        },
    };

    let err = fetch_full_metadata("acme", &opts).await.expect_err("503 must surface");
    assert_eq!(err.retry_after(), Some(Duration::from_secs(3)));
    assert!(
        matches!(err, crate::FetchMetadataError::Network { .. }),
        "expected Network variant, got: {err:?}",
    );
    let text = format!("{err:?}");
    assert!(text.contains("acme"), "error mentions the failing URL: {text}");
    mock.assert_async().await;
}

#[tokio::test]
async fn fetch_full_metadata_redacts_credentials_in_surfaced_error() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .with_status(503)
        .expect(1)
        .create_async()
        .await;

    // Registry configured with inline basic-auth in the URL: the surfaced
    // error (Display *and* Debug, which reach the terminal and CI logs) must
    // not carry the password.
    let registry = format!("{}/", server.url().replacen("http://", "http://user:secret@", 1));
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: true,
        etag: None,
        modified: None,
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: no_retry_opts(),
        },
    };

    let err = fetch_full_metadata("acme", &opts).await.expect_err("503 must surface");
    for rendered in [err.to_string(), format!("{err:?}")] {
        assert!(!rendered.contains("secret"), "password must not leak: {rendered}");
        assert!(!rendered.contains("user:"), "userinfo must not leak: {rendered}");
    }
    mock.assert_async().await;
}

#[tokio::test]
async fn fetch_full_metadata_waits_for_retry_after_on_transient_status() {
    let mut server = mockito::Server::new_async().await;
    let first_response = std::sync::Arc::new(std::sync::OnceLock::new());
    let sent = std::sync::Arc::clone(&first_response);
    let first = server
        .mock("GET", "/acme")
        .with_status(503)
        .with_header_from_request("retry-after", move |_| {
            sent.set(std::time::Instant::now())
                .unwrap();
            "1".to_owned()
        })
        .expect(1)
        .create_async()
        .await;
    let body = r#"{
        "name": "acme",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "acme",
                "version": "1.0.0",
                "dist": {
                    "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": "https://registry/acme-1.0.0.tgz"
                }
            }
        }
    }"#;
    let second = server
        .mock("GET", "/acme")
        .with_status_code_from_request(move |_| {
            if first_response.get().unwrap().elapsed() < Duration::from_secs(1) { 400 } else { 200 }
        })
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: true,
        etag: None,
        modified: None,
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: RetryOpts {
                retries: 1,
                max_timeout: Duration::from_secs(2),
                ..fast_retry_opts()
            },
        },
    };

    let pkg = expect_modified(fetch_full_metadata("acme", &opts).await.expect("503 retries"));
    assert_eq!(pkg.name, "acme");
    first.assert_async().await;
    second.assert_async().await;
}

/// The mirror's `modified` value is the packument's ISO-8601
/// `time.modified`, but `If-Modified-Since` must carry an HTTP-date
/// (RFC 9110 §8.8.3), the same conversion the TypeScript CLI does with
/// `toUTCString()`, keeping the two stacks byte-identical on the wire.
#[tokio::test]
async fn fetch_full_metadata_sends_if_modified_since_as_http_date() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .match_header("if-modified-since", "Wed, 15 Jan 2025 12:00:00 GMT")
        .with_status(304)
        .expect(1)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: true,
        etag: None,
        modified: Some("2025-01-15T12:00:00.000Z"),
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: no_retry_opts(),
        },
    };

    let outcome = fetch_full_metadata("acme", &opts).await.expect("server returns 304");
    assert!(
        matches!(outcome, FetchFullMetadataOutcome::NotModified),
        "expected NotModified outcome, got: {outcome:?}",
    );
    mock.assert_async().await;
}

/// A `modified` value that is neither ISO-8601 nor an HTTP-date cannot be
/// turned into a valid header, so it is dropped rather than sent, and it
/// must not count as a validator, or an unsolicited 304 would be
/// misattributed to it instead of triggering the no-cache retry.
#[tokio::test]
async fn fetch_full_metadata_drops_unparsable_modified_value() {
    let mut server = mockito::Server::new_async().await;
    let body = r#"{
        "name": "acme",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "acme",
                "version": "1.0.0",
                "dist": {
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": "https://registry/acme-1.0.0.tgz"
                }
            }
        }
    }"#;
    let mock = server
        .mock("GET", "/acme")
        .match_header("if-modified-since", mockito::Matcher::Missing)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: true,
        etag: None,
        modified: Some("not-a-date"),
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: no_retry_opts(),
        },
    };

    let pkg =
        expect_modified(fetch_full_metadata("acme", &opts).await.expect("server returns 200"));
    assert_eq!(pkg.name, "acme");
    mock.assert_async().await;
}

#[test]
fn to_http_date_converts_iso_8601() {
    assert_eq!(
        super::to_http_date("2025-01-15T12:00:00.000Z").as_deref(),
        Some("Wed, 15 Jan 2025 12:00:00 GMT"),
    );
}

#[test]
fn to_http_date_reads_a_date_without_a_time_as_midnight_utc() {
    assert_eq!(super::to_http_date("2022-01-01").as_deref(), Some("Sat, 01 Jan 2022 00:00:00 GMT"));
}

#[test]
fn to_http_date_drops_a_time_before_1970() {
    assert_eq!(super::to_http_date("1969-12-31"), None);
    assert_eq!(super::to_http_date("1969-12-31T23:59:59Z"), None);
}

#[test]
fn to_http_date_keeps_http_dates() {
    assert_eq!(
        super::to_http_date("Wed, 15 Jan 2025 12:00:00 GMT").as_deref(),
        Some("Wed, 15 Jan 2025 12:00:00 GMT"),
    );
}

#[test]
fn to_http_date_rejects_unparsable_values() {
    assert_eq!(super::to_http_date("not-a-date"), None);
}

/// A `Content-Encoding: gzip` header over a body that isn't gzip makes
/// reqwest fail while *decoding the response body*, the same class of
/// failure as a connection reset mid-transfer, surfacing as reqwest's
/// "error decoding response body". This is the error the CI benchmark
/// hit against the live registry and that `send_with_retry` can't see,
/// because it happens after the request returns `200`.
async fn corrupt_gzip_body_mock(server: &mut mockito::ServerGuard) -> mockito::Mock {
    server
        .mock("GET", "/acme")
        .with_status(200)
        .with_header("content-encoding", "gzip")
        .with_body("this is not valid gzip")
        .expect(1)
        .create_async()
        .await
}

#[tokio::test]
async fn fetch_full_metadata_surfaces_body_read_failure_distinctly() {
    let mut server = mockito::Server::new_async().await;
    let mock = corrupt_gzip_body_mock(&mut server).await;

    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: true,
        etag: None,
        modified: None,
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: no_retry_opts(),
        },
    };

    let err = fetch_full_metadata("acme", &opts).await.expect_err("undecodable body must surface");
    assert!(
        matches!(err, crate::FetchMetadataError::BodyRead { .. }),
        "expected BodyRead variant, got: {err:?}",
    );
    mock.assert_async().await;
}

#[tokio::test]
async fn fetch_full_metadata_retries_body_read_failure() {
    let mut server = mockito::Server::new_async().await;
    let first = corrupt_gzip_body_mock(&mut server).await;
    let body = r#"{
        "name": "acme",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "acme",
                "version": "1.0.0",
                "dist": {
                    "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": "https://registry/acme-1.0.0.tgz"
                }
            }
        }
    }"#;
    let second = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: true,
        etag: None,
        modified: None,
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: fast_retry_opts(),
        },
    };

    let pkg = expect_modified(fetch_full_metadata("acme", &opts).await.expect("body read retries"));
    assert_eq!(pkg.name, "acme");
    first.assert_async().await;
    second.assert_async().await;
}

#[tokio::test]
async fn fetch_full_metadata_encodes_scoped_name() {
    let mut server = mockito::Server::new_async().await;
    let body = r#"{
        "name": "@scope/pkg",
        "dist-tags": { "latest": "1.0.0" },
        "time": { "1.0.0": "2025-01-10T08:30:00.000Z" },
        "versions": {
            "1.0.0": {
                "name": "@scope/pkg",
                "version": "1.0.0",
                "dist": {
                    "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": "https://registry/scope-pkg-1.0.0.tgz"
                }
            }
        }
    }"#;
    let mock = server
        .mock("GET", "/@scope%2Fpkg")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: true,
        etag: None,
        modified: None,
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: no_retry_opts(),
        },
    };

    let pkg = expect_modified(
        fetch_full_metadata("@scope/pkg", &opts).await.expect("encoded scoped name reaches mock"),
    );
    assert_eq!(pkg.name, "@scope/pkg");
    mock.assert_async().await;
}

/// `acme.json` compressed by the `zstd` CLI:
///
/// ```text
/// cd crates/resolving-npm-resolver/tests/fixtures
/// zstd --keep --force acme.json
/// ```
const ZSTD_PACKUMENT: &[u8] = include_bytes!("../../tests/fixtures/acme.json.zst");

#[tokio::test]
async fn fetch_full_metadata_decodes_zstd_packuments() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .match_header("accept-encoding", mockito::Matcher::Regex(r"\bzstd\b".to_owned()))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_header("content-encoding", "zstd")
        .with_body(ZSTD_PACKUMENT)
        .expect(1)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: true,
        etag: None,
        modified: None,
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: no_retry_opts(),
        },
    };

    let pkg =
        expect_modified(fetch_full_metadata("acme", &opts).await.expect("zstd packument decodes"));
    assert_eq!(pkg.name, "acme");
    assert_eq!(pkg.published_at("1.0.0"), Some("2025-01-10T08:30:00.000Z"));
    mock.assert_async().await;
}

const FULL_DOC_WITH_INSTALL_IRRELEVANT_FIELDS: &str = r#"{
    "name": "acme",
    "dist-tags": { "latest": "1.0.0" },
    "time": {
        "1.0.0": "2025-03-01T00:00:00.000Z",
        "unpublished": { "time": "2025-02-01T00:00:00.000Z", "versions": ["0.1.0"] }
    },
    "versions": {
        "1.0.0": {
            "name": "acme",
            "version": "1.0.0",
            "readme": "drop me",
            "scripts": { "postinstall": "node install.js" },
            "dependencies": { "bar": "^1.0.0" },
            "dist": { "tarball": "https://example.test/acme-1.0.0.tgz" }
        }
    }
}"#;

#[tokio::test]
async fn only_an_abbreviated_request_answered_with_the_full_document_is_normalized() {
    for (full_metadata, keeps_readme) in [(false, false), (true, true)] {
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("GET", "/acme")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(FULL_DOC_WITH_INSTALL_IRRELEVANT_FIELDS)
            .expect(1)
            .create_async()
            .await;

        let registry = format!("{}/", server.url());
        let http_client = ThrottledClient::default();
        let auth_headers = AuthHeaders::default();
        let opts = FetchFullMetadataOptions {
            registry: &registry,
            full_metadata,
            etag: None,
            modified: None,
            http: crate::MetadataHttpClient {
                http_client: &http_client,
                auth_headers: &auth_headers,
                retry_opts: no_retry_opts(),
            },
        };

        let pkg = expect_modified(fetch_full_metadata("acme", &opts).await.expect("200 → ok"));
        let manifest = pkg.versions.get("1.0.0").expect("manifest");
        assert_eq!(
            manifest.other.contains_key("readme"),
            keeps_readme,
            "full_metadata={full_metadata}",
        );
        assert_eq!(
            manifest.dependencies
                .as_ref()
                .and_then(|deps| deps.get("bar"))
                .map(String::as_str),
            Some("^1.0.0"),
        );
        mock.assert_async().await;
    }
}

#[tokio::test]
async fn fetch_full_metadata_reports_unpublished_without_retrying() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{
            "name": "acme",
            "time": { "unpublished": { "time": "2025-02-01T00:00:00.000Z", "versions": ["1.0.0"] } }
        }"#,
        )
        .expect(1)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: true,
        etag: None,
        modified: None,
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: fast_retry_opts(),
        },
    };

    let error = fetch_full_metadata("acme", &opts).await.expect_err("package was unpublished");
    assert!(
        matches!(error, crate::FetchMetadataError::Unpublished { .. }),
        "expected Unpublished variant, got: {error:?}",
    );
    mock.assert_async().await;
}

#[test]
fn incomplete_metadata_is_not_unpublished_without_the_exact_marker_shape() {
    for body in [
        r#"{"name":"acme"}"#,
        r#"{"name":"acme","time":{"unpublished":null}}"#,
        r#"{"name":"acme","time":{"unpublished":{}}}"#,
        r#"{"name":"acme","time":{"unpublished":{"versions":[]}}}"#,
        r#"{"name":"acme","time":{"unpublished":{"versions":["1.0.0"]}},"versions":{}}"#,
        r#"{"name":"acme","time":{"unpublished":{"versions":["1.0.0"]}},"dist-tags":{}}"#,
    ] {
        assert!(!is_unpublished_packument(body), "unexpected unpublish record: {body}");
    }
}

#[tokio::test]
async fn fetch_full_metadata_surfaces_decode_failure_distinctly() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_body("definitely not JSON")
        .expect(1)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: true,
        etag: None,
        modified: None,
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: no_retry_opts(),
        },
    };

    let err = fetch_full_metadata("acme", &opts).await.expect_err("malformed JSON must surface");
    assert!(
        matches!(err, crate::FetchMetadataError::Decode { .. }),
        "expected Decode variant, got: {err:?}",
    );
    mock.assert_async().await;
}

#[tokio::test]
async fn fetch_full_metadata_returns_not_modified_on_304() {
    conditional_metadata(MetadataRoute::Remote, MetadataResponses::NotModified).await;
}

#[tokio::test]
async fn local_metadata_preserves_conditional_headers() {
    conditional_metadata(MetadataRoute::Local, MetadataResponses::NotModified).await;
}

#[tokio::test]
async fn local_metadata_retries_transient_statuses() {
    conditional_metadata(MetadataRoute::Local, MetadataResponses::TransientThenNotModified).await;
}

enum MetadataRoute {
    Remote,
    Local,
}

enum MetadataResponses {
    NotModified,
    TransientThenNotModified,
}

async fn conditional_metadata(route: MetadataRoute, responses: MetadataResponses) {
    let mut server = mockito::Server::new_async().await;
    let failed = match responses {
        MetadataResponses::TransientThenNotModified => Some(
            server
                .mock("GET", "/acme")
                .with_status(503)
                .expect(1)
                .create_async()
                .await,
        ),
        MetadataResponses::NotModified => None,
    };
    let mock = server
        .mock("GET", "/acme")
        .match_header("if-none-match", r#"W/"fresh""#)
        .match_header("if-modified-since", "Wed, 15 Jan 2025 12:00:00 GMT")
        .with_status(304)
        .expect(1)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let (auth_headers, registry) = match route {
        MetadataRoute::Local => (
            AuthHeaders::default()
                .with_route_hook(std::sync::Arc::new(LocalMetadata {
                    target: format!("{registry}acme"),
                })),
            "https://local.invalid/",
        ),
        MetadataRoute::Remote => (AuthHeaders::default(), registry.as_str()),
    };
    let opts = FetchFullMetadataOptions {
        registry,
        full_metadata: true,
        etag: Some(r#"W/"fresh""#),
        modified: Some("Wed, 15 Jan 2025 12:00:00 GMT"),
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: fast_retry_opts(),
        },
    };

    let outcome = fetch_full_metadata("acme", &opts).await.expect("304 must succeed");
    assert!(
        matches!(outcome, FetchFullMetadataOutcome::NotModified),
        "expected NotModified, got: {outcome:?}",
    );
    mock.assert_async().await;
    if let Some(failed) = failed {
        failed.assert_async().await;
    }
}

struct LocalMetadata {
    target: String,
}

impl pnpm_network::UpstreamRouteHook for LocalMetadata {
    fn authorize(&self, _: &str, _: Option<&str>) -> Option<String> {
        None
    }

    fn fetch_local(
        &self,
        _: &str,
        headers: reqwest::header::HeaderMap,
    ) -> Option<pnpm_network::LocalResponse> {
        let target = self.target.clone();
        Some(Box::pin(async move {
            reqwest::Client::new()
                .get(target)
                .headers(headers)
                .send()
                .await
                .unwrap()
        }))
    }
}

/// A registry that accepts each connection, reads the request, writes
/// `response` (possibly nothing, or a head promising more body than it
/// sends), and then holds the socket open without sending another byte.
async fn start_stalled_registry(response: &'static [u8]) -> String {
    use tokio::io::{
        AsyncReadExt,
        AsyncWriteExt,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("local address");
    tokio::spawn(async move {
        #[expect(clippy::collection_is_never_read, reason = "holds each answered connection open")]
        let mut sockets = Vec::new();
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = [0u8; 4096];
            let _ = socket.read(&mut request).await;
            let _ = socket.write_all(response).await;
            sockets.push(socket);
        }
    });
    format!("http://{address}/")
}

/// Mirrors the production client's inactivity timeout (`fetchTimeout`
/// drives `read_timeout`), shortened so the test stalls for milliseconds.
fn short_read_timeout_client() -> ThrottledClient {
    let build = |redirect| {
        reqwest::Client::builder()
            .no_proxy()
            .read_timeout(Duration::from_millis(200))
            .redirect(redirect)
            .build()
            .expect("build reqwest client")
    };
    ThrottledClient::from_clients(
        build(reqwest::redirect::Policy::limited(10)),
        build(reqwest::redirect::Policy::none()),
    )
}

async fn fetch_from_stalled_registry(response: &'static [u8]) -> crate::FetchMetadataError {
    let registry = start_stalled_registry(response).await;
    let http_client = short_read_timeout_client();
    let auth_headers = AuthHeaders::default();
    let opts = FetchFullMetadataOptions {
        registry: &registry,
        full_metadata: true,
        etag: None,
        modified: None,
        http: crate::MetadataHttpClient {
            http_client: &http_client,
            auth_headers: &auth_headers,
            retry_opts: no_retry_opts(),
        },
    };
    fetch_full_metadata("acme", &opts).await.expect_err("a stalled registry must fail")
}

#[tokio::test]
async fn fetch_full_metadata_reports_timeout_when_registry_never_responds() {
    let err = fetch_from_stalled_registry(b"").await;
    assert!(
        matches!(err, crate::FetchMetadataError::Network { .. }),
        "expected Network variant, got: {err:?}",
    );
    let rendered = err.to_string();
    assert!(rendered.contains("timed out"), "timeout must be named, got: {rendered:?}");
}

#[tokio::test]
async fn fetch_full_metadata_reports_timeout_when_body_stalls() {
    let err = fetch_from_stalled_registry(
        b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 1000\r\n\r\n{\"name\":",
    )
    .await;
    assert!(
        matches!(err, crate::FetchMetadataError::BodyRead { .. }),
        "expected BodyRead variant, got: {err:?}",
    );
    let rendered = err.to_string();
    assert!(rendered.contains("timed out"), "timeout must be named, got: {rendered:?}");
}
