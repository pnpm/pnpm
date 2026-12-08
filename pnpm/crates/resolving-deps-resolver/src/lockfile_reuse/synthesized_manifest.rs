//! The manifest fragment a reused lockfile entry stands in for.

use pnpm_lockfile::{
    BundledDependencies,
    PackageMetadata,
    PkgName,
    StringOrList,
};
use serde_json::{
    Map,
    Value,
};

/// Reconstruct the minimal manifest fragment downstream consumers read
/// off a reused [`ResolveResult`]. Carries the peer / platform /
/// packaging metadata the lockfile records, in the shape it recorded it,
/// so a rewrite re-emits the entry unchanged; omits `dependencies`
/// because a reused node's children come from the snapshot graph, not
/// the manifest.
///
/// [`ResolveResult`]: pnpm_resolving_resolver_base::ResolveResult
pub(super) fn synthesize_manifest(
    name: &PkgName,
    version: Option<&str>,
    metadata: &PackageMetadata,
) -> Value {
    let mut manifest = Map::new();
    manifest.insert("name".to_string(), Value::String(name.to_string()));
    if let Some(version) = version {
        manifest.insert("version".to_string(), Value::String(version.to_string()));
    }
    insert_peer_fields(&mut manifest, metadata);
    insert_platform_fields(&mut manifest, metadata);
    // `has_bin: Some(true)` round-trips as a truthy `bin` so the
    // bundled-manifest bin linker sees a non-empty bin set; the exact
    // bin paths live in the store-index bundled manifest the install
    // pass reads, not here.
    if metadata.has_bin.unwrap_or(false) {
        manifest.insert("bin".to_string(), Value::String(name.to_string()));
    }

    Value::Object(manifest)
}

fn insert_peer_fields(manifest: &mut Map<String, Value>, metadata: &PackageMetadata) {
    if let Some(peers) = metadata.peer_dependencies.as_ref() {
        let map: Map<String, Value> = peers
            .iter()
            .map(|(name, range)| (name.clone(), Value::String(range.clone())))
            .collect();
        manifest.insert("peerDependencies".to_string(), Value::Object(map));
    }
    if let Some(meta) = metadata.peer_dependencies_meta.as_ref() {
        let map: Map<String, Value> = meta
            .iter()
            .map(|(name, entry)| {
                let mut obj = Map::new();
                obj.insert("optional".to_string(), Value::Bool(entry.optional));
                (name.clone(), Value::Object(obj))
            })
            .collect();
        manifest.insert("peerDependenciesMeta".to_string(), Value::Object(map));
    }
    if let Some(engines) = metadata.engines.as_ref() {
        let map: Map<String, Value> = engines
            .iter()
            .map(|(name, range)| (name.clone(), Value::String(range.clone())))
            .collect();
        manifest.insert("engines".to_string(), Value::Object(map));
    }
}

fn insert_platform_fields(manifest: &mut Map<String, Value>, metadata: &PackageMetadata) {
    if let Some(cpu) = metadata.cpu.as_ref() {
        manifest.insert("cpu".to_string(), string_array(cpu));
    }
    if let Some(os) = metadata.os.as_ref() {
        manifest.insert("os".to_string(), string_array(os));
    }
    if let Some(libc) = metadata.libc.as_ref() {
        let value = match libc {
            StringOrList::String(single) => Value::String(single.clone()),
            StringOrList::List(names) => string_array(names),
        };
        manifest.insert("libc".to_string(), value);
    }
    if let Some(deprecated) = metadata.deprecated.as_ref() {
        manifest.insert("deprecated".to_string(), Value::String(deprecated.clone()));
    }
    if let Some(bundled) = metadata.bundled_dependencies.as_ref() {
        let value = match bundled {
            BundledDependencies::Boolean(bundles_all) => Value::Bool(*bundles_all),
            BundledDependencies::Names(names) => string_array(names),
        };
        manifest.insert("bundledDependencies".to_string(), value);
    }
}

fn string_array(items: &[String]) -> Value {
    Value::Array(
        items
            .iter()
            .cloned()
            .map(Value::String)
            .collect(),
    )
}
