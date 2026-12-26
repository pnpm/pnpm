//! The resolve result of a registry tool.

use std::sync::Arc;

use pnpm_github_releases::Release;
use pnpm_lockfile::{
    BinarySpec,
    LockfileResolution,
    PlatformSelector,
    select_platform_variant,
};
use pnpm_resolving_resolver_base::{
    ResolveOptions,
    ResolveResult,
    ResolvedPackageInfo,
    UpdateBehavior,
    WantedDependency,
    calc_version_range,
};
use pnpm_tool_protocol::{
    ToolSource,
    is_two_part_tool_version,
};

use crate::{
    select::{
        comparison_version,
        literal_version,
    },
    spec::ToolSpec,
};

/// What the lockfile's exotic-dependency rules know an `aqua:` tool by.
pub const RESOLVED_VIA: &str = "github.com/aquaproj/aqua-registry";

/// What the lockfile's exotic-dependency rules know a `gh-release:` tool by.
const GITHUB_RELEASE_RESOLVED_VIA: &str = "github-release";

/// One version of a tool with its downloads.
pub(super) struct Resolved<'a> {
    pub(super) version: &'a str,
    pub(super) resolution: LockfileResolution,
}

impl Resolved<'_> {
    pub(super) fn into_result(
        self,
        wanted_dependency: &WantedDependency,
        opts: &ResolveOptions,
        spec: &ToolSpec<'_>,
        release: Option<&Release>,
    ) -> ResolveResult {
        let name = package_name(spec, wanted_dependency);
        let version = self.version
            .rsplit('@')
            .next()
            .unwrap_or(self.version);
        let manifest = serde_json::json!({
            "name": name,
            "version": version,
            "bin": host_commands(&self.resolution),
        });
        ResolveResult {
            id: format!("{name}@{}{}", spec.source.protocol(), spec.locked_version(version)).into(),
            resolution: self.resolution,
            resolved_via: match spec.source {
                ToolSource::Aqua => RESOLVED_VIA,
                ToolSource::GitHubRelease => GITHUB_RELEASE_RESOLVED_VIA,
            }
            .to_string(),
            normalized_bare_specifier: Some(normalized_bare_specifier(
                wanted_dependency,
                opts,
                spec,
                version,
                release,
            )),
            alias: wanted_dependency.alias.clone(),
            policy_violation: None,
            package: ResolvedPackageInfo {
                manifest: Some(Arc::new(manifest)),
                published_at: release.and_then(|release| release.published_at.clone()),
                ..Default::default()
            },
        }
    }
}

fn normalized_bare_specifier(
    wanted_dependency: &WantedDependency,
    opts: &ResolveOptions,
    spec: &ToolSpec<'_>,
    version: &str,
    release: Option<&Release>,
) -> String {
    if !(opts.specifier.calc_specifier && opts.refresh.update == UpdateBehavior::Latest) {
        return spec.with_selector(spec.selector);
    }
    // A tool without a release list accepts only the literal selector.
    if spec.selector == version || release.is_some_and(|release| release.tag == spec.selector) {
        return spec.with_selector(spec.selector);
    }
    let Some(parsed) = comparison_version(version) else {
        return spec.with_selector(release.map(|release| release.tag.as_str()).unwrap_or(version));
    };
    if is_explicit_pin(spec.selector) {
        return spec.with_selector(&format!("={version}"));
    }
    let selector = calc_version_range(
        &parsed,
        wanted_dependency.prev_specifier.as_deref(),
        None,
        opts.specifier.range_spec_style.unwrap_or_default(),
    );
    if is_two_part_tool_version(version)
        && selector.strip_prefix('=').unwrap_or(&selector) == parsed.to_string()
    {
        // A bare two-part selector allows later patches.
        return spec.with_selector(&format!("={version}"));
    }
    spec.with_selector(&selector)
}

fn is_explicit_pin(selector: &str) -> bool {
    let selector = selector.trim();
    if selector.starts_with('=') {
        return literal_version(selector).is_some();
    }
    selector.strip_prefix('v').is_some_and(is_two_part_tool_version)
}

/// The name a tool is locked and installed under. An `aqua:` tool's commands
/// come from the registry, so it is named after its registry name. A
/// `gh-release:` tool's command is the alias, which therefore has to be part
/// of the package's identity.
pub(super) fn package_name<'a>(
    spec: &ToolSpec<'a>,
    wanted_dependency: &'a WantedDependency,
) -> &'a str {
    match (spec.source, wanted_dependency.alias.as_deref()) {
        (ToolSource::GitHubRelease, Some(alias)) => alias,
        _ => spec.short_name(),
    }
}

/// The commands of the host's download, or of the first download when the
/// host has none. The names are what the lockfile's `hasBin` is read from.
fn host_commands(resolution: &LockfileResolution) -> serde_json::Value {
    let LockfileResolution::Variations(variations) = resolution else {
        return serde_json::Value::Null;
    };
    let variant = select_platform_variant(&variations.variants, &host())
        .or_else(|| variations.variants.first());
    match variant.map(|variant| &variant.resolution) {
        Some(LockfileResolution::Binary(binary)) => match &binary.bin {
            BinarySpec::Map(commands) => serde_json::json!(commands),
            BinarySpec::Single(path) => serde_json::json!(path),
        },
        _ => serde_json::Value::Null,
    }
}

/// The platform this pnpm runs on, as the lockfile's variants name it.
pub(super) fn host() -> PlatformSelector {
    PlatformSelector {
        os: pnpm_detect_libc::host_platform().to_string(),
        cpu: pnpm_lockfile::selector_cpu(
            pnpm_detect_libc::host_platform(),
            pnpm_detect_libc::host_arch(),
            pnpm_lockfile::ByteOrder::of_target_arch(pnpm_detect_libc::host_target_arch()),
        )
        .to_string(),
        libc: pnpm_detect_libc::detect().map(|libc| libc.as_str().to_string()),
    }
}
