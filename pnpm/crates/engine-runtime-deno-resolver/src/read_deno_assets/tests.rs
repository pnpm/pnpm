use pnpm_lockfile::{
    LockfileResolution,
    PlatformAssetResolution,
};
use pnpm_network::ThrottledClient;
use pretty_assertions::assert_eq;

use super::{
    ReadDenoAssetsError,
    extract_sha256,
    read_deno_assets,
};

const LINUX_ASSET: &str = "deno-x86_64-unknown-linux-gnu.zip";
const WINDOWS_ASSET: &str = "deno-x86_64-pc-windows-msvc.zip";

async fn mock_checksum(
    server: &mut mockito::ServerGuard,
    asset: &str,
    status: usize,
    body: &str,
) -> mockito::Mock {
    server
        .mock("GET", format!("/v2.9.10/{asset}.sha256sum").as_str())
        .with_status(status)
        .with_body(body)
        .create_async()
        .await
}

async fn read(
    server: &mockito::ServerGuard,
) -> Result<Vec<PlatformAssetResolution>, ReadDenoAssetsError> {
    read_deno_assets(&ThrottledClient::new_for_installs(), &server.url(), "2.9.10").await
}

async fn server_without_assets() -> mockito::ServerGuard {
    let mut server = mockito::Server::new_async().await;
    server
        .mock("GET", mockito::Matcher::Any)
        .with_status(404)
        .expect_at_least(0)
        .create_async()
        .await;
    server
}

#[tokio::test]
async fn reads_the_builds_a_release_has_checksums_for() {
    let mut server = server_without_assets().await;
    let linux_checksum = format!("{}  {LINUX_ASSET}\n", "00".repeat(32));
    mock_checksum(&mut server, LINUX_ASSET, 200, &linux_checksum).await;
    let windows_checksum = format!(
        "\r\nAlgorithm : SHA256\r\nHash      : {}\r\nPath      : C:\\{WINDOWS_ASSET}\r\n",
        "FF".repeat(32),
    );
    mock_checksum(&mut server, WINDOWS_ASSET, 200, &windows_checksum).await;

    let variants = read(&server).await.expect("read the release");

    let summary: Vec<_> = variants
        .iter()
        .map(|variant| {
            let LockfileResolution::Binary(binary) = &variant.resolution else {
                panic!("expected a binary resolution");
            };
            let targets: Vec<_> = variant.targets
                .iter()
                .map(|target| (target.os.as_str(), target.cpu.as_str(), target.libc.as_deref()))
                .collect();
            (binary.url.clone(), binary.integrity.to_string(), targets)
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (
                format!("{}/v2.9.10/{WINDOWS_ASSET}", server.url()),
                format!("sha256-{}8=", "/".repeat(42)),
                vec![("win32", "x64", None), ("win32", "arm64", None)],
            ),
            (
                format!("{}/v2.9.10/{LINUX_ASSET}", server.url()),
                format!("sha256-{}=", "A".repeat(43)),
                vec![("linux", "x64", None)],
            ),
        ],
    );
}

#[tokio::test]
async fn a_release_without_checksums_has_no_assets() {
    let server = server_without_assets().await;

    let error = read(&server).await.expect_err("the release has no assets");

    assert!(matches!(error, ReadDenoAssetsError::MissingAssets { .. }), "{error:?}");
}

/// Leaving the build out would lock a release without a platform it ships.
#[tokio::test]
async fn a_refused_checksum_request_fails_the_read() {
    let mut server = server_without_assets().await;
    let linux_checksum = format!("{}  {LINUX_ASSET}\n", "00".repeat(32));
    mock_checksum(&mut server, LINUX_ASSET, 200, &linux_checksum).await;
    mock_checksum(&mut server, WINDOWS_ASSET, 403, "").await;

    let error = read(&server).await.expect_err("the request was refused");

    assert!(matches!(error, ReadDenoAssetsError::GithubStatus { status: 403, .. }), "{error:?}");
}

#[test]
fn extract_sha256_lifts_first_hex_run() {
    let body = "ED52239294AD517FBE91A268146D5D2AA8A17D2D62D64873E43219078BA71C4E  deno.zip";
    let hash = extract_sha256(body).unwrap();
    assert_eq!(hash, "ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e");
}

#[test]
fn extract_sha256_none_when_missing() {
    assert!(extract_sha256("no hashes here").is_none());
}
