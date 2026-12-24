//! What an SBOM says about a tool: a dependency whose lockfile key has a tool
//! protocol, such as `gh-release:`, and that is no npm package.

use super::metadata::{
    integrity_string,
    url_without_credentials,
};
use miette::{
    IntoDiagnostic,
    WrapErr,
};
use pnpm_github_releases::{
    GITHUB_DOWNLOAD_URL,
    ReleaseDownload,
};
use pnpm_lockfile::{
    LockfileResolution,
    PkgNameVerPeer,
    PlatformAssetResolution,
    PlatformAssetTarget,
};
use pnpm_release_record::Purl;

/// The file one or more platforms install a component from.
pub(super) struct PlatformDownload {
    pub(super) url: String,
    pub(super) integrity: Option<String>,
    /// The platforms, such as `linux-x64, linux-arm64`.
    pub(super) platforms: String,
}

/// The variant of a resolution that records a single one, which is then the
/// component's only download. Any other resolution is returned as it is.
pub(super) fn sole_variant(resolution: &LockfileResolution) -> &LockfileResolution {
    match resolution {
        LockfileResolution::Variations(variations) => match variations.variants.as_slice() {
            [variant] => &variant.resolution,
            _ => resolution,
        },
        _ => resolution,
    }
}

/// The purl of the tool `key` names, or `None` when `key` names no tool.
///
/// A crate has a `cargo` purl. Any other tool is identified by where its
/// downloads come from: a `github` purl when they are all files of one GitHub
/// release, or else a `generic` one.
pub(super) fn tool_purl(
    key: &PkgNameVerPeer,
    version: &str,
    resolution: Option<&LockfileResolution>,
) -> miette::Result<Option<String>> {
    if !key.suffix.prefix().is_tool() {
        return Ok(None);
    }
    let purl = if let Some(crate_version) = key.suffix.crate_version() {
        Purl::cargo(&key.name.to_string(), crate_version)
    } else if let Some(release) = resolution.and_then(github_release) {
        Purl::github(&release.repository, &release.tag)
    } else {
        Purl::generic(&generic_name(key), version)
    };
    let purl = purl
        .into_diagnostic()
        .wrap_err_with(|| format!(r#"Cannot describe tool "{key}""#))?;
    Ok(Some(purl.to_string()))
}

/// The tool's own name, which an `aqua:` tool's alias need not be.
fn generic_name(key: &PkgNameVerPeer) -> String {
    match key.suffix.registry_tool() {
        Some((tool, _)) => tool
            .rsplit('/')
            .next()
            .unwrap_or(tool)
            .to_string(),
        None => key.name.to_string(),
    }
}

/// The GitHub release that every download of `resolution` is a file of.
fn github_release(resolution: &LockfileResolution) -> Option<ReleaseDownload> {
    let mut releases = match resolution {
        LockfileResolution::Variations(variations) => variations.variants
            .iter()
            .map(|variant| release_download(&variant.resolution))
            .collect::<Option<Vec<_>>>()?,
        _ => vec![release_download(resolution)?],
    };
    let release = releases.pop()?;
    releases
        .iter()
        .all(|other| other.repository == release.repository && other.tag == release.tag)
        .then_some(release)
}

fn release_download(resolution: &LockfileResolution) -> Option<ReleaseDownload> {
    let LockfileResolution::Binary(binary) = resolution else {
        return None;
    };
    let path = binary.url.strip_prefix(GITHUB_DOWNLOAD_URL)?.strip_prefix('/')?;
    ReleaseDownload::from_path(path)
}

/// Every platform's download of a resolution that has one for each.
pub(super) fn platform_downloads(resolution: &LockfileResolution) -> Vec<PlatformDownload> {
    let LockfileResolution::Variations(variations) = resolution else {
        return Vec::new();
    };
    variations.variants
        .iter()
        .filter_map(platform_download)
        .collect()
}

fn platform_download(variant: &PlatformAssetResolution) -> Option<PlatformDownload> {
    let LockfileResolution::Binary(binary) = &variant.resolution else {
        return None;
    };
    let platforms: Vec<String> = variant.targets
        .iter()
        .map(platform_name)
        .collect();
    Some(PlatformDownload {
        url: url_without_credentials(&binary.url)?.to_string(),
        integrity: integrity_string(&variant.resolution),
        platforms: platforms.join(", "),
    })
}

fn platform_name(target: &PlatformAssetTarget) -> String {
    let PlatformAssetTarget { os, cpu, libc } = target;
    match libc {
        Some(libc) => format!("{os}-{cpu}-{libc}"),
        None => format!("{os}-{cpu}"),
    }
}
