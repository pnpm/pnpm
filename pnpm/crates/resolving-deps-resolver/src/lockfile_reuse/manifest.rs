use pnpm_lockfile::{
    BundledDependencies,
    Lockfile,
    LockfileEntries,
    PkgName,
    PkgNameVerPeer,
    SnapshotDepRef,
    SnapshotEntry,
    StringOrList,
    VersionPart,
};
use serde_json::{
    Map,
    Value,
};
use std::collections::HashMap;

/// Reconstruct the minimal manifest fragment downstream consumers read
/// off a reused
/// [`ResolveResult`](pnpm_resolving_resolver_base::ResolveResult).
/// Carries the peer / platform / packaging metadata the lockfile records,
/// in the shape it recorded it, so a rewrite re-emits the entry unchanged;
/// omits `dependencies` because a reused node's children come from the
/// snapshot graph, not the manifest.
pub(super) fn synthesize_manifest(
    name: &PkgName,
    version: Option<&str>,
    metadata: &pnpm_lockfile::PackageMetadata,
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

fn snapshot_dep_to_manifest_specifier(dep_ref: &SnapshotDepRef) -> String {
    match dep_ref {
        SnapshotDepRef::Plain(ver_peer) => ver_peer.without_peer().to_string(),
        SnapshotDepRef::Alias(key) => match key.suffix.version() {
            // A git, tarball, or `file:` child is named by its URL or path,
            // which the alias keeps without `npm:`.
            VersionPart::NonSemver(_) | VersionPart::File(_) => {
                key.suffix.without_peer().to_string()
            }
            VersionPart::Semver(_) | VersionPart::RegistryQualified { .. } => {
                format!("npm:{}@{}", key.name, key.suffix.without_peer())
            }
        },
        SnapshotDepRef::Link(target) => format!("link:{target}"),
    }
}

/// Adds the children `lockfile` records for snapshot `key` as the
/// manifest's dependency maps; see [`attach_snapshot_dependencies`].
pub(super) fn attach_locked_dependencies(
    manifest: &mut Value,
    lockfile: &Lockfile,
    key: &PkgNameVerPeer,
) {
    let snapshot = lockfile.snapshots
        .as_ref()
        .and_then(|snaps| snaps.get(key));
    let own_peers = LockfileEntries::from(lockfile).own_peer_bindings(key);
    attach_snapshot_dependencies(manifest, snapshot, |alias| own_peers.binds(alias));
}

/// Adds the snapshot's children as the manifest's dependency maps.
///
/// An `optionalDependencies` child for which `binds_own_peer` holds is left
/// out: it is a resolved optional peer, and an optional dependency is never
/// shadowed by a peer of the same name, so it would stop being a peer. A
/// resolved required peer stays in `dependencies`, where the walk's peer
/// shadowing already handles it.
pub(super) fn attach_snapshot_dependencies(
    manifest: &mut Value,
    snapshot: Option<&SnapshotEntry>,
    binds_own_peer: impl Fn(&PkgName) -> bool,
) {
    let (Value::Object(map), Some(snapshot)) = (manifest, snapshot) else {
        return;
    };
    if let Some(deps) = &snapshot.dependencies {
        map.insert("dependencies".to_string(), manifest_dependency_map(deps, |_| true));
    }
    if let Some(deps) = &snapshot.optional_dependencies {
        map.insert(
            "optionalDependencies".to_string(),
            manifest_dependency_map(deps, |alias| !binds_own_peer(alias)),
        );
    }
}

fn manifest_dependency_map(
    deps: &HashMap<PkgName, SnapshotDepRef>,
    keep: impl Fn(&PkgName) -> bool,
) -> Value {
    Value::Object(
        deps.iter()
            .filter(|(dep_name, _)| keep(dep_name))
            .map(|(dep_name, dep_ref)| {
                (dep_name.to_string(), Value::String(snapshot_dep_to_manifest_specifier(dep_ref)))
            })
            .collect(),
    )
}

fn insert_peer_fields(
    manifest: &mut Map<String, Value>,
    metadata: &pnpm_lockfile::PackageMetadata,
) {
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

fn insert_platform_fields(
    manifest: &mut Map<String, Value>,
    metadata: &pnpm_lockfile::PackageMetadata,
) {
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
