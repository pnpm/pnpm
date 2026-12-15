use pnpm_network::{
    AuthHeaders,
    RetryOpts,
    nerf_dart,
};
use pretty_assertions::assert_eq;

use super::{
    NODE_22_11_0_SHASUMS,
    node_22_11_0_signature,
};
use crate::{
    fetch_verified_node_shasums_file_cached,
    fetch_verified_node_shasums_file_cached_with_auth_headers,
    parse_shasums_file,
};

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
