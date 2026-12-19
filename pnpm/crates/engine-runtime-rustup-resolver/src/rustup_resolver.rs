//! Resolves `rustup@tool:<spec>` (alias `rustup@runtime:<spec>`) dependencies.

use crate::read_rustup_assets::{
    ReadRustupAssetsError,
    read_rustup_assets,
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
use pnpm_network::ThrottledClient;
use pnpm_resolving_resolver_base::{
    LatestInfo,
    LatestQuery,
    PkgResolutionId,
    ResolveError,
    ResolveFuture,
    ResolveLatestFuture,
    ResolveOptions,
    ResolveResult,
    ResolvedPackageInfo,
    Resolver,
    VariantPlatforms,
    WantedDependency,
};
use pnpm_tool_protocol::{
    RUNTIME_PROTOCOL,
    strip_tool_protocol,
};
use serde::Deserialize;
use std::sync::Arc;

const DEFAULT_RUST_DIST_SERVER: &str = "https://static.rust-lang.org";

/// Errors emitted by [`RustupResolver`].
#[derive(Debug, Display, Error, Diagnostic)]
pub enum RustupResolverError {
    #[display("Could not resolve rustup version specified as {spec}")]
    #[diagnostic(code(ERR_PNPM_RUSTUP_RESOLUTION_FAILURE))]
    ResolutionFailure {
        #[error(not(source))]
        spec: String,
    },

    #[display("Failed to GET rustup release manifest at {url}")]
    #[diagnostic(code(ERR_PNPM_RUSTUP_MANIFEST_FAILURE))]
    ManifestFailure {
        url: String,
        #[error(source)]
        error: Arc<reqwest::Error>,
    },

    #[display("Failed to GET rustup release manifest at {url} (status: {status})")]
    #[diagnostic(code(ERR_PNPM_RUSTUP_MANIFEST_FAILURE))]
    ManifestStatus { url: String, status: u16 },

    #[display("Invalid rustup release manifest at {url}: {reason}")]
    #[diagnostic(code(ERR_PNPM_RUSTUP_MANIFEST_FAILURE))]
    InvalidManifest { url: String, reason: String },

    #[display("Cannot resolve rustup {spec} while offline")]
    #[diagnostic(code(ERR_PNPM_NO_OFFLINE_RUNTIME_RESOLUTION))]
    Offline {
        #[error(not(source))]
        spec: String,
    },

    #[diagnostic(transparent)]
    ReadAssets(#[error(source)] ReadRustupAssetsError),
}

#[derive(Debug, Deserialize)]
struct StableRelease {
    version: String,
}

pub struct RustupResolver {
    pub http_client: Arc<ThrottledClient>,
    /// `tools.rust.mirror`: where Rustup releases are downloaded from.
    pub mirror: Option<String>,
    pub platforms: VariantPlatforms,
}

impl RustupResolver {
    #[must_use]
    pub fn new(http_client: Arc<ThrottledClient>) -> Self {
        Self { http_client, mirror: None, platforms: VariantPlatforms::default() }
    }

    #[must_use]
    pub fn with_platforms(mut self, platforms: VariantPlatforms) -> Self {
        self.platforms = platforms;
        self
    }

    /// Download rustup releases from `tools.rust.mirror` instead of the
    /// default Rust distribution server.
    #[must_use]
    pub fn with_mirror(mut self, mirror: Option<&str>) -> Self {
        self.mirror = mirror.map(ToString::to_string);
        self
    }

    fn dist_server(&self) -> &str {
        self.mirror
            .as_deref()
            .filter(|mirror| !mirror.is_empty())
            .unwrap_or(DEFAULT_RUST_DIST_SERVER)
    }
}

impl Resolver for RustupResolver {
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
        _opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        Box::pin(self.resolve_latest_impl(query))
    }
}

impl RustupResolver {
    async fn resolve_impl(
        &self,
        wanted_dependency: &WantedDependency,
        opts: &ResolveOptions,
    ) -> Result<Option<ResolveResult>, ResolveError> {
        let Some(version_spec) = bare_runtime_spec(wanted_dependency) else {
            return Ok(None);
        };
        let normalized_spec = normalize_runtime_spec(version_spec);
        if let Some((current, version)) = opts.refresh.kept_runtime() {
            let resolution = if self.platforms.refreshes("rustup", version)? {
                LockfileResolution::Variations(VariationsResolution {
                    variants: self.read_assets(version).await?,
                })
            } else {
                current.resolution.clone()
            };
            return Ok(Some(rustup_resolve_result(
                wanted_dependency,
                current.id.clone(),
                resolution,
                version,
                None,
            )));
        }

        if self.platforms.offline {
            return Err(Box::new(RustupResolverError::Offline {
                spec: normalized_spec.to_string(),
            }));
        }

        let version = self.resolve_version(normalized_spec).await?;
        let variants = if opts.specifier.calc_specifier {
            Vec::new()
        } else {
            self.read_assets(&version).await?
        };
        Ok(Some(rustup_resolve_result(
            wanted_dependency,
            format!("rustup@runtime:{version}").into(),
            LockfileResolution::Variations(VariationsResolution { variants }),
            &version,
            Some(format!("{RUNTIME_PROTOCOL}{normalized_spec}")),
        )))
    }

    async fn resolve_version(&self, spec: &str) -> Result<String, ResolveError> {
        if is_exact_release(spec) {
            return Ok(spec.to_string());
        }
        let stable = self.fetch_stable_version().await?;
        if matches!(spec, "*" | "latest" | "stable") {
            return Ok(stable);
        }
        let Ok(range) = spec.parse::<node_semver::Range>() else {
            return Err(Box::new(RustupResolverError::ResolutionFailure {
                spec: spec.to_string(),
            }));
        };
        let Ok(stable_version) = stable.parse::<node_semver::Version>() else {
            return Err(Box::new(RustupResolverError::ResolutionFailure {
                spec: spec.to_string(),
            }));
        };
        if range.satisfies(&stable_version) {
            Ok(stable)
        } else {
            Err(Box::new(RustupResolverError::ResolutionFailure { spec: spec.to_string() }))
        }
    }

    async fn fetch_stable_version(&self) -> Result<String, ResolveError> {
        let base = self.dist_server().trim_end_matches('/');
        let url = format!("{base}/rustup/release-stable.toml");
        let body = self.fetch_manifest_text(&url).await?;
        let release: StableRelease = toml::from_str(&body)
            .map_err(|error| {
                Box::new(RustupResolverError::InvalidManifest {
                    url: url.clone(),
                    reason: error.message().to_string(),
                }) as ResolveError
            })?;
        if is_exact_release(&release.version) {
            Ok(release.version)
        } else {
            Err(Box::new(RustupResolverError::InvalidManifest {
                url,
                reason: format!("invalid rustup version {:?}", release.version),
            }))
        }
    }

    async fn fetch_manifest_text(&self, url: &str) -> Result<String, ResolveError> {
        let manifest_failed = |error| {
            Box::new(RustupResolverError::ManifestFailure {
                url: url.to_string(),
                error: Arc::new(error),
            }) as ResolveError
        };
        let response = self.http_client
            .acquire_for_url(url)
            .await
            .map_err(manifest_failed)?
            .get(url)
            .send()
            .await
            .map_err(manifest_failed)?;
        let status = response.status();
        if !status.is_success() {
            return Err(Box::new(RustupResolverError::ManifestStatus {
                url: url.to_string(),
                status: status.as_u16(),
            }));
        }
        response.text().await.map_err(manifest_failed)
    }

    async fn read_assets(
        &self,
        version: &str,
    ) -> Result<Vec<pnpm_lockfile::PlatformAssetResolution>, ResolveError> {
        let variants = read_rustup_assets(
            &self.http_client,
            self.dist_server(),
            version,
            self.platforms.resolve.as_deref(),
        )
        .await
        .map_err(|error| Box::new(RustupResolverError::ReadAssets(error)) as ResolveError)?;
        Ok(self.platforms.retain(variants))
    }

    async fn resolve_latest_impl(
        &self,
        query: &LatestQuery,
    ) -> Result<Option<LatestInfo>, ResolveError> {
        let Some(manifest_spec) = bare_runtime_spec(&query.wanted_dependency) else {
            return Ok(None);
        };
        if self.platforms.offline {
            return Err(Box::new(RustupResolverError::Offline { spec: manifest_spec.to_string() }));
        }
        let normalized_spec = normalize_runtime_spec(manifest_spec);
        let version = if query.compatible {
            self.resolve_version(normalized_spec).await?
        } else {
            self.fetch_stable_version().await?
        };
        Ok(Some(LatestInfo {
            latest_manifest: Some(Arc::new(serde_json::json!({
                "name": "rustup",
                "version": version,
            }))),
            published_at: None,
        }))
    }
}

fn rustup_resolve_result(
    wanted_dependency: &WantedDependency,
    id: PkgResolutionId,
    resolution: LockfileResolution,
    version: &str,
    normalized_bare_specifier: Option<String>,
) -> ResolveResult {
    let manifest = serde_json::json!({
        "name": "rustup",
        "version": version,
        "bin": rustup_bin_for_current_os(current_platform()),
    });
    ResolveResult {
        id,
        resolution,
        resolved_via: DEFAULT_RUST_DIST_SERVER.to_string(),
        normalized_bare_specifier,
        alias: wanted_dependency.alias.clone(),
        policy_violation: None,
        package: ResolvedPackageInfo { manifest: Some(Arc::new(manifest)), ..Default::default() },
    }
}

fn bare_runtime_spec(wanted: &WantedDependency) -> Option<&str> {
    if wanted.alias.as_deref() != Some("rustup") {
        return None;
    }
    wanted.bare_specifier.as_deref().and_then(strip_tool_protocol)
}

fn normalize_runtime_spec(version_spec: &str) -> &str {
    let version_spec = version_spec.trim();
    if version_spec.is_empty() { "*" } else { version_spec }
}

fn is_exact_release(version: &str) -> bool {
    let mut parts = version.split('.');
    let valid_part = |part: Option<&str>| {
        part.is_some_and(|segment| {
            !segment.is_empty() && segment.bytes().all(|b| b.is_ascii_digit())
        })
    };
    valid_part(parts.next())
        && valid_part(parts.next())
        && valid_part(parts.next())
        && parts.next().is_none()
}

fn rustup_bin_for_current_os(platform: &str) -> &'static str {
    if platform == "win32" { "rustup.exe" } else { "rustup" }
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
