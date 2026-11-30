//! The resolve result of a registry tool.

use std::sync::Arc;

use pnpm_lockfile::{
    BinarySpec,
    LockfileResolution,
    PlatformSelector,
    select_platform_variant,
};
use pnpm_resolving_resolver_base::{
    ResolveResult,
    ResolvedPackageInfo,
    WantedDependency,
};
use pnpm_tool_protocol::RUNTIME_PROTOCOL;

use crate::spec::ToolSpec;

/// What the lockfile's exotic-dependency rules know the resolver by.
pub const RESOLVED_VIA: &str = "github.com/aquaproj/aqua-registry";

/// One version of a tool with its downloads.
pub(super) struct Resolved<'a> {
    pub(super) version: &'a str,
    pub(super) resolution: LockfileResolution,
}

impl Resolved<'_> {
    pub(super) fn into_result(
        self,
        wanted_dependency: &WantedDependency,
        spec: &ToolSpec<'_>,
        published_at: Option<String>,
    ) -> ResolveResult {
        let name = spec.short_name();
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
            id: format!("{name}@{RUNTIME_PROTOCOL}{}", spec.locked_version(version)).into(),
            resolution: self.resolution,
            resolved_via: RESOLVED_VIA.to_string(),
            normalized_bare_specifier: Some(spec.with_selector(spec.selector)),
            alias: wanted_dependency.alias.clone(),
            policy_violation: None,
            package: ResolvedPackageInfo {
                manifest: Some(Arc::new(manifest)),
                published_at,
                ..Default::default()
            },
        }
    }
}

/// The commands of the host's download, or of the first download when the
/// host has none. The names are what the lockfile's `hasBin` is read from.
fn host_commands(resolution: &LockfileResolution) -> serde_json::Value {
    let LockfileResolution::Variations(variations) = resolution else {
        return serde_json::Value::Null;
    };
    let host =
        PlatformSelector { os: host_os().to_string(), cpu: host_cpu().to_string(), libc: None };
    let variant = select_platform_variant(&variations.variants, &host)
        .or_else(|| variations.variants.first());
    match variant.map(|variant| &variant.resolution) {
        Some(LockfileResolution::Binary(binary)) => match &binary.bin {
            BinarySpec::Map(commands) => serde_json::json!(commands),
            BinarySpec::Single(path) => serde_json::json!(path),
        },
        _ => serde_json::Value::Null,
    }
}

/// The host's operating system, as the lockfile names it.
pub(super) fn host_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

/// The host's architecture, as the lockfile names it.
pub(super) fn host_cpu() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    }
}
