//! Deno release reader for [`crate::DenoResolver`].
//!
//! Each Deno release publishes a `deno-<triple>.zip` per platform plus a
//! sibling `<asset>.sha256sum` text file with the hex-encoded SHA-256.
//! The checksum files are read from their download URLs, because GitHub's
//! API limits how many release lists an address can request.
//!
//! `dl.deno.land` is no substitute for the GitHub downloads: it serves
//! archives with other checksums for the same version.

use std::sync::Arc;

use base64::{
    Engine,
    engine::general_purpose::STANDARD as BASE64_STANDARD,
};
use derive_more::{
    Display,
    Error,
};
use futures_util::future::try_join_all;
use miette::Diagnostic;
use pnpm_lockfile::{
    BinaryArchive,
    BinaryResolution,
    BinarySpec,
    LockfileResolution,
    PlatformAssetResolution,
    PlatformAssetTarget,
};
use pnpm_network::ThrottledClient;
use ssri::Integrity;

/// Errors raised by the asset enumerator. Surfaced through
/// [`DenoResolverError::ReadAssets`](crate::DenoResolverError::ReadAssets).
#[derive(Debug, Display, Error, Diagnostic)]
pub enum ReadDenoAssetsError {
    #[display("No assets found for Deno v{version}")]
    #[diagnostic(code(ERR_PNPM_DENO_MISSING_ASSETS))]
    MissingAssets {
        #[error(not(source))]
        version: String,
    },

    #[display("Failed to GET sha256 at {url}")]
    #[diagnostic(code(ERR_PNPM_DENO_GITHUB_FAILURE))]
    GithubFailure {
        url: String,
        #[error(source)]
        error: Arc<reqwest::Error>,
    },

    #[display("Failed to GET sha256 at {url} (status: {status})")]
    #[diagnostic(code(ERR_PNPM_DENO_GITHUB_FAILURE))]
    GithubStatus { url: String, status: u16 },

    #[display("No SHA256 in {url}")]
    #[diagnostic(code(ERR_PNPM_DENO_PARSE_HASH))]
    ParseHash {
        #[error(not(source))]
        url: String,
    },

    #[display("Failed to parse integrity for {url}")]
    #[diagnostic(code(ERR_PNPM_DENO_PARSE_HASH))]
    Integrity {
        url: String,
        #[error(source)]
        error: Arc<ssri::Error>,
    },
}

/// Where Deno's releases are downloaded from.
pub const DENO_DOWNLOAD_URL: &str = "https://github.com/denoland/deno/releases/download";

/// A platform build a Deno release can ship.
struct DenoBuild {
    triple: &'static str,
    os: &'static str,
    cpus: &'static [&'static str],
}

const DENO_BUILDS: &[DenoBuild] = &[
    DenoBuild { triple: "aarch64-apple-darwin", os: "darwin", cpus: &["arm64"] },
    DenoBuild { triple: "aarch64-pc-windows-msvc", os: "win32", cpus: &["arm64"] },
    DenoBuild { triple: "aarch64-unknown-linux-gnu", os: "linux", cpus: &["arm64"] },
    DenoBuild { triple: "x86_64-apple-darwin", os: "darwin", cpus: &["x64"] },
    // Windows on ARM runs x64 binaries under emulation.
    DenoBuild { triple: "x86_64-pc-windows-msvc", os: "win32", cpus: &["x64", "arm64"] },
    DenoBuild { triple: "x86_64-unknown-linux-gnu", os: "linux", cpus: &["x64"] },
];

/// The builds the `v{version}` release under `download_url` ships, sorted by
/// URL so the lockfile stays diff-stable across runs. A build the release has
/// no checksum file for is left out.
pub async fn read_deno_assets(
    http_client: &ThrottledClient,
    download_url: &str,
    version: &str,
) -> Result<Vec<PlatformAssetResolution>, ReadDenoAssetsError> {
    let release_url = format!("{download_url}/v{version}");
    let reads = DENO_BUILDS.iter().map(|build| asset_resolution(http_client, &release_url, build));
    let mut variants: Vec<_> = try_join_all(reads).await?
        .into_iter()
        .flatten()
        .collect();
    if variants.is_empty() {
        return Err(ReadDenoAssetsError::MissingAssets { version: version.to_string() });
    }
    variants.sort_by(|a, b| variant_url(a).cmp(variant_url(b)));
    Ok(variants)
}

/// The download of `build`, with the integrity read from the `.sha256sum`
/// file beside it. `None` when the release has no such file.
async fn asset_resolution(
    http_client: &ThrottledClient,
    release_url: &str,
    build: &DenoBuild,
) -> Result<Option<PlatformAssetResolution>, ReadDenoAssetsError> {
    let url = format!("{release_url}/deno-{}.zip", build.triple);
    let checksum_url = format!("{url}.sha256sum");
    let Some(sha256) = fetch_sha256(http_client, &checksum_url).await? else {
        return Ok(None);
    };
    // `extract_sha256` only yields 64 hex digits, so this fails only if its
    // validation is loosened.
    let hex_bytes = decode_hex(&sha256)
        .ok_or_else(|| ReadDenoAssetsError::ParseHash { url: checksum_url.clone() })?;
    let integrity: Integrity = format!("sha256-{}", BASE64_STANDARD.encode(hex_bytes))
        .parse()
        .map_err(|error| ReadDenoAssetsError::Integrity {
            url: checksum_url,
            error: Arc::new(error),
        })?;
    let binary = BinaryResolution {
        url,
        integrity,
        bin: BinarySpec::Single(deno_bin_path(build.os).to_string()),
        archive: BinaryArchive::Zip,
        prefix: None,
    };
    let targets = build.cpus
        .iter()
        .map(|cpu| PlatformAssetTarget {
            os: build.os.to_string(),
            cpu: (*cpu).to_string(),
            libc: None,
        })
        .collect();
    Ok(Some(PlatformAssetResolution { resolution: LockfileResolution::Binary(binary), targets }))
}

fn variant_url(variant: &PlatformAssetResolution) -> &str {
    match &variant.resolution {
        LockfileResolution::Binary(binary) => binary.url.as_str(),
        _ => "",
    }
}

/// The hash in the checksum file at `url`, or `None` when there is no such
/// file.
async fn fetch_sha256(
    http_client: &ThrottledClient,
    url: &str,
) -> Result<Option<String>, ReadDenoAssetsError> {
    let response = http_client
        .acquire_for_url(url)
        .await
        .map_err(|error| ReadDenoAssetsError::GithubFailure {
            url: url.to_string(),
            error: Arc::new(error),
        })?
        .get(url)
        .send()
        .await
        .map_err(|error| ReadDenoAssetsError::GithubFailure {
            url: url.to_string(),
            error: Arc::new(error),
        })?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(ReadDenoAssetsError::GithubStatus {
            url: url.to_string(),
            status: response.status().as_u16(),
        });
    }
    let body = response
        .text()
        .await
        .map_err(|error| ReadDenoAssetsError::GithubFailure {
            url: url.to_string(),
            error: Arc::new(error),
        })?;
    extract_sha256(&body)
        .map(Some)
        .ok_or_else(|| ReadDenoAssetsError::ParseHash { url: url.to_string() })
}

/// Lift a 64-character hex string out of an arbitrary body, matching
/// `[a-f0-9]{64}` case-insensitively.
fn extract_sha256(body: &str) -> Option<String> {
    let bytes = body.as_bytes();
    bytes
        .windows(64)
        .find(|window| window.iter().all(u8::is_ascii_hexdigit))
        .map(String::from_utf8_lossy)
        .map(|from_utf8_lossy| from_utf8_lossy.to_ascii_lowercase())
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(hex.get(index..index + 2)?, 16).ok())
        .collect()
}

fn deno_bin_path(os: &str) -> &'static str {
    if os == "win32" { "deno.exe" } else { "deno" }
}

#[cfg(test)]
mod tests;
