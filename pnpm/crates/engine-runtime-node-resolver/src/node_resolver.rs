//! Resolves `node@runtime:<spec>` dependencies, including the
//! `latest`-channel shortcut.
//!
//! [`NodeResolver`] implements [`Resolver`] and ties the per-helper
//! pieces (parser, mirror picker, asset reader) together so the
//! default-resolver dispatcher can route `node@runtime:<spec>`
//! dependencies through it.

use std::{
    collections::BTreeMap,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use node_semver::Version;
use pnpm_crypto_shasums_file::{
    FetchShasumsFileError,
    FetchVerifiedNodeShasumsError,
    ShasumsFileItem,
    fetch_shasums_file_cached,
    fetch_shasums_file_cached_with_auth_headers,
    fetch_verified_node_shasums_file_cached,
    fetch_verified_node_shasums_file_cached_with_auth_headers,
};
use pnpm_lockfile::{
    BinaryArchive,
    BinaryResolution,
    BinarySpec,
    LockfileResolution,
    PlatformAssetResolution,
    PlatformAssetTarget,
    PlatformSelector,
    VariationsResolution,
};
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
};
use pnpm_resolving_resolver_base::{
    CurrentPkg,
    LatestInfo,
    LatestQuery,
    PkgResolutionId,
    ResolutionPolicyOptions,
    ResolveError,
    ResolveFuture,
    ResolveLatestFuture,
    ResolveOptions,
    ResolveResult,
    Resolver,
    UpdateBehavior,
    VariantPlatforms,
    WantedDependency,
};
use pnpm_tool_protocol::{
    RUNTIME_PROTOCOL,
    strip_tool_protocol,
};
use ssri::Integrity;

use crate::{
    get_node_artifact_address::{
        GetNodeArtifactAddressOptions,
        get_node_artifact_address,
    },
    get_node_mirror::{
        DEFAULT_NODE_MIRROR_BASE_URL,
        NodeMirrors,
        UNOFFICIAL_NODE_MIRROR_BASE_URL,
    },
    normalize_arch::get_normalized_arch,
    parse_node_specifier::{
        NodeSpecifier,
        ParseNodeSpecifierError,
        parse_node_specifier,
    },
    resolve_node_version::{
        ResolveNodeVersionError,
        resolve_node_version_with_auth,
    },
};

const RESOLVED_VIA: &str = "nodejs.org";

/// Errors emitted by [`NodeResolver::resolve`] / [`NodeResolver::resolve_latest`].
///
/// Each variant maps to one of the node-resolver error codes
/// (`ERR_PNPM_NO_OFFLINE_NODEJS_RESOLUTION`, `ERR_PNPM_NODEJS_VERSION_NOT_FOUND`,
/// `ERR_PNPM_INVALID_NODE_RELEASE_CHANNEL`, plus the network failure modes
/// surfaced by the shasums-file and release-index fetchers).
#[derive(Debug, Display, Error, Diagnostic)]
pub enum NodeResolverError {
    #[display("Offline Node.js resolution is not supported")]
    #[diagnostic(code(ERR_PNPM_NO_OFFLINE_NODEJS_RESOLUTION))]
    Offline,

    #[display("Could not find a Node.js version that satisfies {spec}")]
    #[diagnostic(code(ERR_PNPM_NODEJS_VERSION_NOT_FOUND))]
    VersionNotFound {
        #[error(not(source))]
        spec: String,
    },

    #[display("The Node.js release index has no valid date for {version}")]
    #[diagnostic(code(ERR_PNPM_MISSING_TIME))]
    MissingReleaseDate { version: String },

    #[diagnostic(transparent)]
    InvalidReleaseChannel(#[error(source)] ParseNodeSpecifierError),

    #[diagnostic(transparent)]
    FetchReleaseIndex(#[error(source)] ResolveNodeVersionError),

    #[diagnostic(transparent)]
    FetchShasumsFile(#[error(source)] FetchShasumsFileError),

    #[diagnostic(transparent)]
    FetchVerifiedNodeShasums(#[error(source)] FetchVerifiedNodeShasumsError),

    #[display("Failed to parse integrity {integrity} for {file_name}")]
    #[diagnostic(code(ERR_PNPM_NODE_INTEGRITY_PARSE_FAILED))]
    ParseIntegrity {
        integrity: String,
        file_name: String,
        #[error(source)]
        error: Arc<ssri::Error>,
    },
}

/// Node.js runtime resolver entry point.
///
/// One instance per install. Owns the throttled HTTP client (so the
/// asset-list fetch contends with the rest of the install for the
/// same socket budget) and the `nodeDownloadMirrors` map a user may
/// have configured. `offline` is honored on every resolve, the
/// resolver fails fast rather than spinning a request that's going
/// to time out behind a proxy.
pub struct NodeResolver {
    pub http_client: Arc<ThrottledClient>,
    pub auth_headers: Arc<AuthHeaders>,
    pub mirrors: NodeMirrors,
    pub offline: bool,
    pub ignore_missing_time: bool,
    /// The pnpm cache directory backing the per-version SHASUMS disk
    /// cache. `None` disables the cache and every resolve fetches the
    /// asset lists from the mirror.
    pub cache_dir: Option<PathBuf>,
    pub platforms: VariantPlatforms,
}

impl NodeResolver {
    #[must_use]
    pub fn new(http_client: Arc<ThrottledClient>) -> Self {
        Self::new_with_auth(http_client, Arc::new(AuthHeaders::default()))
    }

    #[must_use]
    pub fn new_with_auth(
        http_client: Arc<ThrottledClient>,
        auth_headers: Arc<AuthHeaders>,
    ) -> Self {
        Self {
            http_client,
            auth_headers,
            mirrors: NodeMirrors::default(),
            offline: false,
            ignore_missing_time: true,
            cache_dir: None,
            platforms: VariantPlatforms::default(),
        }
    }
}

impl Resolver for NodeResolver {
    fn resolve<'a>(
        &'a self,
        wanted_dependency: &'a WantedDependency,
        opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a> {
        Box::pin(self.resolve_impl(wanted_dependency, opts))
    }

    fn resolve_latest<'a>(
        &'a self,
        query: &'a LatestQuery,
        opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        Box::pin(self.resolve_latest_impl(query, opts))
    }
}

impl NodeResolver {
    async fn resolve_impl(
        &self,
        wanted_dependency: &WantedDependency,
        opts: &ResolveOptions,
    ) -> Result<Option<ResolveResult>, ResolveError> {
        let Some(version_spec) = bare_runtime_spec(wanted_dependency, "node") else {
            return Ok(None);
        };
        if let Some((current, version)) = opts.refresh.kept_runtime() {
            let wanted = parse_node_specifier(version_spec)
                .map_err(|err| {
                    Box::new(NodeResolverError::InvalidReleaseChannel(err)) as ResolveError
                })?;
            if locked_on_release_channel(version, &wanted.release_channel) {
                let resolution = self.locked_resolution(current, version).await?;
                return Ok(Some(node_resolve_result(
                    wanted_dependency,
                    current.id.clone(),
                    resolution,
                    version,
                    None,
                )));
            }
        }

        let picked = self
            .pick_node_version(version_spec, opts.refresh.update, &opts.policy)
            .await
            .map_err(|err| Box::new(err) as ResolveError)?;
        let variants = if opts.specifier.calc_specifier {
            Vec::new()
        } else {
            self.read_picked_assets(&picked, version_spec).await?
        };
        Ok(Some(picked.into_resolve_result(
            variants,
            wanted_dependency,
            version_spec,
            &opts.policy,
        )))
    }

    /// A failed exact-version asset lookup consults the release index to
    /// distinguish a nonexistent version from a download failure.
    async fn read_picked_assets(
        &self,
        picked: &PickedNodeVersion,
        version_spec: &str,
    ) -> Result<Vec<PlatformAssetResolution>, ResolveError> {
        match self.read_node_assets(&picked.mirror, &picked.version, &picked.release_channel).await
        {
            Ok(variants) => Ok(self.retain_variants(variants)),
            Err(error) if picked.resolved_without_index => {
                let error = match resolve_node_version_with_auth(
                    &self.http_client,
                    &self.auth_headers,
                    &picked.version,
                    Some(&picked.mirror),
                )
                .await
                {
                    Ok(None) => {
                        NodeResolverError::VersionNotFound { spec: version_spec.to_string() }
                    }
                    _ => error,
                };
                Err(Box::new(error))
            }
            Err(error) => Err(Box::new(error)),
        }
    }

    /// Parse a `runtime:` version spec, pick the mirror for its release
    /// channel, and resolve the spec to a concrete version.
    ///
    /// An exact stable-release specifier exempt from release-age checks is its own resolution, so the
    /// release-index fetch is skipped for it and existence is proven by
    /// the asset-list fetch that follows,
    /// [`resolve_impl`](Self::resolve_impl) maps that fetch's failure
    /// back to the canonical not-found error.
    async fn pick_node_version(
        &self,
        version_spec: &str,
        update: UpdateBehavior,
        policy: &ResolutionPolicyOptions,
    ) -> Result<PickedNodeVersion, NodeResolverError> {
        if self.offline {
            return Err(NodeResolverError::Offline);
        }
        let mut parsed =
            parse_node_specifier(version_spec).map_err(NodeResolverError::InvalidReleaseChannel)?;
        if update == UpdateBehavior::Latest {
            "latest".clone_into(&mut parsed.version_specifier);
        }
        let mirror = self.mirrors.for_channel(&parsed.release_channel);
        if let Some(version) = exact_release_version(&parsed)
            && (policy.published_by.is_none()
                || policy.published_by_exclude
                    .as_ref()
                    .is_some_and(|exclude| exclude.matches_version("node", &version)))
        {
            return Ok(PickedNodeVersion {
                version,
                mirror,
                release_channel: parsed.release_channel,
                resolved_without_index: true,
                published_at: None,
            });
        }
        let selected = self
            .select_release(&mirror, &parsed.version_specifier, policy)
            .await?
            .ok_or_else(|| NodeResolverError::VersionNotFound { spec: version_spec.to_string() })?;
        Ok(PickedNodeVersion {
            version: selected.version,
            published_at: selected.published_at,
            mirror,
            release_channel: parsed.release_channel,
            resolved_without_index: false,
        })
    }

    /// The resolution of the runtime locked at `version`. Its downloads are
    /// read again, from the release channel of `version`, when the lockfile
    /// records them for other platforms.
    async fn locked_resolution(
        &self,
        current: &CurrentPkg,
        version: &str,
    ) -> Result<LockfileResolution, ResolveError> {
        if !self.platforms.refreshes("node", version)? {
            return Ok(current.resolution.clone());
        }
        let release_channel = parse_node_specifier(version)
            .map_err(|err| Box::new(NodeResolverError::InvalidReleaseChannel(err)) as ResolveError)?
            .release_channel;
        let mirror = self.mirrors.for_channel(&release_channel);
        let variants = self
            .read_node_assets(&mirror, version, &release_channel)
            .await
            .map_err(|err| Box::new(err) as ResolveError)?;
        Ok(LockfileResolution::Variations(VariationsResolution {
            variants: self.retain_variants(variants),
        }))
    }

    /// `variants` for the `resolve` platforms, whose CPUs are spelled as
    /// nodejs.org names its archives (`armv7l`, and `x86` on Windows).
    fn retain_variants(
        &self,
        variants: Vec<PlatformAssetResolution>,
    ) -> Vec<PlatformAssetResolution> {
        self.platforms.retain_named(variants, |platform| PlatformSelector {
            cpu: get_normalized_arch(&platform.os, &platform.cpu, None),
            ..platform.clone()
        })
    }

    /// The specifier an `add node@tool:<spec>` request saves to the
    /// manifest: `runtime:` plus the picked version, pinned exactly unless
    /// the previous specifier (or the requested spec) carries a `^`/`~`
    /// operator. This is the same normalization [`Resolver::resolve`]
    /// reports through `normalized_bare_specifier`, computed without
    /// fetching the platform asset list.
    pub async fn resolve_save_specifier(
        &self,
        version_spec: &str,
        prev_specifier: Option<&str>,
        policy: &ResolutionPolicyOptions,
    ) -> Result<String, NodeResolverError> {
        // An exact stable-release specifier normalizes to itself
        // (`normalize_node_runtime_version_specifier` returns the
        // resolved version verbatim when it equals the spec), so no
        // version pick is needed. Whether the version exists is settled
        // by the resolve that follows the save.
        let parsed =
            parse_node_specifier(version_spec).map_err(NodeResolverError::InvalidReleaseChannel)?;
        if let Some(version) = exact_release_version(&parsed) {
            return Ok(format!("{RUNTIME_PROTOCOL}{version}"));
        }
        let picked = self.pick_node_version(version_spec, UpdateBehavior::Off, policy).await?;
        let range =
            normalize_node_runtime_version_specifier(version_spec, &picked.version, prev_specifier);
        Ok(format!("{RUNTIME_PROTOCOL}{range}"))
    }

    async fn resolve_latest_impl(
        &self,
        query: &LatestQuery,
        opts: &ResolveOptions,
    ) -> Result<Option<LatestInfo>, ResolveError> {
        let Some(manifest_spec) = bare_runtime_spec(&query.wanted_dependency, "node") else {
            return Ok(None);
        };
        if self.offline {
            return Err(Box::new(NodeResolverError::Offline));
        }
        let mut parsed = parse_node_specifier(manifest_spec)
            .map_err(|err| {
                Box::new(NodeResolverError::InvalidReleaseChannel(err)) as ResolveError
            })?;
        if !query.compatible {
            "latest".clone_into(&mut parsed.version_specifier);
        }
        let mirror = self.mirrors.for_channel(&parsed.release_channel);
        let selected = self.select_release(&mirror, &parsed.version_specifier, &opts.policy).await?;
        let Some(selected) = selected.filter(|release| !release.immature) else {
            return Ok(Some(LatestInfo::default()));
        };
        Ok(Some(LatestInfo {
            latest_manifest: Some(std::sync::Arc::new(serde_json::json!({
                "name": "node",
                "version": selected.version,
            }))),
        }))
    }

    /// Fetch the `SHASUMS256.txt` for the picked version on the active
    /// mirror, then optionally augment with musl variants from
    /// unofficial-builds when the active mirror is the official one.
    ///
    /// The musl branch only fires when the active mirror is the
    /// default one (custom mirrors are assumed to publish their own
    /// musl-or-not policy). See [`read_musl_assets`] for which musl
    /// failures are tolerated.
    async fn read_node_assets(
        &self,
        mirror: &str,
        version: &str,
        release_channel: &str,
    ) -> Result<Vec<PlatformAssetResolution>, NodeResolverError> {
        let mut assets = read_node_assets_from_mirror(
            &self.http_client,
            &self.auth_headers,
            mirror,
            version,
            /* musl_only */ false,
            /* verify_signature */ release_channel == "release",
            self.cache_dir.as_deref(),
        )
        .await?;
        if mirror == DEFAULT_NODE_MIRROR_BASE_URL {
            assets.extend(
                read_musl_assets(
                    &self.http_client,
                    &self.auth_headers,
                    UNOFFICIAL_NODE_MIRROR_BASE_URL,
                    version,
                    self.cache_dir.as_deref(),
                )
                .await?,
            );
        }
        Ok(assets)
    }
}

/// The concrete version an exact stable-release specifier names, when
/// the specifier is already in canonical `X.Y.Z` form. Such a specifier
/// needs no release-index lookup: the index would resolve it to itself.
/// Prereleases are excluded, on the `release` channel they never
/// exist, so routing them through the index keeps the canonical
/// not-found error path.
fn exact_release_version(parsed: &NodeSpecifier) -> Option<String> {
    if parsed.release_channel != "release" {
        return None;
    }
    Version::parse(&parsed.version_specifier)
        .ok()
        .filter(|version| version.pre_release.is_empty())
        .filter(|version| version.build.is_empty())
        .map(|version| version.to_string())
        .filter(|version| *version == parsed.version_specifier)
}

/// A concrete Node.js version picked for a `runtime:` version spec, plus
/// the mirror and release channel it was picked from.
struct PickedNodeVersion {
    published_at: Option<String>,
    version: String,
    mirror: String,
    release_channel: String,
    /// `true` when the pick came from
    /// [`exact_release_version`], the release index was never
    /// consulted, so the version's existence is still unproven.
    resolved_without_index: bool,
}

impl PickedNodeVersion {
    fn into_resolve_result(
        self,
        variants: Vec<PlatformAssetResolution>,
        wanted_dependency: &WantedDependency,
        version_spec: &str,
        policy: &ResolutionPolicyOptions,
    ) -> ResolveResult {
        let PickedNodeVersion { version, published_at, .. } = self;
        let range = normalize_node_runtime_version_specifier(
            version_spec,
            &version,
            wanted_dependency.prev_specifier.as_deref(),
        );
        let mut result = node_resolve_result(
            wanted_dependency,
            format!("node@runtime:{version}").into(),
            LockfileResolution::Variations(VariationsResolution { variants }),
            &version,
            Some(format!("{RUNTIME_PROTOCOL}{range}")),
        );
        result.package.published_at = published_at;
        result.policy_violation = pnpm_resolving_resolver_base::detect_min_release_age_violation(
            &"node".parse().expect("valid package name"),
            &version,
            result.package.published_at.as_deref(),
            &result.resolution,
            policy.published_by,
            policy.published_by_exclude.as_ref(),
        );
        result
    }
}

/// Whether a runtime locked at `version` may serve `release_channel`. A
/// version without a channel's prerelease tag cannot be told apart from a
/// release of any channel, so it stays.
fn locked_on_release_channel(version: &str, release_channel: &str) -> bool {
    parse_node_specifier(version)
        .is_ok_and(|locked| {
            locked.release_channel == "release" || locked.release_channel == release_channel
        })
}

fn node_resolve_result(
    wanted_dependency: &WantedDependency,
    id: PkgResolutionId,
    resolution: LockfileResolution,
    version: &str,
    normalized_bare_specifier: Option<String>,
) -> ResolveResult {
    let manifest = serde_json::json!({
        "name": "node",
        "version": version,
        "bin": node_bins_for_current_os(current_platform()),
    });
    ResolveResult {
        id,
        resolution,
        resolved_via: RESOLVED_VIA.to_string(),
        normalized_bare_specifier,
        alias: wanted_dependency.alias.clone(),
        policy_violation: None,
        package: pnpm_resolving_resolver_base::ResolvedPackageInfo {
            name_ver: None,
            latest: None,
            published_at: None,
            manifest: Some(std::sync::Arc::new(manifest)),
            non_deprecated_alternative: None,
        },
    }
}

/// The version selector of a `tool:` / `runtime:` `(alias, bareSpecifier)`
/// pair naming `expected_alias`. `None` (defer to the next resolver) for any
/// other shape.
fn bare_runtime_spec<'a>(wanted: &'a WantedDependency, expected_alias: &str) -> Option<&'a str> {
    if wanted.alias.as_deref() != Some(expected_alias) {
        return None;
    }
    wanted.bare_specifier.as_deref().and_then(strip_tool_protocol)
}

/// The selector a `runtime:` declaration saves for `resolved_version`.
///
/// A stable pick keeps the `^`/`~` operator the previous specifier (or the
/// requested one) pins. A prerelease is pinned exactly, which is what keeps the
/// release channel it came from: `parse_node_specifier` reads that channel back
/// out of an `X.Y.Z-<channel>...` version. A release channel written in front
/// of the selector is not part of what gets saved.
#[must_use]
pub fn normalize_node_runtime_version_specifier(
    version_spec: &str,
    resolved_version: &str,
    prev_specifier: Option<&str>,
) -> String {
    let stripped_spec = crate::parse_node_specifier::strip_leading_v(version_spec);
    if resolved_version == stripped_spec
        || matches!(Version::parse(resolved_version), Ok(version) if !version.pre_release.is_empty())
    {
        return resolved_version.to_string();
    }
    let source = prev_specifier.and_then(strip_tool_protocol).unwrap_or(version_spec);
    let spec = source.split_once('/').map_or(source, |(_, spec)| spec);
    let prefix = if spec.starts_with('^') {
        "^"
    } else if spec.starts_with('~') {
        "~"
    } else {
        ""
    };
    format!("{prefix}{resolved_version}")
}

#[cfg(test)]
mod tests;

mod assets;
use assets::{
    current_platform,
    node_bins_for_current_os,
    read_musl_assets,
    read_node_assets_from_mirror,
};
