use pnpm_network::{
    RetryOpts,
    ThrottledClient,
};
use pretty_assertions::assert_eq;

use super::{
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

const SHASUMS: &str =
    "ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  bun-linux-x64.zip\n";

const NO_BACKOFF: RetryOpts = RetryOpts {
    retries: 1,
    factor: 1,
    min_timeout: std::time::Duration::ZERO,
    max_timeout: std::time::Duration::ZERO,
};

#[tokio::test]
async fn a_cached_checksum_list_is_not_downloaded_again() {
    let mut server = mockito::Server::new_async().await;
    let shasums = server
        .mock("GET", "/bun/bun-v1.2.3/SHASUMS256.txt")
        .with_status(200)
        .with_body(SHASUMS)
        .expect(1)
        .create_async()
        .await;
    let mirror = format!("{}/bun", server.url());
    let cache_dir = tempfile::tempdir().expect("create a cache directory");
    let client = ThrottledClient::new_for_installs();

    let fetched =
        read_bun_assets(&client, Some(&mirror), Some(cache_dir.path()), NO_BACKOFF, "1.2.3")
            .await
            .expect("fetch the list");
    let cached =
        read_bun_assets(&client, Some(&mirror), Some(cache_dir.path()), NO_BACKOFF, "1.2.3")
            .await
            .expect("read the list from the cache");

    assert_eq!(fetched.len(), 1);
    assert_eq!(fetched, cached);
    shasums.assert_async().await;
}

#[tokio::test]
async fn a_failed_checksum_list_download_is_retried() {
    let mut server = mockito::Server::new_async().await;
    let failure = server
        .mock("GET", "/bun/bun-v1.2.3/SHASUMS256.txt")
        .with_status(500)
        .expect(1)
        .create_async()
        .await;
    let shasums = server
        .mock("GET", "/bun/bun-v1.2.3/SHASUMS256.txt")
        .with_status(200)
        .with_body(SHASUMS)
        .expect(1)
        .create_async()
        .await;
    let mirror = format!("{}/bun", server.url());

    let variants = read_bun_assets(
        &ThrottledClient::new_for_installs(),
        Some(&mirror),
        None,
        NO_BACKOFF,
        "1.2.3",
    )
    .await
    .expect("the retry fetches the list");

    assert_eq!(variants.len(), 1);
    failure.assert_async().await;
    shasums.assert_async().await;
}
