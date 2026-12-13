use pnpm_crypto_shasums_file::FetchVerifiedBunShasumsError;
use pnpm_network::{
    RetryOpts,
    ThrottledClient,
};
use pretty_assertions::assert_eq;

use super::{
    ReadBunAssetsError,
    parse_asset_name,
    read_bun_assets,
    release_base,
};

#[test]
fn parses_apple_silicon_zip() {
    let parsed = parse_asset_name("bun-darwin-aarch64.zip").unwrap();
    assert_eq!(parsed.platform, "darwin");
    assert_eq!(parsed.arch, "arm64");
    assert!(!parsed.musl);
}

#[test]
fn parses_linux_musl_zip() {
    let parsed = parse_asset_name("bun-linux-x64-musl.zip").unwrap();
    assert_eq!(parsed.platform, "linux");
    assert_eq!(parsed.arch, "x64");
    assert!(parsed.musl);
}

#[test]
fn parses_windows_zip() {
    let parsed = parse_asset_name("bun-windows-x64.zip").unwrap();
    assert_eq!(parsed.platform, "win32");
    assert_eq!(parsed.arch, "x64");
    assert!(!parsed.musl);
}

#[test]
fn ignores_unrelated_assets() {
    assert!(parse_asset_name("SHASUMS256.txt").is_none());
    assert!(parse_asset_name("bun-linux.zip").is_none());
    assert!(parse_asset_name("bun-linux-x64.tar.gz").is_none());
}

/// A release's checksums and its assets share one base, so both move
/// with the host.
#[test]
fn a_release_is_laid_out_the_same_under_a_mirror() {
    assert_eq!(
        release_base(None, "1.2.3"),
        "https://github.com/oven-sh/bun/releases/download/bun-v1.2.3",
    );
    assert_eq!(
        release_base(Some("https://mirror.example.test/bun"), "1.2.3"),
        "https://mirror.example.test/bun/bun-v1.2.3",
    );
    assert_eq!(
        release_base(Some("https://mirror.example.test/bun/"), "1.2.3"),
        "https://mirror.example.test/bun/bun-v1.2.3",
    );
}

#[tokio::test]
async fn a_release_bun_did_not_sign_is_refused() {
    let mut server = mockito::Server::new_async().await;
    let _unsigned = server
        .mock("GET", "/bun/bun-v1.2.3/SHASUMS256.txt.asc")
        .with_status(200)
        .with_body("43dfc0de596eef971f57cce6926c1df0ae96841545ac45a7dd1bf1ffe7abc2b8  bun-darwin-aarch64.zip\n")
        .create_async()
        .await;
    let mirror = format!("{}/bun", server.url());

    let err = read_bun_assets(
        &ThrottledClient::new_for_installs(),
        Some(&mirror),
        None,
        RetryOpts { retries: 0, ..RetryOpts::default() },
        "1.2.3",
    )
    .await
    .expect_err("there is no signature to verify");

    assert!(matches!(
        err,
        ReadBunAssetsError::FetchVerifiedShasums(
            FetchVerifiedBunShasumsError::SignatureUnreadable { .. },
        ),
    ));
}
