use pnpm_lockfile::{
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    SnapshotEntry,
    VariationsResolution,
    select_platform_variant,
};
use pnpm_package_is_installable::{
    InstallabilityError,
    InstallabilityOptions,
    PackageInstallabilityManifest,
    SupportedArchitectures,
    UnsupportedPlatformError,
    WantedEngine,
    WantedPlatform,
    WantedPlatformRef,
    check_package,
    inferred_platform,
};
use pnpm_resolving_resolver_base::ResolveResult;
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::HashMap,
};

/// Where an [`InstallabilityHost`]'s `node_version` came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeVersionSource {
    /// `node --version` reported it.
    Probed,
    /// A caller-supplied version, such as the `nodeVersion` setting. It
    /// decides installability checks but does not key the store (see
    /// [`execution_host_node`](crate::materialization_plan::execution_host_node)).
    Override,
    /// The `99999.0.0` stand-in used when `node --version` fails. It keys
    /// neither the side-effects cache nor the global virtual store: later
    /// installs would key on the real major and miss every entry.
    Synthetic,
}

/// Host context for the installability check. Built once per install
/// so the per-snapshot calls don't each re-spawn `node --version`
/// or re-read `std::env::consts::OS`.
#[derive(Clone)]
pub struct InstallabilityHost {
    pub node_version: String,
    pub node_source: NodeVersionSource,
    pub os: &'static str,
    pub cpu: &'static str,
    pub libc: &'static str,
    pub supported_architectures: Option<SupportedArchitectures>,
    pub engine_strict: bool,
}
impl InstallabilityHost {
    /// Resolve the host context from the running process.
    ///
    /// `node_version` is detected via
    /// [`pnpm_graph_hasher::detect_node_version`]; when detection
    /// fails (no `node` on PATH), pacquet falls back to a synthetic
    /// `99999.0.0` so `engines.node` ranges keep accepting packages.
    /// The alternative `0.0.0` would falsely-skip every optional
    /// dependency targeting any concrete node range, which is worse
    /// than the over-acceptance the very-high fallback produces.
    /// `node_source` records which path was taken. [`Self::detect_with`] overrides both the version
    /// (the `nodeVersion` setting) and the engine-strict policy.
    #[must_use]
    pub fn detect() -> Self {
        let (node_version, node_source) = match pnpm_graph_hasher::detect_node_version() {
            Some(version) => (version, NodeVersionSource::Probed),
            None => ("99999.0.0".to_string(), NodeVersionSource::Synthetic),
        };
        Self {
            node_version,
            node_source,
            os: pnpm_graph_hasher::host_platform(),
            cpu: pnpm_graph_hasher::host_arch(),
            libc: pnpm_graph_hasher::host_libc(),
            supported_architectures: None,
            engine_strict: false,
        }
    }

    /// Build the host context with a caller-supplied engine-strict policy and
    /// optional Node.js version override (the `engineStrict` / `nodeVersion`
    /// config settings).
    ///
    /// An explicit `node_version` is authoritative for installability checks:
    /// no `node --version` probe runs and `node_source` is
    /// [`NodeVersionSource::Override`]. A leading `v` (as in `process.version` / `node --version`, e.g. `v22.11.0`) is
    /// stripped so the value parses as exact semver, matching the auto-detect
    /// path. `None` falls back to [`Self::detect`], then overrides
    /// `engine_strict`.
    #[must_use]
    pub fn detect_with(engine_strict: bool, node_version: Option<String>) -> Self {
        match node_version.map(|version| normalize_node_version(&version)) {
            Some(node_version) => Self {
                node_version,
                node_source: NodeVersionSource::Override,
                os: pnpm_graph_hasher::host_platform(),
                cpu: pnpm_graph_hasher::host_arch(),
                libc: pnpm_graph_hasher::host_libc(),
                supported_architectures: None,
                engine_strict,
            },
            None => Self { engine_strict, ..Self::detect() },
        }
    }
}
/// Canonicalize a Node.js version string for the engine check: trim surrounding
/// whitespace and drop a single leading `v` (`v22.11.0` → `22.11.0`) so a value
/// copied from `process.version` / `node --version` parses as exact semver.
pub(super) fn normalize_node_version(version: &str) -> String {
    let trimmed = version.trim();
    trimmed
        .strip_prefix('v')
        .unwrap_or(trimmed)
        .to_string()
}
pub fn check_installability(
    package_id: &str,
    manifest: &PackageInstallabilityManifest,
    options: &InstallabilityOptions<'_>,
) -> Result<Option<InstallabilityError>, Box<InstallabilityError>> {
    let manifest = if options.optional {
        manifest_with_inferred_platform(manifest)
    } else {
        Cow::Borrowed(manifest)
    };
    check_package(package_id, manifest.as_ref(), options)
        .map_err(InstallabilityError::InvalidNodeVersion)
        .map_err(Box::new)
}
#[must_use]
pub fn manifest_with_inferred_platform(
    manifest: &PackageInstallabilityManifest,
) -> Cow<'_, PackageInstallabilityManifest> {
    let Some(platform) = inferred_platform(
        &manifest.name,
        WantedPlatformRef {
            os: manifest.os.as_deref(),
            cpu: manifest.cpu.as_deref(),
            libc: manifest.libc.as_deref(),
        },
    ) else {
        return Cow::Borrowed(manifest);
    };
    Cow::Owned(PackageInstallabilityManifest {
        name: manifest.name.clone(),
        engines: manifest.engines.clone(),
        os: platform.os,
        cpu: platform.cpu,
        libc: platform.libc,
    })
}
#[must_use]
pub fn platform_manifest_from_resolve_result(
    result: &ResolveResult,
    fallback_alias: Option<&str>,
) -> PackageInstallabilityManifest {
    let manifest = result.package.manifest.as_deref();
    PackageInstallabilityManifest {
        name: result.package.name_ver
            .as_ref()
            .map(|name_ver| name_ver.name.to_string())
            .or_else(|| {
                manifest
                    .and_then(|manifest| manifest.get("name"))
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
            })
            .or_else(|| result.alias.clone())
            .or_else(|| fallback_alias.map(ToString::to_string))
            .unwrap_or_default(),
        engines: None,
        cpu: read_string_list(manifest, "cpu"),
        os: read_string_list(manifest, "os"),
        libc: read_string_list(manifest, "libc"),
    }
}
pub(super) fn read_string_list(manifest: Option<&Value>, key: &str) -> Option<Vec<String>> {
    let value = manifest?.get(key)?;
    let out: Vec<String> = match value {
        Value::String(value) => vec![value.clone()],
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .map(ToString::to_string)
            .collect(),
        _ => Vec::new(),
    };
    (!out.is_empty()).then_some(out)
}
/// True if any package metadata row in the lockfile declares an
/// `engines` / `cpu` / `os` / `libc` constraint pacquet would need
/// to evaluate, or is a registry tool with per-platform archives, or any
/// optional snapshot's package name infers a platform constraint its
/// metadata row doesn't declare.
/// Short-circuits on the first hit. When this returns false, both
/// [`compute_skipped_snapshots`](crate::installability::compute_skipped_snapshots) and the caller can short-circuit:
/// no need to spawn `node --version` or build the host context,
/// because the verdict is unconditionally an empty skip set.
///
/// `pub` so `install_frozen_lockfile` can gate the host detection
/// on it, the spawn is otherwise on the critical path of
/// `CreateVirtualStore::run` and serializes ~100ms of node-binary
/// startup with extraction.
#[must_use]
pub fn any_installability_constraint(
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
    packages: &HashMap<PackageKey, PackageMetadata>,
) -> bool {
    packages.iter().any(|(key, metadata)| metadata_has_meaningful_constraint(key, metadata))
        || snapshots
            .iter()
            .any(|(snapshot_key, snapshot)| {
                snapshot.optional && {
                    let metadata_key = snapshot_key.without_peer();
                    packages
                        .get(&metadata_key)
                        .is_some_and(|metadata| {
                            inferred_platform(
                                metadata_key.name.bare.as_str(),
                                WantedPlatformRef {
                                    os: metadata.os.as_deref(),
                                    cpu: metadata.cpu.as_deref(),
                                    libc: metadata.libc.as_deref(),
                                },
                            )
                            .is_some()
                        })
                }
            })
}
#[must_use]
pub fn any_optional_installability_constraint(
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
    packages: &HashMap<PackageKey, PackageMetadata>,
) -> bool {
    snapshots
        .iter()
        .any(|(snapshot_key, snapshot)| {
            if !snapshot.optional {
                return false;
            }
            let metadata_key = snapshot_key.without_peer();
            packages
                .get(&metadata_key)
                .is_some_and(|metadata| {
                    metadata_has_meaningful_constraint(&metadata_key, metadata)
                        || inferred_platform(
                            metadata_key.name.bare.as_str(),
                            WantedPlatformRef {
                                os: metadata.os.as_deref(),
                                cpu: metadata.cpu.as_deref(),
                                libc: metadata.libc.as_deref(),
                            },
                        )
                        .is_some()
                })
        })
}
/// True if a single metadata row carries a constraint pacquet would
/// actually evaluate.
pub(super) fn metadata_has_meaningful_constraint(
    metadata_key: &PackageKey,
    metadata: &PackageMetadata,
) -> bool {
    if registry_tool_variations(metadata_key, metadata).is_some() {
        return true;
    }
    let engines_meaningful = metadata.engines
        .as_ref()
        .is_some_and(|engines| engines.contains_key("node") || engines.contains_key("pnpm"));
    engines_meaningful
        || platform_axis_meaningful(metadata.cpu.as_deref())
        || platform_axis_meaningful(metadata.os.as_deref())
        || platform_axis_meaningful(metadata.libc.as_deref())
}
/// One axis of `cpu` / `os` / `libc` carries no constraint when the
/// list is absent, empty, or exactly the `["any"]` sentinel that
/// `check_list` short-circuits as "accept everything".
pub(super) fn platform_axis_meaningful(axis: Option<&[String]>) -> bool {
    match axis {
        None | Some([]) => false,
        Some([only]) if only == "any" => false,
        Some(_) => true,
    }
}
pub(super) fn manifest_from_metadata(
    metadata_key: &PackageKey,
    metadata: &PackageMetadata,
) -> PackageInstallabilityManifest {
    PackageInstallabilityManifest {
        name: metadata_key.name.to_string(),
        engines: metadata.engines
            .as_ref()
            .map(|map| WantedEngine {
                node: map.get("node").cloned(),
                pnpm: map.get("pnpm").cloned(),
            }),
        cpu: metadata.cpu.clone(),
        os: metadata.os.clone(),
        libc: metadata.libc.as_deref().map(<[String]>::to_vec),
    }
}

/// [`check_installability`] of `manifest`, the installability manifest of
/// `metadata`, followed by [`registry_tool_platform_error`] when the check is
/// for an optional dependency. A required tool without an archive for the
/// host fails when the install fetches it.
pub(super) fn check_metadata_installability(
    metadata_key: &PackageKey,
    metadata: &PackageMetadata,
    manifest: &PackageInstallabilityManifest,
    options: &InstallabilityOptions<'_>,
) -> Result<Option<InstallabilityError>, Box<InstallabilityError>> {
    Ok(check_installability(&metadata_key.to_string(), manifest, options)?
        .or_else(|| {
            options.optional
                .then(|| registry_tool_platform_error(metadata_key, metadata, options))
                .flatten()
        }))
}

/// The platform error for a registry tool (`aqua:`, `gh-release:`) that has
/// no archive for the platform an install fetches it for, the one
/// [`crate::runtime_platform_selector`] picks. `wanted` lists every os, cpu,
/// and libc the tool's archives target.
fn registry_tool_platform_error(
    metadata_key: &PackageKey,
    metadata: &PackageMetadata,
    options: &InstallabilityOptions<'_>,
) -> Option<InstallabilityError> {
    let variations = registry_tool_variations(metadata_key, metadata)?;
    let selector = crate::runtime_platform_selector(options.supported_architectures);
    if select_platform_variant(&variations.variants, &selector).is_some() {
        return None;
    }
    let targets = || variations.variants.iter().flat_map(|variant| &variant.targets);
    let wanted = WantedPlatform {
        os: distinct(targets().map(|target| &target.os)),
        cpu: distinct(targets().map(|target| &target.cpu)),
        libc: distinct(targets().filter_map(|target| target.libc.as_ref())),
    };
    Some(InstallabilityError::Platform(UnsupportedPlatformError::for_host(
        metadata_key.to_string(),
        wanted,
        [options.current_os, options.current_cpu, options.current_libc],
    )))
}

fn registry_tool_variations<'a>(
    metadata_key: &PackageKey,
    metadata: &'a PackageMetadata,
) -> Option<&'a VariationsResolution> {
    metadata_key.suffix.registry_tool()?;
    match &metadata.resolution {
        LockfileResolution::Variations(variations) => Some(variations),
        _ => None,
    }
}

fn distinct<'a>(values: impl Iterator<Item = &'a String>) -> Option<Vec<String>> {
    let values: std::collections::BTreeSet<&String> = values.collect();
    (!values.is_empty()).then(|| values.into_iter().cloned().collect())
}
