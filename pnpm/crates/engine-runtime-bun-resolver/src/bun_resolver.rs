//! Resolves `bun@tool:<spec>` (alias `bun@runtime:<spec>`) dependencies.

use std::{
    path::PathBuf,
    sync::Arc,
};

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_lockfile::{
    LockfileResolution,
    VariationsResolution,
};
use pnpm_network::{
    RetryOpts,
    ThrottledClient,
};
use pnpm_resolving_npm_resolver::MINIMUM_RELEASE_AGE_VIOLATION_CODE;
use pnpm_resolving_resolver_base::{
    LatestInfo,
    LatestQuery,
    PkgResolutionId,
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

use crate::read_bun_assets::{
    ReadBunAssetsError,
    read_bun_assets,
};

const RESOLVED_VIA: &str = "github.com/oven-sh/bun";

/// Errors emitted by [`BunResolver`].
#[derive(Debug, Display, Error, Diagnostic)]
pub enum BunResolverError {
    #[display("Could not resolve Bun version specified as {spec}")]
    #[diagnostic(code(ERR_PNPM_BUN_RESOLUTION_FAILURE))]
    ResolutionFailure {
        #[error(not(source))]
        spec: String,
    },

    #[diagnostic(transparent)]
    ReadAssets(#[error(source)] ReadBunAssetsError),
}

/// Bun runtime resolver entry point.
///
/// Owns the throttled HTTP client (for the GitHub-release SHASUMS
/// fetch) and an `Arc<dyn Resolver>` for the npm resolver that
/// version selection delegates to.
pub struct BunResolver {
    pub http_client: Arc<ThrottledClient>,
    pub npm_resolver: Arc<dyn Resolver>,
    /// `tools.bun.mirror`: where Bun's releases are downloaded from.
    pub mirror: Option<String>,
    pub platforms: VariantPlatforms,
    /// The pnpm cache directory, which keeps each release's SHASUMS file.
    /// `None` fetches the file on every resolution.
    pub cache_dir: Option<PathBuf>,
    /// How often a failed SHASUMS fetch is retried.
    pub retry_opts: RetryOpts,
}

impl BunResolver {
    pub fn new(http_client: Arc<ThrottledClient>, npm_resolver: Arc<dyn Resolver>) -> Self {
        Self {
            http_client,
            npm_resolver,
            mirror: None,
            platforms: VariantPlatforms::default(),
            cache_dir: None,
            retry_opts: RetryOpts::default(),
        }
    }

    #[must_use]
    pub fn with_platforms(mut self, platforms: VariantPlatforms) -> Self {
        self.platforms = platforms;
        self
    }

    /// Download Bun's releases from `tools.bun.mirror` rather than from
    /// Bun's own.
    #[must_use]
    pub fn with_mirror(mut self, mirror: Option<&str>) -> Self {
        self.mirror = mirror.map(ToString::to_string);
        self
    }

    /// Keep each release's SHASUMS file under the pnpm cache directory.
    #[must_use]
    pub fn with_cache_dir(mut self, cache_dir: PathBuf) -> Self {
        self.cache_dir = Some(cache_dir);
        self
    }

    /// Retry a failed SHASUMS fetch under `retry_opts`.
    #[must_use]
    pub fn with_retry_opts(mut self, retry_opts: RetryOpts) -> Self {
        self.retry_opts = retry_opts;
        self
    }
}

impl Resolver for BunResolver {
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

impl BunResolver {
    async fn resolve_impl(
        &self,
        wanted_dependency: &WantedDependency,
        opts: &ResolveOptions,
    ) -> Result<Option<ResolveResult>, ResolveError> {
        let Some(version_spec) = bare_runtime_spec(wanted_dependency, "bun") else {
            return Ok(None);
        };
        let version_spec = normalize_runtime_spec(version_spec);
        if let Some((current, version)) = opts.refresh.kept_runtime() {
            let resolution = if self.platforms.refreshes("bun", version)? {
                LockfileResolution::Variations(VariationsResolution {
                    variants: self.read_assets(version).await?,
                })
            } else {
                current.resolution.clone()
            };
            return Ok(Some(bun_resolve_result(
                wanted_dependency,
                current.id.clone(),
                resolution,
                version,
                None,
                None,
            )));
        }

        let (version, normalized_spec, policy_violation) =
            self.resolve_npm_version_and_spec(wanted_dependency, opts, version_spec).await?;
        let variants = if opts.specifier.calc_specifier {
            Vec::new()
        } else {
            self.read_assets(&version).await?
        };
        Ok(Some(bun_resolve_result(
            wanted_dependency,
            format!("bun@runtime:{version}").into(),
            LockfileResolution::Variations(VariationsResolution { variants }),
            &version,
            Some(format!("{RUNTIME_PROTOCOL}{normalized_spec}")),
            policy_violation,
        )))
    }

    async fn read_assets(
        &self,
        version: &str,
    ) -> Result<Vec<pnpm_lockfile::PlatformAssetResolution>, ResolveError> {
        let variants = read_bun_assets(
            &self.http_client,
            self.mirror.as_deref(),
            self.cache_dir.as_deref(),
            self.retry_opts,
            version,
        )
        .await
        .map_err(|err| Box::new(BunResolverError::ReadAssets(err)) as ResolveError)?;
        Ok(self.platforms.retain(variants))
    }

    async fn resolve_npm_version_and_spec(
        &self,
        wanted_dependency: &WantedDependency,
        opts: &ResolveOptions,
        version_spec: &str,
    ) -> Result<
        (String, String, Option<pnpm_resolving_resolver_base::ResolutionPolicyViolation>),
        ResolveError,
    > {
        let prev_specifier = wanted_dependency.prev_specifier
            .as_deref()
            .and_then(strip_tool_protocol)
            .map(normalize_runtime_spec)
            .unwrap_or(version_spec);
        let mut npm_opts = opts.clone();
        npm_opts.refresh.current_pkg = None;
        let npm_result = self.npm_resolver.resolve(
            &WantedDependency {
                alias: wanted_dependency.alias.clone(),
                bare_specifier: Some(version_spec.to_string()),
                prev_specifier: Some(prev_specifier.to_string()),
                ..wanted_dependency.clone()
            },
            &npm_opts,
        )
        .await?;
        let version = npm_result
            .as_ref()
            .and_then(|res| res.package.name_ver.as_ref())
            .map(|nv| nv.suffix.to_string())
            .ok_or_else(|| {
                Box::new(BunResolverError::ResolutionFailure { spec: version_spec.to_string() })
                    as ResolveError
            })?;
        let normalized_spec = npm_result
            .as_ref()
            .and_then(|res| res.normalized_bare_specifier.as_deref())
            .unwrap_or(version_spec)
            .to_string();
        let policy_violation = npm_result.and_then(|res| res.policy_violation);
        Ok((version, normalized_spec, policy_violation))
    }

    async fn resolve_latest_impl(
        &self,
        query: &LatestQuery,
        opts: &ResolveOptions,
    ) -> Result<Option<LatestInfo>, ResolveError> {
        let Some(manifest_spec) = bare_runtime_spec(&query.wanted_dependency, "bun") else {
            return Ok(None);
        };
        let version_spec =
            if query.compatible { normalize_runtime_spec(manifest_spec) } else { "latest" }
                .to_string();
        let mut resolve_opts = opts.clone();
        if !query.compatible {
            resolve_opts.refresh.update = UpdateBehavior::Latest;
        }
        let npm_result = self.npm_resolver.resolve(
            &WantedDependency {
                alias: Some("bun".to_string()),
                bare_specifier: Some(version_spec),
                ..WantedDependency::default()
            },
            &resolve_opts,
        )
        .await?;
        let Some(npm_result) = npm_result else {
            return Ok(Some(LatestInfo::default()));
        };
        if npm_result.policy_violation
            .as_ref()
            .is_some_and(|violation| violation.code == MINIMUM_RELEASE_AGE_VIOLATION_CODE)
        {
            return Ok(Some(LatestInfo::default()));
        }
        let Some(name_ver) = npm_result.package.name_ver else {
            return Ok(Some(LatestInfo::default()));
        };
        Ok(Some(LatestInfo {
            latest_manifest: Some(std::sync::Arc::new(serde_json::json!({
                "name": "bun",
                "version": name_ver.suffix.to_string(),
            }))),
            published_at: None,
        }))
    }
}

fn bun_resolve_result(
    wanted_dependency: &WantedDependency,
    id: PkgResolutionId,
    resolution: LockfileResolution,
    version: &str,
    normalized_bare_specifier: Option<String>,
    policy_violation: Option<pnpm_resolving_resolver_base::ResolutionPolicyViolation>,
) -> ResolveResult {
    let manifest = serde_json::json!({
        "name": "bun",
        "version": version,
        "bin": bun_bin_for_current_os(current_platform()),
    });
    ResolveResult {
        id,
        resolution,
        resolved_via: RESOLVED_VIA.to_string(),
        normalized_bare_specifier,
        alias: wanted_dependency.alias.clone(),
        policy_violation,
        package: pnpm_resolving_resolver_base::ResolvedPackageInfo {
            manifest: Some(std::sync::Arc::new(manifest)),
            ..Default::default()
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

fn normalize_runtime_spec(version_spec: &str) -> &str {
    let version_spec = version_spec.trim();
    if version_spec.is_empty() { "latest" } else { version_spec }
}

fn bun_bin_for_current_os(platform: &str) -> &'static str {
    if platform == "win32" { "bun.exe" } else { "bun" }
}

fn current_platform() -> &'static str {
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

#[cfg(test)]
mod tests;
