use pnpm_lockfile::{
    BundledDependencies,
    LockfileFormError,
    LockfileFormOptions,
    PackageMetadata,
    PeerDependencyMeta,
    StringOrList,
    TarballUrlOptions,
};
use pnpm_package_is_installable::{
    InstallabilityOptions,
    SupportedArchitectures,
    WantedPlatformRef,
    platform_is_supported_with_inference,
};
use pnpm_resolving_resolver_base::ResolveResult;
use serde_json::Value;
use std::collections::HashMap;

pub(crate) fn package_metadata(
    name: &str,
    version: &str,
    result: &ResolveResult,
    tarball_url_options: TarballUrlOptions<'_>,
    lockfile_include_tarball_url: bool,
) -> Result<PackageMetadata, LockfileFormError> {
    let manifest = result.package.manifest.as_deref();
    let TarballUrlOptions { registry, server_type } = tarball_url_options;
    Ok(PackageMetadata {
        specifiers: None,
        resolution: result.resolution.to_lockfile_form(
            name,
            version,
            LockfileFormOptions {
                registry,
                server_type,
                include_tarball_url: lockfile_include_tarball_url,
            },
        )?,
        version: None,
        engines: read_engines(manifest),
        cpu: read_string_list(manifest, "cpu"),
        os: read_string_list(manifest, "os"),
        libc: read_string_or_list(manifest, "libc"),
        deprecated: manifest
            .and_then(|m| m.get("deprecated"))
            .and_then(Value::as_str)
            .map(ToString::to_string),
        has_bin: manifest_has_bin(manifest),
        prepare: None,
        bundled_dependencies: BundledDependencies::from_manifest(manifest),
        peer_dependencies: read_string_map(manifest, "peerDependencies"),
        peer_dependencies_meta: read_peer_dependencies_meta(manifest),
    })
}

pub(crate) fn read_dependency_map(manifest: Option<&Value>, key: &str) -> HashMap<String, String> {
    read_string_map(manifest, key).unwrap_or_default()
}

/// The legacy array form of `engines`, such as `["node >= 0.8"]`, is not
/// checked for installability, so it is not recorded either.
fn read_engines(manifest: Option<&Value>) -> Option<HashMap<String, String>> {
    let engines: HashMap<String, String> = manifest?
        .get("engines")?
        .as_object()?
        .iter()
        .filter_map(|(name, value)| {
            let range = value.as_str()?;
            (range != "*").then(|| (name.clone(), range.to_string()))
        })
        .collect();
    (!engines.is_empty()).then_some(engines)
}

/// Whether the package `name` with `manifest` runs on one of `platforms`,
/// judged from the host described by `host`.
pub(crate) fn runs_on_any(
    name: &str,
    manifest: Option<&Value>,
    platforms: &SupportedArchitectures,
    host: &InstallabilityOptions<'_>,
) -> bool {
    let os = read_string_list(manifest, "os");
    let cpu = read_string_list(manifest, "cpu");
    let libc = read_string_list(manifest, "libc");
    platform_is_supported_with_inference(
        name,
        WantedPlatformRef { os: os.as_deref(), cpu: cpu.as_deref(), libc: libc.as_deref() },
        &InstallabilityOptions { supported_architectures: Some(platforms), ..*host },
    )
}

fn read_string_map(manifest: Option<&Value>, key: &str) -> Option<HashMap<String, String>> {
    let out: HashMap<String, String> = manifest?
        .get(key)?
        .as_object()?
        .iter()
        .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_string())))
        .collect();
    (!out.is_empty()).then_some(out)
}

fn read_string_list(manifest: Option<&Value>, key: &str) -> Option<Vec<String>> {
    match manifest?.get(key)? {
        Value::String(value) if !value.is_empty() => Some(vec![value.clone()]),
        Value::Array(items) => {
            let out: Vec<String> = items
                .iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect();
            (!out.is_empty()).then_some(out)
        }
        _ => None,
    }
}

fn read_string_or_list(manifest: Option<&Value>, key: &str) -> Option<StringOrList> {
    match manifest?.get(key)? {
        Value::String(value) if !value.is_empty() => Some(StringOrList::String(value.clone())),
        Value::Array(_) => read_string_list(manifest, key).map(StringOrList::List),
        _ => None,
    }
}

fn manifest_has_bin(manifest: Option<&Value>) -> Option<bool> {
    let present = match manifest?.get("bin")? {
        Value::String(value) => !value.is_empty(),
        Value::Object(map) => !map.is_empty(),
        _ => false,
    };
    present.then_some(true)
}

fn read_peer_dependencies_meta(
    manifest: Option<&Value>,
) -> Option<HashMap<String, PeerDependencyMeta>> {
    let out: HashMap<String, PeerDependencyMeta> = manifest?
        .get("peerDependenciesMeta")?
        .as_object()?
        .iter()
        .filter_map(|(name, value)| {
            value
                .as_object()?
                .get("optional")?
                .as_bool()
                .filter(|optional| *optional)
                .map(|_| (name.clone(), PeerDependencyMeta { optional: true }))
        })
        .collect();
    (!out.is_empty()).then_some(out)
}
