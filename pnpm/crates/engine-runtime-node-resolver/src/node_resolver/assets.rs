use super::NodeResolverError;
use crate::{
    get_node_artifact_address::{
        GetNodeArtifactAddressOptions,
        get_node_artifact_address,
    },
    normalize_arch::node_major,
};
use pnpm_crypto_shasums_file::{
    FetchShasumsFileError,
    FetchVerifiedNodeShasumsError,
    ShasumsFileItem,
    fetch_shasums_file_cached_with_retry,
    fetch_shasums_file_with_auth_headers,
    fetch_verified_node_shasums_file_cached,
    fetch_verified_node_shasums_file_with_auth_headers,
};
use pnpm_lockfile::{
    BinaryArchive,
    BinaryResolution,
    BinarySpec,
    LockfileResolution,
    PlatformAssetResolution,
    PlatformAssetTarget,
};
use pnpm_network::{
    AuthHeaders,
    RetryOpts,
    ThrottledClient,
};
use ssri::Integrity;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::Arc,
};

/// The musl assets `unofficial_mirror` publishes for `version`, or an
/// empty list when that release has no musl builds.
///
/// A release the mirror never built answers 404, and that is the only
/// failure this tolerates. Every other status and every transport
/// error propagates: a mirror that is unreachable or blocked by a
/// proxy must not silently drop the musl assets, because that writes a
/// lockfile differing from the one the same command produces
/// elsewhere.
pub(super) async fn read_musl_assets(
    client: &MirrorClient<'_>,
    unofficial_mirror: &str,
    version: &str,
) -> Result<Vec<PlatformAssetResolution>, NodeResolverError> {
    match read_node_assets_matching(
        client,
        unofficial_mirror,
        version,
        /* verify_signature */ false,
        |parsed| parsed.is_musl,
    )
    .await
    {
        Err(NodeResolverError::FetchShasumsFile(FetchShasumsFileError::StatusNotOk {
            status: 404,
            ..
        })) => Ok(Vec::new()),
        outcome => outcome,
    }
}

/// Read the asset list for one mirror version and decode each row
/// into a [`PlatformAssetResolution`].
///
/// Rows are matched against the nodejs.org artifact pattern
/// `node-v<version>-<platform>-<arch>(-musl)?.(tar.gz|zip)`.
/// Files that don't match (e.g. `.pkg`, `.msi`, source tarballs) are
/// dropped.
pub(super) async fn read_node_assets_from_mirror(
    client: &MirrorClient<'_>,
    node_mirror_base_url: &str,
    version: &str,
    verify_signature: bool,
) -> Result<Vec<PlatformAssetResolution>, NodeResolverError> {
    read_node_assets_matching(client, node_mirror_base_url, version, verify_signature, |_| true)
        .await
}

/// [`read_node_assets_from_mirror`], keeping only the artifacts `keep`
/// accepts. A rejected row is dropped before it is decoded.
async fn read_node_assets_matching(
    client: &MirrorClient<'_>,
    node_mirror_base_url: &str,
    version: &str,
    verify_signature: bool,
    keep: impl Fn(&NodeFileName) -> bool,
) -> Result<Vec<PlatformAssetResolution>, NodeResolverError> {
    // The URL is pinned to one released version, which is what makes it
    // eligible for the SHASUMS disk cache.
    let integrities_url = format!("{node_mirror_base_url}v{version}/SHASUMS256.txt");
    let items = fetch_node_shasums(client, &integrities_url, verify_signature).await?;
    let mut assets = Vec::new();
    for item in items {
        let Some(parsed) = parse_node_file_name(&item.file_name, version) else { continue };
        if !keep(&parsed) {
            continue;
        }
        assets.push(node_platform_asset(&item, parsed, version, node_mirror_base_url)?);
    }
    Ok(assets)
}

pub(super) struct MirrorClient<'a> {
    pub(super) http_client: &'a ThrottledClient,
    pub(super) auth_headers: &'a AuthHeaders,
    pub(super) cache_dir: Option<&'a Path>,
    /// See [`NodeResolver::retry_opts`](super::NodeResolver::retry_opts).
    pub(super) retry_opts: RetryOpts,
}

/// Read a release's `SHASUMS256.txt`. `verify_signature` checks the file's
/// detached signature against the release keys before its digests are
/// trusted.
async fn fetch_node_shasums(
    client: &MirrorClient<'_>,
    integrities_url: &str,
    verify_signature: bool,
) -> Result<Vec<ShasumsFileItem>, NodeResolverError> {
    if verify_signature {
        fetch_signed_node_shasums(client, integrities_url).await
            .map_err(NodeResolverError::FetchVerifiedNodeShasums)
    } else {
        fetch_unsigned_node_shasums(client, integrities_url).await
            .map_err(NodeResolverError::FetchShasumsFile)
    }
}

async fn fetch_signed_node_shasums(
    client: &MirrorClient<'_>,
    integrities_url: &str,
) -> Result<Vec<ShasumsFileItem>, FetchVerifiedNodeShasumsError> {
    let MirrorClient {
        http_client,
        auth_headers,
        cache_dir,
        retry_opts,
    } = *client;
    if auth_headers.is_empty() {
        fetch_verified_node_shasums_file_cached(http_client, integrities_url, cache_dir, retry_opts)
            .await
    } else {
        fetch_verified_node_shasums_file_with_auth_headers(
            http_client,
            integrities_url,
            auth_headers,
            retry_opts,
        )
        .await
    }
}

async fn fetch_unsigned_node_shasums(
    client: &MirrorClient<'_>,
    integrities_url: &str,
) -> Result<Vec<ShasumsFileItem>, FetchShasumsFileError> {
    let MirrorClient {
        http_client,
        auth_headers,
        cache_dir,
        retry_opts,
    } = *client;
    if auth_headers.is_empty() {
        fetch_shasums_file_cached_with_retry(http_client, integrities_url, cache_dir, retry_opts)
            .await
    } else {
        fetch_shasums_file_with_auth_headers(http_client, integrities_url, auth_headers, retry_opts)
            .await
    }
}

/// One platform's download, from the shasums entry that names it.
fn node_platform_asset(
    item: &ShasumsFileItem,
    parsed: NodeFileName,
    version: &str,
    node_mirror_base_url: &str,
) -> Result<PlatformAssetResolution, NodeResolverError> {
    let platform = if parsed.platform == "win" { "win32".to_string() } else { parsed.platform };
    let libc = parsed.is_musl.then(|| "musl".to_string());
    let address = get_node_artifact_address(GetNodeArtifactAddressOptions {
        version,
        base_url: node_mirror_base_url,
        platform: &platform,
        arch: &parsed.arch,
        libc: libc.as_deref(),
    });
    let url = format!("{}/{}{}", address.dirname, address.basename, address.extname);
    let archive =
        if address.extname == ".zip" { BinaryArchive::Zip } else { BinaryArchive::Tarball };
    let integrity: Integrity = item.integrity
        .parse()
        .map_err(|error| NodeResolverError::ParseIntegrity {
            integrity: item.integrity.clone(),
            file_name: item.file_name.clone(),
            error: Arc::new(error),
        })?;
    let prefix = matches!(archive, BinaryArchive::Zip).then(|| address.basename.clone());
    let binary =
        BinaryResolution { url, integrity, bin: bin_spec_for_platform(&platform), archive, prefix };
    let targets = platform_asset_targets(&platform, &parsed.arch, libc, version);
    Ok(PlatformAssetResolution { resolution: LockfileResolution::Binary(binary), targets })
}

fn platform_asset_targets(
    platform: &str,
    arch: &str,
    libc: Option<String>,
    version: &str,
) -> Vec<PlatformAssetTarget> {
    let mut targets =
        vec![PlatformAssetTarget { os: platform.to_string(), cpu: arch.to_string(), libc }];
    if let Some(major) = node_major(version) {
        if platform == "darwin" && arch == "x64" && major < 16 {
            targets.push(PlatformAssetTarget {
                os: "darwin".to_string(),
                cpu: "arm64".to_string(),
                libc: None,
            });
        }
        if platform == "win32" && arch == "x64" && major < 20 {
            targets.push(PlatformAssetTarget {
                os: "win32".to_string(),
                cpu: "arm64".to_string(),
                libc: None,
            });
        }
    }
    targets
}

pub(super) struct NodeFileName {
    pub(super) platform: String,
    pub(super) arch: String,
    pub(super) is_musl: bool,
}

/// Match the nodejs.org artifact pattern
/// `^node-v<version>-([^-.]+)-([^.-]+)(-musl)?\.(tar\.gz|zip)$`,
/// implemented by hand so the resolver doesn't pay the regex crate
/// dependency for a single pattern.
pub(super) fn parse_node_file_name(file_name: &str, version: &str) -> Option<NodeFileName> {
    let prefix = format!("node-v{version}-");
    let rest = file_name.strip_prefix(&prefix)?;
    let head = if let Some(head) = rest.strip_suffix(".tar.gz") {
        head
    } else {
        rest.strip_suffix(".zip")?
    };
    let (platform, after_platform) = head.split_once('-')?;
    if platform.is_empty() || platform.contains('.') {
        return None;
    }
    let (arch_part, is_musl) = match after_platform.strip_suffix("-musl") {
        Some(arch_part) => (arch_part, true),
        None => (after_platform, false),
    };
    if arch_part.is_empty() || arch_part.contains('.') || arch_part.contains('-') {
        return None;
    }
    Some(NodeFileName { platform: platform.to_string(), arch: arch_part.to_string(), is_musl })
}

pub(super) fn bin_spec_for_platform(platform: &str) -> BinarySpec {
    let path = if platform == "win32" { "node.exe" } else { "bin/node" };
    BinarySpec::Map(BTreeMap::from([("node".to_string(), path.to_string())]))
}

pub(super) fn node_bins_for_current_os(platform: &str) -> serde_json::Value {
    serde_json::json!({ "node": if platform == "win32" { "node.exe" } else { "bin/node" } })
}

/// Host platform string in pnpm's normalised form (`win32`, `darwin`,
/// `linux`, ...). Reads `std::env::consts::OS` rather than spawning a
/// helper so the lookup is allocation-free.
pub(super) fn current_platform() -> &'static str {
    #[cfg(target_family = "wasm")]
    {
        pnpm_detect_libc::host_platform()
    }
    #[cfg(not(target_family = "wasm"))]
    match std::env::consts::OS {
        "windows" => "win32",
        other => other,
    }
}
