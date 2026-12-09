//! Asset enumerator for [`crate::RustupResolver`].
//!
//! Each rustup release publishes `rustup-init` (or `rustup-init.exe` on
//! Windows) per target triple, alongside a `.sha256` file with the hex-encoded
//! SHA-256 digest.

use base64::{
    Engine,
    engine::general_purpose::STANDARD as BASE64_STANDARD,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_lockfile::{
    BinaryArchive,
    BinaryResolution,
    BinarySpec,
    LockfileResolution,
    PlatformAssetResolution,
    PlatformAssetTarget,
    PlatformSelector,
};
use pnpm_network::ThrottledClient;
use ssri::Integrity;
use std::{
    collections::BTreeMap,
    sync::Arc,
};
use tokio::task::JoinSet;

/// Supported `(os, cpu, libc)` targets and their Rust host triples.
const RUSTUP_TARGETS: &[(&str, &str, Option<&str>, &str)] = &[
    ("linux", "x64", None, "x86_64-unknown-linux-gnu"),
    ("linux", "arm64", None, "aarch64-unknown-linux-gnu"),
    ("linux", "x64", Some("musl"), "x86_64-unknown-linux-musl"),
    ("linux", "arm64", Some("musl"), "aarch64-unknown-linux-musl"),
    ("darwin", "x64", None, "x86_64-apple-darwin"),
    ("darwin", "arm64", None, "aarch64-apple-darwin"),
    ("win32", "x64", None, "x86_64-pc-windows-msvc"),
    ("win32", "arm64", None, "aarch64-pc-windows-msvc"),
];

/// Errors raised when enumerating rustup release assets.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum ReadRustupAssetsError {
    #[display("No assets found for rustup {version}")]
    #[diagnostic(code(ERR_PNPM_RUSTUP_MISSING_ASSETS))]
    MissingAssets {
        #[error(not(source))]
        version: String,
    },

    #[display("Failed to GET sha256 at {url}")]
    #[diagnostic(code(ERR_PNPM_RUSTUP_FETCH_FAILURE))]
    FetchFailure {
        url: String,
        #[error(source)]
        error: Arc<reqwest::Error>,
    },

    #[display("Failed to GET sha256 at {url} (status: {status})")]
    #[diagnostic(code(ERR_PNPM_RUSTUP_FETCH_FAILURE))]
    FetchStatus { url: String, status: u16 },

    #[display("No SHA256 in {url}")]
    #[diagnostic(code(ERR_PNPM_RUSTUP_PARSE_HASH))]
    ParseHash {
        #[error(not(source))]
        url: String,
    },

    #[display("Failed to parse integrity for {url}")]
    #[diagnostic(code(ERR_PNPM_RUSTUP_PARSE_HASH))]
    Integrity {
        url: String,
        #[error(source)]
        error: Arc<ssri::Error>,
    },
}

/// Fetch per-platform [`PlatformAssetResolution`] entries for `rustup`
/// `version` from `dist_server`, filtered to `platforms` when provided.
pub(crate) async fn read_rustup_assets(
    http_client: &Arc<ThrottledClient>,
    dist_server: &str,
    version: &str,
    platforms: Option<&[PlatformSelector]>,
) -> Result<Vec<PlatformAssetResolution>, ReadRustupAssetsError> {
    let base = dist_server.trim_end_matches('/');
    let mut set = JoinSet::new();
    for target in selected_targets(platforms) {
        let client = Arc::clone(http_client);
        let base = base.to_string();
        let version = version.to_string();
        set.spawn(async move { fetch_target_variant(&client, &base, &version, target).await });
    }
    let mut variants = collect_variants(&mut set).await?;
    if variants.is_empty() {
        return Err(ReadRustupAssetsError::MissingAssets { version: version.to_string() });
    }
    variants.sort_by(|left, right| variant_url(left).cmp(variant_url(right)));
    Ok(variants)
}

async fn fetch_target_variant(
    client: &ThrottledClient,
    base: &str,
    version: &str,
    (os, cpu, libc, triple): (&str, &str, Option<&str>, &str),
) -> Result<Option<PlatformAssetResolution>, ReadRustupAssetsError> {
    let exe_suffix = if os == "win32" { ".exe" } else { "" };
    let url = format!("{base}/rustup/archive/{version}/{triple}/rustup-init{exe_suffix}");
    let Some(integrity) = fetch_integrity(client, &format!("{url}.sha256")).await? else {
        return Ok(None);
    };
    let bin_name = format!("rustup{exe_suffix}");
    let resolution = LockfileResolution::Binary(BinaryResolution {
        url,
        integrity,
        bin: BinarySpec::Map(BTreeMap::from([("rustup".to_string(), bin_name)])),
        archive: BinaryArchive::File,
        prefix: None,
    });
    Ok(Some(PlatformAssetResolution {
        targets: vec![PlatformAssetTarget {
            os: os.to_string(),
            cpu: cpu.to_string(),
            libc: libc.map(str::to_string),
        }],
        resolution,
    }))
}

async fn collect_variants(
    set: &mut JoinSet<Result<Option<PlatformAssetResolution>, ReadRustupAssetsError>>,
) -> Result<Vec<PlatformAssetResolution>, ReadRustupAssetsError> {
    let mut variants = Vec::new();
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(Ok(Some(variant))) => variants.push(variant),
            Ok(Ok(None)) => continue,
            Ok(Err(error)) => return Err(error),
            Err(_) => continue,
        }
    }
    Ok(variants)
}

fn selected_targets(
    platforms: Option<&[PlatformSelector]>,
) -> Vec<(&'static str, &'static str, Option<&'static str>, &'static str)> {
    RUSTUP_TARGETS
        .iter()
        .copied()
        .filter(|&(os, cpu, libc, _)| match platforms {
            None => true,
            Some(selectors) => {
                selectors.iter().any(|selector| selector_matches(selector, os, cpu, libc))
            }
        })
        .collect()
}

fn selector_matches(selector: &PlatformSelector, os: &str, cpu: &str, libc: Option<&str>) -> bool {
    selector.os == os
        && selector.cpu == cpu
        && match (libc, selector.libc.as_deref()) {
            (None, None | Some("glibc")) => true,
            (Some(target_libc), Some(selected_libc)) => target_libc == selected_libc,
            _ => false,
        }
}

fn variant_url(variant: &PlatformAssetResolution) -> &str {
    match &variant.resolution {
        LockfileResolution::Binary(binary) => &binary.url,
        _ => "",
    }
}

async fn fetch_integrity(
    http_client: &ThrottledClient,
    sha_url: &str,
) -> Result<Option<Integrity>, ReadRustupAssetsError> {
    let fetch_failed = |error| ReadRustupAssetsError::FetchFailure {
        url: sha_url.to_string(),
        error: Arc::new(error),
    };
    let response = http_client
        .acquire_for_url(sha_url)
        .await
        .map_err(fetch_failed)?
        .get(sha_url)
        .send()
        .await
        .map_err(fetch_failed)?;
    let status = response.status();
    if status.as_u16() == 404 {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(ReadRustupAssetsError::FetchStatus {
            url: sha_url.to_string(),
            status: status.as_u16(),
        });
    }
    let body = response.text().await.map_err(fetch_failed)?;
    parse_sha256_integrity(sha_url, &body).map(Some)
}

fn parse_sha256_integrity(sha_url: &str, body: &str) -> Result<Integrity, ReadRustupAssetsError> {
    let hex = body
        .split_whitespace()
        .next()
        .filter(|token| token.len() == 64)
        .filter(|token| token.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| ReadRustupAssetsError::ParseHash { url: sha_url.to_string() })?;
    let bytes = hex_to_bytes(hex)
        .ok_or_else(|| ReadRustupAssetsError::ParseHash { url: sha_url.to_string() })?;
    let encoded = format!("sha256-{}", BASE64_STANDARD.encode(bytes));
    encoded
        .parse::<Integrity>()
        .map_err(|error| ReadRustupAssetsError::Integrity {
            url: sha_url.to_string(),
            error: Arc::new(error),
        })
}

fn hex_to_bytes(hex: &str) -> Option<Vec<u8>> {
    let (chunks, remainder) = hex.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let mut bytes = Vec::with_capacity(chunks.len());
    for pair in chunks {
        let pair_str = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(pair_str, 16).ok()?);
    }
    Some(bytes)
}
