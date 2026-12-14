use pretty_assertions::assert_eq;

use super::{
    FetchShasumsFileError,
    FetchVerifiedNodeShasumsError,
    MAX_SHASUMS_BYTES,
    NO_RETRY,
    PickFileChecksumError,
    ShasumsFileItem,
    ShasumsTrust,
    fetch_shasums_file_cached,
    fetch_shasums_file_cached_with_auth_headers,
    fetch_shasums_file_cached_with_retry,
    fetch_verified_node_shasums,
    fetch_verified_node_shasums_file_cached,
    fetch_verified_node_shasums_file_cached_with_auth_headers,
    is_signed_by_trusted_node_release_key,
    parse_shasums_file,
    pick_file_checksum_from_shasums_file,
    read_cached_shasums,
    write_cached_shasums,
};
use pnpm_network::{
    AuthHeaders,
    RetryOpts,
    nerf_dart,
};

#[test]
fn parses_rows_into_sri_encoded_integrities() {
    let body = "\
ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  foo.tar.gz
be127be1d98cad94c56f46245d0f2de89934d300028694456861a6d5ac558bf3  foo.msi
";
    let items = parse_shasums_file(body);
    assert_eq!(
        items,
        vec![
            ShasumsFileItem {
                integrity: "sha256-7VIjkpStUX++kaJoFG1dKqihfS1i1khz5DIZB4unHE4=".to_string(),
                file_name: "foo.tar.gz".to_string(),
            },
            ShasumsFileItem {
                integrity: "sha256-vhJ74dmMrZTFb0YkXQ8t6Jk00wAChpRFaGGm1axVi/M=".to_string(),
                file_name: "foo.msi".to_string(),
            },
        ],
    );
}

#[test]
fn skips_empty_lines() {
    let body = "\n\ned52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  def\n";
    let items = parse_shasums_file(body);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].file_name, "def");
}

#[test]
fn skips_rows_whose_hash_is_not_64_hex_digits() {
    let rows = [
        format!("{}  signed.tar.gz", "+f".repeat(32)),
        format!("{}  not-hex.tar.gz", "zz".repeat(32)),
        format!("{}  short.tar.gz", "ab".repeat(16)),
        format!("{}  upper.tar.gz", "AB".repeat(32)),
    ];
    let items = parse_shasums_file(&rows.join("\n"));
    assert_eq!(
        items,
        vec![ShasumsFileItem {
            integrity: "sha256-q6urq6urq6urq6urq6urq6urq6urq6urq6urq6urq6s=".to_string(),
            file_name: "upper.tar.gz".to_string(),
        }],
    );
}

#[test]
fn picks_the_right_checksum_for_a_file() {
    let body = "\
ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  foo.tar.gz
be127be1d98cad94c56f46245d0f2de89934d300028694456861a6d5ac558bf3  foo.msi";
    let integrity = pick_file_checksum_from_shasums_file(body, "foo.tar.gz").unwrap();
    assert_eq!(integrity, "sha256-7VIjkpStUX++kaJoFG1dKqihfS1i1khz5DIZB4unHE4=");
}

#[test]
fn missing_file_name_raises_not_found() {
    let body = "\
ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  foo.tar.gz
be127be1d98cad94c56f46245d0f2de89934d300028694456861a6d5ac558bf3  foo.msi";
    let err = pick_file_checksum_from_shasums_file(body, "bar.zip").unwrap_err();
    assert!(matches!(
        err,
        PickFileChecksumError::NotFound { ref file_name } if file_name == "bar.zip",
    ));
}

#[test]
fn malformed_hash_raises_malformed() {
    let body = "\
ed52239294ad517fbe91  foo.tar.gz
be127be1d98cad94c56f46245d0f2de89934d300028694456861a6d5ac558bf3  foo.msi";
    let err = pick_file_checksum_from_shasums_file(body, "foo.tar.gz").unwrap_err();
    match err {
        PickFileChecksumError::Malformed { file_name, sha256 } => {
            assert_eq!(file_name, "foo.tar.gz");
            assert_eq!(sha256, "ed52239294ad517fbe91");
        }
        other @ PickFileChecksumError::NotFound { .. } => {
            panic!("expected Malformed, got {other:?}")
        }
    }
}

#[tokio::test]
async fn fetches_node_shasums_when_signature_verifies() {
    let mut server = mockito::Server::new_async().await;
    let signature = node_22_11_0_signature();
    let _shasums = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt")
        .with_status(200)
        .with_body(NODE_22_11_0_SHASUMS)
        .create_async()
        .await;
    let _signature = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt.sig")
        .with_status(200)
        .with_body(signature)
        .create_async()
        .await;
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let body = fetch_verified_node_shasums(
        &client,
        &format!("{}/download/release/v22.11.0/SHASUMS256.txt", server.url()),
    )
    .await
    .expect("signature verifies");

    assert_eq!(body, NODE_22_11_0_SHASUMS);
}

#[test]
fn rejects_tampered_node_shasums() {
    let signature = node_22_11_0_signature();
    let tampered = NODE_22_11_0_SHASUMS.replacen("1bbf7e63", "00000000", 1);

    assert!(
        !is_signed_by_trusted_node_release_key(tampered.as_bytes(), &signature)
            .expect("signature parsed"),
    );
}

#[tokio::test]
async fn missing_node_shasums_signature_fails() {
    let mut server = mockito::Server::new_async().await;
    let _shasums = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt")
        .with_status(200)
        .with_body(NODE_22_11_0_SHASUMS)
        .create_async()
        .await;
    let _signature = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt.sig")
        .with_status(404)
        .create_async()
        .await;
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let err = fetch_verified_node_shasums(
        &client,
        &format!("{}/download/release/v22.11.0/SHASUMS256.txt", server.url()),
    )
    .await
    .expect_err("missing signature must fail");

    assert!(matches!(
        err,
        FetchVerifiedNodeShasumsError::StatusNotOk { what: "SHASUMS256.txt.sig", status: 404, .. },
    ));
}

const RETRY_ONCE: RetryOpts = RetryOpts {
    retries: 1,
    factor: 1,
    min_timeout: std::time::Duration::ZERO,
    max_timeout: std::time::Duration::ZERO,
};

/// Mock `path` to answer 503 once and then `body`, to requests whose
/// `authorization` header matches `authorization`.
async fn mock_flaky(
    server: &mut mockito::Server,
    path: &str,
    body: Vec<u8>,
    authorization: &mockito::Matcher,
) -> [mockito::Mock; 2] {
    let failure = server
        .mock("GET", path)
        .match_header("authorization", authorization.clone())
        .with_status(503)
        .expect(1)
        .create_async()
        .await;
    let success = server
        .mock("GET", path)
        .match_header("authorization", authorization.clone())
        .with_status(200)
        .with_body(body)
        .expect(1)
        .create_async()
        .await;
    [failure, success]
}

#[tokio::test]
async fn verified_fetch_retries_the_checksums_and_the_signature() {
    let mut server = mockito::Server::new_async().await;
    let shasums = mock_flaky(
        &mut server,
        "/download/release/v22.11.0/SHASUMS256.txt",
        NODE_22_11_0_SHASUMS.into(),
        &mockito::Matcher::Missing,
    )
    .await;
    let signature = mock_flaky(
        &mut server,
        "/download/release/v22.11.0/SHASUMS256.txt.sig",
        node_22_11_0_signature(),
        &mockito::Matcher::Missing,
    )
    .await;
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/download/release/v22.11.0/SHASUMS256.txt", server.url());

    let items = fetch_verified_node_shasums_file_cached(&client, &url, None, RETRY_ONCE)
        .await
        .expect("the retries fetch both files");

    assert_eq!(items, parse_shasums_file(NODE_22_11_0_SHASUMS));
    for mock in shasums.iter().chain(&signature) {
        mock.assert_async().await;
    }
}

#[tokio::test]
async fn authenticated_verified_fetch_retries_the_checksums_and_the_signature() {
    let mut server = mockito::Server::new_async().await;
    let authorization = mockito::Matcher::Exact("Bearer mirror-token".to_string());
    let shasums = mock_flaky(
        &mut server,
        "/download/release/v22.11.0/SHASUMS256.txt",
        NODE_22_11_0_SHASUMS.into(),
        &authorization,
    )
    .await;
    let signature = mock_flaky(
        &mut server,
        "/download/release/v22.11.0/SHASUMS256.txt.sig",
        node_22_11_0_signature(),
        &authorization,
    )
    .await;
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/download/release/v22.11.0/SHASUMS256.txt", server.url());
    let auth_headers =
        AuthHeaders::from_creds_map([(nerf_dart(&url), "Bearer mirror-token".to_string())]);

    let items = fetch_verified_node_shasums_file_cached_with_auth_headers(
        &client,
        &url,
        None,
        &auth_headers,
        RETRY_ONCE,
    )
    .await
    .expect("the retries fetch both files");

    assert_eq!(items, parse_shasums_file(NODE_22_11_0_SHASUMS));
    for mock in shasums.iter().chain(&signature) {
        mock.assert_async().await;
    }
}

/// The second fetch must be served from the cache: the mocks expect
/// exactly one hit each. The persisted signature is re-verified on the
/// cached read.
#[tokio::test]
async fn verified_fetch_caches_the_body_after_verification() {
    let mut server = mockito::Server::new_async().await;
    let shasums = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt")
        .with_status(200)
        .with_body(NODE_22_11_0_SHASUMS)
        .expect(1)
        .create_async()
        .await;
    let signature = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt.sig")
        .with_status(200)
        .with_body(node_22_11_0_signature())
        .expect(1)
        .create_async()
        .await;
    let cache_dir = tempfile::tempdir().expect("create temp cache dir");
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/download/release/v22.11.0/SHASUMS256.txt", server.url());

    let fetched =
        fetch_verified_node_shasums_file_cached(&client, &url, Some(cache_dir.path()), NO_RETRY)
            .await
            .expect("fetch and verify");
    let cached =
        fetch_verified_node_shasums_file_cached(&client, &url, Some(cache_dir.path()), NO_RETRY)
            .await
            .expect("serve from cache");

    assert_eq!(fetched, cached);
    shasums.assert_async().await;
    signature.assert_async().await;
}

#[tokio::test]
async fn authenticated_verified_fetch_bypasses_the_cache() {
    let mut server = mockito::Server::new_async().await;
    let shasums = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt")
        .match_header("authorization", "Bearer shasums-token")
        .with_status(200)
        .with_body(NODE_22_11_0_SHASUMS)
        .expect(2)
        .create_async()
        .await;
    let signature = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt.sig")
        .match_header("authorization", "Bearer signature-token")
        .with_status(200)
        .with_body(node_22_11_0_signature())
        .expect(2)
        .create_async()
        .await;
    let cache_dir = tempfile::tempdir().expect("create temp cache dir");
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/download/release/v22.11.0/SHASUMS256.txt", server.url());
    let auth_headers = AuthHeaders::from_creds_map([
        (nerf_dart(&format!("{url}/")), "Bearer shasums-token".to_string()),
        (nerf_dart(&format!("{url}.sig/")), "Bearer signature-token".to_string()),
    ]);

    for _ in 0..2 {
        fetch_verified_node_shasums_file_cached_with_auth_headers(
            &client,
            &url,
            Some(cache_dir.path()),
            &auth_headers,
            NO_RETRY,
        )
        .await
        .expect("fetch and verify");
    }

    shasums.assert_async().await;
    signature.assert_async().await;
}

#[tokio::test]
async fn authenticated_verified_fetch_reselects_auth_after_redirects() {
    let mut server = mockito::Server::new_async().await;
    let shasums_redirect = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt")
        .match_header("authorization", "Bearer mirror-token")
        .with_status(302)
        .with_header("location", "/public/SHASUMS256.txt")
        .create_async()
        .await;
    let shasums = server
        .mock("GET", "/public/SHASUMS256.txt")
        .match_header("authorization", mockito::Matcher::Missing)
        .with_status(200)
        .with_body(NODE_22_11_0_SHASUMS)
        .create_async()
        .await;
    let signature_redirect = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt.sig")
        .match_header("authorization", "Bearer mirror-token")
        .with_status(302)
        .with_header("location", "/public/SHASUMS256.txt.sig")
        .create_async()
        .await;
    let signature = server
        .mock("GET", "/public/SHASUMS256.txt.sig")
        .match_header("authorization", mockito::Matcher::Missing)
        .with_status(200)
        .with_body(node_22_11_0_signature())
        .create_async()
        .await;
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/download/release/v22.11.0/SHASUMS256.txt", server.url());
    let auth_headers =
        AuthHeaders::from_creds_map([(nerf_dart(&url), "Bearer mirror-token".to_string())]);

    fetch_verified_node_shasums_file_cached_with_auth_headers(
        &client,
        &url,
        None,
        &auth_headers,
        NO_RETRY,
    )
    .await
    .expect("fetch redirected checksums and signature");

    shasums_redirect.assert_async().await;
    shasums.assert_async().await;
    signature_redirect.assert_async().await;
    signature.assert_async().await;
}

#[tokio::test]
async fn auth_aware_verified_fetch_bypasses_cache_before_authenticated_redirect() {
    let mut server = mockito::Server::new_async().await;
    let shasums_redirect = server
        .mock("GET", "/public/SHASUMS256.txt")
        .match_header("authorization", mockito::Matcher::Missing)
        .with_status(302)
        .with_header("location", "/private/SHASUMS256.txt")
        .create_async()
        .await;
    let shasums = server
        .mock("GET", "/private/SHASUMS256.txt")
        .match_header("authorization", "Bearer mirror-token")
        .with_status(200)
        .with_body(NODE_22_11_0_SHASUMS)
        .create_async()
        .await;
    let signature_redirect = server
        .mock("GET", "/public/SHASUMS256.txt.sig")
        .match_header("authorization", mockito::Matcher::Missing)
        .with_status(302)
        .with_header("location", "/private/SHASUMS256.txt.sig")
        .create_async()
        .await;
    let signature = server
        .mock("GET", "/private/SHASUMS256.txt.sig")
        .match_header("authorization", "Bearer mirror-token")
        .with_status(200)
        .with_body(node_22_11_0_signature())
        .create_async()
        .await;
    let cache_dir = tempfile::tempdir().expect("create temp cache dir");
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/public/SHASUMS256.txt", server.url());
    let signature_url = format!("{url}.sig");
    let auth_headers = AuthHeaders::from_creds_map([(
        nerf_dart(&format!("{}/private/", server.url())),
        "Bearer mirror-token".to_string(),
    )]);
    write_cached_shasums(
        Some(cache_dir.path()),
        ShasumsTrust::Verified,
        &url,
        NODE_22_11_0_SHASUMS.as_bytes(),
    );
    write_cached_shasums(
        Some(cache_dir.path()),
        ShasumsTrust::Verified,
        &signature_url,
        &node_22_11_0_signature(),
    );

    fetch_verified_node_shasums_file_cached_with_auth_headers(
        &client,
        &url,
        Some(cache_dir.path()),
        &auth_headers,
        NO_RETRY,
    )
    .await
    .expect("fetch authenticated redirects instead of cached metadata");

    shasums_redirect.assert_async().await;
    shasums.assert_async().await;
    signature_redirect.assert_async().await;
    signature.assert_async().await;
}

/// A body that fails signature verification must not be cached: the
/// retry after the failure still refetches.
#[tokio::test]
async fn verified_fetch_does_not_cache_an_unverified_body() {
    let mut server = mockito::Server::new_async().await;
    let _shasums = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt")
        .with_status(200)
        .with_body(NODE_22_11_0_SHASUMS)
        .expect(2)
        .create_async()
        .await;
    let signature = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt.sig")
        .with_status(404)
        .expect(2)
        .create_async()
        .await;
    let cache_dir = tempfile::tempdir().expect("create temp cache dir");
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/download/release/v22.11.0/SHASUMS256.txt", server.url());

    for _ in 0..2 {
        fetch_verified_node_shasums_file_cached(&client, &url, Some(cache_dir.path()), NO_RETRY)
            .await
            .expect_err("missing signature must fail");
    }
    signature.assert_async().await;
}

#[tokio::test]
async fn plain_fetch_caches_the_body() {
    let mut server = mockito::Server::new_async().await;
    let shasums = server
        .mock("GET", "/download/v1.2.3/SHASUMS256.txt")
        .with_status(200)
        .with_body("ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  foo.tar.gz\n")
        .expect(1)
        .create_async()
        .await;
    let cache_dir = tempfile::tempdir().expect("create temp cache dir");
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/download/v1.2.3/SHASUMS256.txt", server.url());

    let fetched = fetch_shasums_file_cached(&client, &url, Some(cache_dir.path()))
        .await
        .expect("fetch the body");
    let cached = fetch_shasums_file_cached(&client, &url, Some(cache_dir.path()))
        .await
        .expect("serve from cache");

    assert_eq!(fetched, cached);
    assert_eq!(fetched.len(), 1);
    shasums.assert_async().await;
}

#[tokio::test]
async fn plain_cached_fetch_honors_the_retry_policy() {
    let mut server = mockito::Server::new_async().await;
    let shasums = server
        .mock("GET", "/download/v1.2.3/SHASUMS256.txt")
        .with_status(500)
        .expect(3)
        .create_async()
        .await;
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/download/v1.2.3/SHASUMS256.txt", server.url());

    fetch_shasums_file_cached_with_retry(
        &client,
        &url,
        None,
        RetryOpts {
            retries: 2,
            min_timeout: std::time::Duration::ZERO,
            max_timeout: std::time::Duration::ZERO,
            ..RetryOpts::default()
        },
    )
    .await
    .expect_err("permanent failures exhaust the retry budget");

    shasums.assert_async().await;
}

#[tokio::test]
async fn plain_cached_fetch_does_not_keep_a_body_without_rows() {
    let mut server = mockito::Server::new_async().await;
    let error_page = server
        .mock("GET", "/download/v1.2.3/SHASUMS256.txt")
        .with_status(200)
        .with_body("<html>maintenance</html>\n")
        .expect(1)
        .create_async()
        .await;
    let shasums = server
        .mock("GET", "/download/v1.2.3/SHASUMS256.txt")
        .with_status(200)
        .with_body(format!("{}  file.tar.gz\n", "a".repeat(64)))
        .expect(1)
        .create_async()
        .await;
    let cache_dir = tempfile::tempdir().expect("create temp cache dir");
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/download/v1.2.3/SHASUMS256.txt", server.url());

    let mut row_counts = Vec::new();
    for _ in 0..3 {
        let items = fetch_shasums_file_cached(&client, &url, Some(cache_dir.path()))
            .await
            .expect("fetch the body");
        row_counts.push(items.len());
    }

    assert_eq!(row_counts, [0, 1, 1]);
    error_page.assert_async().await;
    shasums.assert_async().await;
}

#[tokio::test]
async fn plain_fetch_errors_do_not_show_mirror_credentials() {
    let server = mockito::Server::new_async().await;
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!(
        "http://user:hunter2@{}/download/v1.2.3/SHASUMS256.txt?token=hunter2",
        server.host_with_port(),
    );

    let error = fetch_shasums_file_cached(&client, &url, None).await
        .expect_err("the mirror has no such file");

    assert!(matches!(error, FetchShasumsFileError::StatusNotOk { .. }));
    let rendered = format!("{:?}", miette::Report::new(error));
    assert!(!rendered.contains("hunter2"), "{rendered}");
}

#[tokio::test]
async fn node_signature_errors_do_not_show_mirror_credentials() {
    let mut server = mockito::Server::new_async().await;
    let _shasums = server
        .mock("GET", "/download/v22.11.0/SHASUMS256.txt")
        .with_status(200)
        .with_body("not the signed body")
        .create_async()
        .await;
    let _signature = server
        .mock("GET", "/download/v22.11.0/SHASUMS256.txt.sig")
        .with_status(200)
        .with_body(node_22_11_0_signature())
        .create_async()
        .await;
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!(
        "http://user:hunter2@{}/download/v22.11.0/SHASUMS256.txt",
        server.host_with_port(),
    );

    let error = fetch_verified_node_shasums(&client, &url).await
        .expect_err("the signature is for another body");

    assert!(matches!(error, FetchVerifiedNodeShasumsError::SignatureInvalid { .. }));
    let rendered = format!("{:?}", miette::Report::new(error));
    assert!(!rendered.contains("hunter2"), "{rendered}");
}

#[tokio::test]
async fn plain_fetch_refuses_a_body_too_large_for_the_cache() {
    let mut server = mockito::Server::new_async().await;
    let shasums = server
        .mock("GET", "/download/v1.2.3/SHASUMS256.txt")
        .with_status(200)
        .with_body(vec![b'a'; MAX_SHASUMS_BYTES + 1])
        .expect(1)
        .create_async()
        .await;
    let cache_dir = tempfile::tempdir().expect("create temp cache dir");
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/download/v1.2.3/SHASUMS256.txt", server.url());

    let error = fetch_shasums_file_cached(&client, &url, Some(cache_dir.path()))
        .await
        .expect_err("refuse an oversized body");

    assert!(matches!(error, FetchShasumsFileError::TooLarge { .. }));
    shasums.assert_async().await;
}

#[tokio::test]
async fn authenticated_plain_fetch_ignores_and_preserves_the_url_cache() {
    let mut server = mockito::Server::new_async().await;
    let fresh_body =
        "be127be1d98cad94c56f46245d0f2de89934d300028694456861a6d5ac558bf3  fresh.tar.gz\n";
    let shasums = server
        .mock("GET", "/download/v1.2.3/SHASUMS256.txt")
        .match_header("authorization", "Bearer mirror-token")
        .with_status(200)
        .with_body(fresh_body)
        .expect(1)
        .create_async()
        .await;
    let cache_dir = tempfile::tempdir().expect("create temp cache dir");
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/download/v1.2.3/SHASUMS256.txt", server.url());
    let auth_headers =
        AuthHeaders::from_creds_map([(nerf_dart(&url), "Bearer mirror-token".to_string())]);
    let cached_body =
        "ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  cached.tar.gz\n";
    write_cached_shasums(
        Some(cache_dir.path()),
        ShasumsTrust::Unverified,
        &url,
        cached_body.as_bytes(),
    );

    let fetched = fetch_shasums_file_cached_with_auth_headers(
        &client,
        &url,
        Some(cache_dir.path()),
        &auth_headers,
        NO_RETRY,
    )
    .await
    .expect("fetch authenticated body");

    assert_eq!(fetched[0].file_name, "fresh.tar.gz");
    assert_eq!(
        read_cached_shasums(Some(cache_dir.path()), ShasumsTrust::Unverified, &url, None)
            .as_deref(),
        Some(cached_body),
    );
    shasums.assert_async().await;
}

#[tokio::test]
async fn authenticated_plain_fetch_reselects_auth_after_redirects() {
    let mut server = mockito::Server::new_async().await;
    let redirect = server
        .mock("GET", "/download/v1.2.3/SHASUMS256.txt")
        .match_header("authorization", "Bearer mirror-token")
        .with_status(302)
        .with_header("location", "/public/SHASUMS256.txt")
        .create_async()
        .await;
    let shasums = server
        .mock("GET", "/public/SHASUMS256.txt")
        .match_header("authorization", mockito::Matcher::Missing)
        .with_status(200)
        .with_body("ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  foo.tar.gz\n")
        .create_async()
        .await;
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/download/v1.2.3/SHASUMS256.txt", server.url());
    let auth_headers =
        AuthHeaders::from_creds_map([(nerf_dart(&url), "Bearer mirror-token".to_string())]);

    fetch_shasums_file_cached_with_auth_headers(&client, &url, None, &auth_headers, NO_RETRY)
        .await
        .expect("fetch redirected checksums");

    redirect.assert_async().await;
    shasums.assert_async().await;
}

#[tokio::test]
async fn auth_aware_plain_fetch_bypasses_cache_before_authenticated_redirect() {
    let mut server = mockito::Server::new_async().await;
    let redirect = server
        .mock("GET", "/public/SHASUMS256.txt")
        .match_header("authorization", mockito::Matcher::Missing)
        .with_status(302)
        .with_header("location", "/private/SHASUMS256.txt")
        .create_async()
        .await;
    let fresh_body =
        "be127be1d98cad94c56f46245d0f2de89934d300028694456861a6d5ac558bf3  fresh.tar.gz\n";
    let shasums = server
        .mock("GET", "/private/SHASUMS256.txt")
        .match_header("authorization", "Bearer mirror-token")
        .with_status(200)
        .with_body(fresh_body)
        .create_async()
        .await;
    let cache_dir = tempfile::tempdir().expect("create temp cache dir");
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/public/SHASUMS256.txt", server.url());
    let auth_headers = AuthHeaders::from_creds_map([(
        nerf_dart(&format!("{}/private/", server.url())),
        "Bearer mirror-token".to_string(),
    )]);
    let cached_body =
        "ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  cached.tar.gz\n";
    write_cached_shasums(
        Some(cache_dir.path()),
        ShasumsTrust::Unverified,
        &url,
        cached_body.as_bytes(),
    );

    let fetched = fetch_shasums_file_cached_with_auth_headers(
        &client,
        &url,
        Some(cache_dir.path()),
        &auth_headers,
        NO_RETRY,
    )
    .await
    .expect("fetch authenticated redirect instead of cached metadata");

    assert_eq!(fetched[0].file_name, "fresh.tar.gz");
    assert_eq!(
        read_cached_shasums(Some(cache_dir.path()), ShasumsTrust::Unverified, &url, None)
            .as_deref(),
        Some(cached_body),
    );
    redirect.assert_async().await;
    shasums.assert_async().await;
}

/// A pre-seeded verified entry whose persisted signature does not
/// verify is a miss: the cache directory is project-configurable, so a
/// verified hit must prove itself against the release keys on every
/// read. The refetched genuine pair then replaces the seeded one.
#[tokio::test]
async fn seeded_verified_cache_without_valid_signature_is_refetched() {
    use crate::disk_cache::{
        ShasumsTrust,
        write_cached_shasums,
    };

    let mut server = mockito::Server::new_async().await;
    let shasums = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt")
        .with_status(200)
        .with_body(NODE_22_11_0_SHASUMS)
        .expect(1)
        .create_async()
        .await;
    let signature = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt.sig")
        .with_status(200)
        .with_body(node_22_11_0_signature())
        .expect(1)
        .create_async()
        .await;
    let cache_dir = tempfile::tempdir().expect("create temp cache dir");
    let client = pnpm_network::ThrottledClient::new_for_installs();
    let url = format!("{}/download/release/v22.11.0/SHASUMS256.txt", server.url());
    write_cached_shasums(
        Some(cache_dir.path()),
        ShasumsTrust::Verified,
        &url,
        b"0000000000000000000000000000000000000000000000000000000000000000  node-v22.11.0-linux-x64.tar.gz\n",
    );
    write_cached_shasums(
        Some(cache_dir.path()),
        ShasumsTrust::Verified,
        &format!("{url}.sig"),
        b"not a signature",
    );

    let refetched =
        fetch_verified_node_shasums_file_cached(&client, &url, Some(cache_dir.path()), NO_RETRY)
            .await
            .expect("seeded entry rejected, genuine pair fetched");
    let cached =
        fetch_verified_node_shasums_file_cached(&client, &url, Some(cache_dir.path()), NO_RETRY)
            .await
            .expect("genuine pair now serves from the cache");

    assert_eq!(refetched, cached);
    assert!(
        refetched
            .iter()
            .any(|item| item.file_name == "node-v22.11.0-linux-x64.tar.gz"),
    );
    shasums.assert_async().await;
    signature.assert_async().await;
}

fn node_22_11_0_signature() -> Vec<u8> {
    use base64::{
        Engine,
        engine::general_purpose::STANDARD as BASE64_STANDARD,
    };

    BASE64_STANDARD.decode(NODE_22_11_0_SIGNATURE_B64).expect("valid base64")
}

// cspell:disable
const NODE_22_11_0_SHASUMS: &str = "\
1bbf7e632ea55eabf920e8e27bb3e73ca4923eca78a300e5767635e9b2c0c603  node-v22.11.0-aix-ppc64.tar.gz
de6cd4db461b6dc3b3eab31a36b58e30d8af074183bcb13ceca6fd162a579ba6  node-v22.11.0-arm64.msi
2e89afe6f4e3aa6c7e21c560d8a0453d84807e97850bbb819b998531a22bdfde  node-v22.11.0-darwin-arm64.tar.gz
c379a90c6aa605b74042a233ddcda4247b347ba5732007d280e44422cc8f9ecb  node-v22.11.0-darwin-arm64.tar.xz
668d30b9512137b5f5baeef6c1bb4c46efff9a761ba990a034fb6b28b9da2465  node-v22.11.0-darwin-x64.tar.gz
ab28d1784625d151e3f608a9412a009118f376118ed842ae643f8c2efdfb0af6  node-v22.11.0-darwin-x64.tar.xz
0d42dc3b3377f49e495976dc0e4f5c3a7ffb1d714050d2f247afdbbc0898dae5  node-v22.11.0-headers.tar.gz
7eddf759cd3d1a0113c1a0ac7c080e5c0e458bca34a064c62dc8ce613ff5efdd  node-v22.11.0-headers.tar.xz
27453f7a0dd6b9e6738f1f6ea6a09b102ec7aa484de1e39d6a1c3608ad47aa6a  node-v22.11.0-linux-arm64.tar.gz
6031d04b98f59ff0f7cb98566f65b115ecd893d3b7870821171708cdbaf7ae6e  node-v22.11.0-linux-arm64.tar.xz
f85ced095b17e2535859fd2a5641370c3fca12dd72147f93d2696e2909fe1e9d  node-v22.11.0-linux-armv7l.tar.gz
9de0fdcfb1cccbe03f72f939e4e6f03867aef3da8223f90606cd93757704dae0  node-v22.11.0-linux-armv7l.tar.xz
0532965a717d3996302a111703c007dac2763e01795730d488dadbc2fcfac2fa  node-v22.11.0-linux-ppc64le.tar.gz
d1d49d7d611b104b6d616e18ac439479d8296aa20e3741432de0e85f4735a81e  node-v22.11.0-linux-ppc64le.tar.xz
64f691400ffe3a84be930e0cb03607d0b95bef122a679f7893d8e2972e90c521  node-v22.11.0-linux-s390x.tar.gz
f474ed77d6b13d66d07589aee1c2b9175be4c1b165483e608ac1674643064a99  node-v22.11.0-linux-s390x.tar.xz
4f862bab52039835efbe613b532238b6e4dde98d139a34e6923193e073438b13  node-v22.11.0-linux-x64.tar.gz
83bf07dd343002a26211cf1fcd46a9d9534219aad42ee02847816940bf610a72  node-v22.11.0-linux-x64.tar.xz
8d658eda7699d580ccc268ca8a40ced5aeecef5bb4d19c4187e92eebac5d68ec  node-v22.11.0.pkg
24e5130fa7bc1eaab218a0c9cb05e03168fa381bb9e3babddc6a11f655799222  node-v22.11.0.tar.gz
bbf0297761d53aefda9d7855c57c7d2c272b83a7b5bad4fea9cb29006d8e1d35  node-v22.11.0.tar.xz
55b491f3d73fdacf8cf43a2199e824abadda2c43a94780310baa526dc1d679e2  node-v22.11.0-win-arm64.7z
b9ff5a6b6ffb68a0ffec82cc5664ed48247dabbd25ee6d129facd2f65a8ca80d  node-v22.11.0-win-arm64.zip
d2a4fadb1f5e4abc634b6ac16c44cae7c73ffc3dbfe8b92b011d85f2df90f6c1  node-v22.11.0-win-x64.7z
905373a059aecaf7f48c1ce10ffbd5334457ca00f678747f19db5ea7d256c236  node-v22.11.0-win-x64.zip
ca0a274f1edc90005b1dc7ec22ec55dad1acc21320bc0be853065d69db2a5152  node-v22.11.0-win-x86.7z
700e0b1bcaca8b1a04c929ce29b0f07e099b4a34a7facab74fda71764d16f71c  node-v22.11.0-win-x86.zip
9eea480bd30c98ae11a97cb89a9278235cbbbd03c171ee5e5198bd86b7965b4b  node-v22.11.0-x64.msi
ab19f02c4b0d9f578928b67d2a652496aa31729a8cc9771ffc9cc6d3b8afe7e3  node-v22.11.0-x86.msi
b4e5e2821aeb518c0c55f02d4fcd9182c57f97bcce50341998333dba38e34ea4  win-arm64/node.exe
ad65afe5b192644fec9d599c77f0e38a8421d0d7ad2389679882a288c8df444b  win-arm64/node.lib
0861cf0f1ff6135a21eb26279fc6a6f7dc9d9c0ac926a17553f387c32945eea5  win-arm64/node_pdb.7z
f35c2d1a967080b0a1e288b891cb9300a04d0b90042bac8c965c9ebcfc3749bf  win-arm64/node_pdb.zip
7447c4ece014aa41fb2ff866c993c708e5a8213a00913cc2ac5049ea3ffc230d  win-x64/node.exe
3581a06b68c4584d146372113eaa8c4d102127222e5041195ba38f185eef419c  win-x64/node.lib
171d80aeedbe43bd70b3539de6f845a359d8dd97a684df2cbb4f49d8946f4991  win-x64/node_pdb.7z
7c3fa0149b17d9ff4b5af2f3e19e768b6ab684a9dd8dcf35ea204a90d3f56903  win-x64/node_pdb.zip
e54a4559dafd56562a45b50000831d28ee2f7f1ac4ff98b38165871f31f64ab8  win-x86/node.exe
45399070d1d247cf223d12e80d3e638635af24d2f7a4714bc8e38a6a918f162a  win-x86/node.lib
a78040dbb0e7296eebe90c235091ee46a8a01587a226bf4e5a01f5b399e153d7  win-x86/node_pdb.7z
9fb300178536e8243ad55207ee85990731e77299c9e670cec0b54e10dc971713  win-x86/node_pdb.zip
";

const NODE_22_11_0_SIGNATURE_B64: &str = concat!(
    "iQIzBAABCAAdFiEEyC+jrhy+3Gvka5NgxDzsRcF6uTwFAmcg6xUACgkQxDzsRcF6",
    "uTyvgg/+J2t1XkjQGIKUiZVKbdWcct6x4F9RblpmlVV4ZMG9F6yMyM4i1znFPCok",
    "35gCi/gQcF0wR2pE2cpmUEqYFObPf7x7/CEcraZEEqvdve/0r3tBjwUr7MjQXm3",
    "B3TtPjo6S2f5CfzU+WhvdQrly/Bzlv7bPeGLDp+IKYN/MBDqDqBePs5i5l/Ka2z",
    "mEwxKu1dAt8/0n+3xNoTtlWSO5zURRZeztn0cx7pHFc4emsLJe7HKgswAaWmF0N",
    "N+8Rj6efbn//TxLm9LGlLkQGcqwfUmnjwsN7u+4CWRH8Bku2FmnmZLYLJVMjJa4",
    "mgODI/AtcbuhYxtC2lN/FIZ+/inKWbmh7j2VwqBkz7yc9yATcqWrLbXVlsD/+E4",
    "4vXtJUPMQCB9M05m1i28isxWEYf6UssKEgB2lHCXsDyYYtH7X6GwznKybnkhWvF",
    "tKloNwHBgw0ox1wI+uNF5UpI63HlVK3vADFhgwBQ1aOoPPMacefw0xAKwex40Vf",
    "sntaLBDaGoY454t2xYn7qPCJNtq4fi6CScJqHK3RRH13E17Tk7lfc8IxUY4UwIr",
    "eIR0oPv1dAmmuCJqLvCJ/mQ0fDzTKPB+1f5d1BPXXBetcHdsZHsRiEbz1R5xzOT",
    "+meX1EoRTSZliUd/NGx7F9MwzpHrxfEDTJCHbtGwwyfbc6WuzCfRR14riE/g=",
);
// cspell:enable
