use super::{
    DependenciesGraphToLockfileError,
    importers::{
        real_name,
        self_aliased_file_ver,
    },
    optional_children_of,
};
use pnpm_lockfile::{
    BundledDependencies,
    LockfileFormError,
    LockfileFormOptions,
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    PkgName,
    PkgNameVerPeer,
    PkgVerPeer,
    RegistryOptions,
    SnapshotDepRef,
    SnapshotEntry,
    registry_for_package,
    registry_server_type,
};
use pnpm_resolving_deps_resolver::{
    DepPath,
    DependenciesGraph,
    DependenciesGraphNode,
};
use rayon::prelude::*;
use serde_json::Value;
use std::collections::{
    BTreeMap,
    HashMap,
};

mod directory;

pub(super) type PackagesAndSnapshots =
    (HashMap<PackageKey, PackageMetadata>, HashMap<PackageKey, SnapshotEntry>);
/// Registry configuration and prior package records used to serialize package metadata.
pub struct PackageMetadataSources<'a> {
    pub lockfile_format: pnpm_lockfile::LockfileFormat,
    /// Registry routes keyed by `@scope`, plus `default`, as
    /// [`registry_for_package`] takes them.
    pub registries: &'a HashMap<String, String>,
    pub registries_by_prefix: &'a HashMap<String, String>,
    pub registry_options_by_url: &'a BTreeMap<String, RegistryOptions>,
    pub lockfile_include_tarball_url: bool,
    pub previous_packages: Option<&'a HashMap<PackageKey, PackageMetadata>>,
}
/// Walk the depPath-keyed [`DependenciesGraph`] and emit the matching
/// `(PackageMetadata, SnapshotEntry)` pair for each node, fanned out
/// across the two top-level maps the v9 lockfile splits.
///
/// Multiple snapshot entries (peer variants) share one packages entry,
/// so the loop dedupes by peer-stripped key.
///
/// `optional_overrides` carries the corrected `optional` flag per
/// depPath produced by [`compute_corrected_optional`](crate::dependencies_graph_to_lockfile::compute_corrected_optional); a missing
/// entry falls back to [`DependenciesGraphNode::optional`].
pub(super) fn build_packages_and_snapshots(
    graph: &DependenciesGraph,
    optional_overrides: &HashMap<DepPath, bool>,
    sources: &PackageMetadataSources<'_>,
) -> Result<PackagesAndSnapshots, DependenciesGraphToLockfileError> {
    // Every node's snapshot and metadata read only that node plus the
    // shared inputs, so the nodes fan out across the rayon pool; the
    // serial fold below walks them in the graph's iteration order, so
    // the first-of-a-key metadata insert and the first error stay the
    // ones the serial loop would have kept.
    let built: Vec<Result<Option<BuiltNode<'_>>, DependenciesGraphToLockfileError>> = graph
        .values()
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(|node| build_node(node, graph, optional_overrides))
        .collect();

    let mut packages: HashMap<PackageKey, PackageMetadata> = HashMap::new();
    let mut snapshots: HashMap<PackageKey, SnapshotEntry> = HashMap::new();
    for built_node in built {
        let Some(BuiltNode { node, snapshot_key, snapshot }) = built_node? else { continue };
        insert_package_metadata(&mut packages, node, snapshot_key.without_peer(), sources)?;
        snapshots.insert(snapshot_key, snapshot);
    }

    Ok((packages, snapshots))
}
pub(super) struct BuiltNode<'graph> {
    node: &'graph pnpm_resolving_deps_resolver::DependenciesGraphNode,
    snapshot_key: PackageKey,
    snapshot: SnapshotEntry,
}
/// A node's snapshot row under its key; `None` for a workspace link, which
/// has no row of its own.
pub(super) fn build_node<'graph>(
    node: &'graph DependenciesGraphNode,
    graph: &DependenciesGraph,
    optional_overrides: &HashMap<DepPath, bool>,
) -> Result<Option<BuiltNode<'graph>>, DependenciesGraphToLockfileError> {
    let dep_path = node.dep_path.as_str();
    let snapshot_key = match dep_path.parse::<PackageKey>() {
        Ok(snapshot_key) => Ok(snapshot_key),
        // A workspace link is the one node with no row of its own;
        // it resolves as its own importer and pnpm writes it none
        // either.
        Err(_) if dep_path.starts_with("link:") => return Ok(None),
        Err(source) => Err(DependenciesGraphToLockfileError::UnkeyedDepPath {
            dep_path: dep_path.to_string(),
            source: Box::new(source),
        }),
    }?;
    let snapshot = build_snapshot_entry(node, graph, optional_overrides);
    Ok(Some(BuiltNode { node, snapshot_key, snapshot }))
}
/// Record a package's metadata under its peer-stripped key, once. Every
/// later node of the key must carry the resolution the first one recorded,
/// so one key never names two artifacts.
pub(super) fn insert_package_metadata(
    packages: &mut HashMap<PackageKey, PackageMetadata>,
    node: &DependenciesGraphNode,
    metadata_key: PackageKey,
    sources: &PackageMetadataSources<'_>,
) -> Result<(), DependenciesGraphToLockfileError> {
    let (registry, include_tarball_url) = metadata_registry(&metadata_key, sources);
    let lockfile_form = LockfileFormOptions {
        registry,
        server_type: registry_server_type(sources.registry_options_by_url, registry),
        include_tarball_url,
    };
    let entry = match packages.entry(metadata_key) {
        std::collections::hash_map::Entry::Vacant(entry) => entry,
        std::collections::hash_map::Entry::Occupied(entry) => {
            let resolution = lockfile_resolution(node, entry.key(), lockfile_form)
                .map_err(DependenciesGraphToLockfileError::LockfileForm)?;
            if entry.get().resolution == resolution {
                return Ok(());
            }
            return Err(DependenciesGraphToLockfileError::ConflictingResolutions {
                package_key: entry.key().to_string(),
            });
        }
    };
    let mut metadata = build_package_metadata(node, entry.key(), lockfile_form)
        .map_err(DependenciesGraphToLockfileError::LockfileForm)?;
    metadata.specifiers = directory::specifiers(node, entry.key(), sources.lockfile_format)?;
    carry_previous_deprecation(&mut metadata, entry.key(), sources);
    entry.insert(metadata);
    Ok(())
}
fn lockfile_resolution(
    node: &DependenciesGraphNode,
    metadata_key: &PackageKey,
    lockfile_form: LockfileFormOptions<'_>,
) -> Result<LockfileResolution, LockfileFormError> {
    let resolution_version = match metadata_key.suffix.registry_qualified() {
        Some((_, version)) => version.to_string(),
        None => metadata_key.suffix.version().to_string(),
    };
    node.resolve_result.resolution.to_lockfile_form(
        &metadata_key.name.to_string(),
        &resolution_version,
        lockfile_form,
    )
}
/// The registry a package's metadata is written against, and whether its
/// tarball URL has to be written out.
///
/// That registry decides whether the tarball URL is canonical and can be
/// dropped from the entry, so it must be the one an install rebuilds the URL
/// from:
///
/// - a registry-qualified key: the registry it names;
/// - any other key: the registry its scope routes to.
///
/// Fails closed on an alias that cannot be resolved: testing the URL for
/// canonicality against the scope-routed registry could drop a URL that only
/// the named registry can rebuild, leaving a `work:` entry that no install can
/// fetch. Keeping the URL is always recoverable, so an unknown alias forces it
/// to be written.
pub(super) fn metadata_registry<'a>(
    key: &PackageKey,
    sources: &PackageMetadataSources<'a>,
) -> (&'a str, bool) {
    let routed_registry = registry_for_package(sources.registries, &key.name.to_string(), None);
    let Some((registry_name, _)) = key.suffix.registry_qualified() else {
        return (routed_registry, sources.lockfile_include_tarball_url);
    };
    match sources.registries_by_prefix.get(registry_name) {
        Some(named_registry) => (named_registry.as_str(), sources.lockfile_include_tarball_url),
        None => (routed_registry, true),
    }
}
/// `deprecated` is the only registry-mutable field of a published version. An
/// unchanged resolution keeps its recorded deprecation, so neither a registry
/// serving it inconsistently (pnpm/pnpm#13846) nor a stale metadata cache
/// (pnpm/pnpm#5772) can rewrite it.
pub(super) fn carry_previous_deprecation(
    metadata: &mut PackageMetadata,
    key: &PackageKey,
    sources: &PackageMetadataSources<'_>,
) {
    if let Some(previous) = sources.previous_packages.and_then(|prev| prev.get(key))
        && previous.deprecated.is_some()
        && previous.resolution == metadata.resolution
    {
        metadata.deprecated.clone_from(&previous.deprecated);
    }
}
/// Build the per-`(name, version)` [`PackageMetadata`] block for the
/// lockfile's `packages:` map.
///
/// Covers the per-package half only, the per-snapshot fields
/// `dependencies` / `optionalDependencies` / `transitivePeerDependencies` /
/// `optional` / `patched` go on the snapshot below.
pub(super) fn build_package_metadata(
    node: &DependenciesGraphNode,
    metadata_key: &PackageKey,
    lockfile_form: LockfileFormOptions<'_>,
) -> Result<PackageMetadata, LockfileFormError> {
    let manifest = node.resolve_result.package.manifest.as_deref();
    let (peer_dependencies, peer_dependencies_meta) =
        pnpm_resolving_deps_resolver::lockfile_peer_blocks(node.edges.peer_set.declared());
    let resolution = lockfile_resolution(node, metadata_key, lockfile_form)?;
    Ok(PackageMetadata {
        specifiers: None,
        version: explicit_version(node, metadata_key, &resolution, manifest),
        resolution,
        engines: read_engines(manifest),
        cpu: read_string_list(manifest, "cpu"),
        os: read_string_list(manifest, "os"),
        libc: read_string_or_list(manifest, "libc"),
        deprecated: manifest
            .and_then(|manifest| manifest.get("deprecated"))
            .and_then(Value::as_str)
            .filter(|deprecated| !deprecated.is_empty())
            .map(ToString::to_string),
        has_bin: manifest_has_bin(manifest),
        prepare: None,
        bundled_dependencies: BundledDependencies::from_manifest(manifest),
        peer_dependencies,
        peer_dependencies_meta,
    })
}
/// The manifest's `engines`, without the ranges that constrain nothing.
/// The legacy array form, such as `["node >= 0.8"]`, is not checked for
/// installability, so it is not recorded either.
pub(super) fn read_engines(manifest: Option<&Value>) -> Option<HashMap<String, String>> {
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
/// Record `version` only for non-registry packages (depPath carries
/// a `:`), and only when the manifest declares one and the resolution
/// isn't a local directory. Registry packages omit it because their
/// version is already the depPath suffix.
/// A registry-qualified, `crate:`, or `pypi:` dep path carries the version of its
/// own, so the explicit version field written for other `:`-containing dep
/// paths would be redundant.
pub(super) fn explicit_version(
    node: &DependenciesGraphNode,
    metadata_key: &PackageKey,
    resolution: &LockfileResolution,
    manifest: Option<&Value>,
) -> Option<String> {
    (node.dep_path.as_str().contains(':')
        && metadata_key.suffix.registry_qualified().is_none()
        && metadata_key.suffix.named_tool_version().is_none()
        && !matches!(resolution, LockfileResolution::Directory(_)))
    .then(|| {
        manifest
            .and_then(|manifest| manifest.get("version"))
            .and_then(Value::as_str)
            .filter(|version| pnpm_package_name::is_valid_package_version(version))
            .map(ToString::to_string)
    })
    .flatten()
}
/// Read a JSON array field off the resolver's manifest fragment and flatten it
/// into a `Vec<String>`. `None` when the field is missing or has no string
/// values, malformed metadata is silently dropped.
pub(super) fn read_string_list(manifest: Option<&Value>, key: &str) -> Option<Vec<String>> {
    match manifest?.get(key)? {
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
pub(super) fn read_string_or_list(
    manifest: Option<&Value>,
    key: &str,
) -> Option<pnpm_lockfile::StringOrList> {
    match manifest?.get(key)? {
        Value::String(value) if !value.is_empty() => {
            Some(pnpm_lockfile::StringOrList::String(value.clone()))
        }
        Value::Array(_) => read_string_list(manifest, key).map(pnpm_lockfile::StringOrList::List),
        _ => None,
    }
}
/// `Some(true)` when the manifest declares executable files, recorded as
/// the `hasBin: true` signal; the field is dropped entirely when absent.
pub fn manifest_has_bin(manifest: Option<&Value>) -> Option<bool> {
    let manifest = manifest?;
    let has_bin = manifest
        .get("bin")
        .is_some_and(|value| match value {
            Value::String(s) => !s.is_empty(),
            Value::Object(map) => !map.is_empty(),
            _ => false,
        });
    let has_bin_directory = manifest
        .get("directories")
        .and_then(Value::as_object)
        .and_then(|directories| directories.get("bin"))
        .is_some_and(|value| {
            value
                .as_str()
                .is_some_and(|path| !path.is_empty())
        });
    (has_bin || has_bin_directory).then_some(true)
}
/// Build the per-snapshot [`SnapshotEntry`] for this depPath: the
/// `dependencies` / `optionalDependencies` partition follows the
/// node's own `optionalDependencies` set and peer-optional flag;
/// `transitivePeerDependencies` is sorted; `optional` is sourced from
/// [`compute_corrected_optional`](crate::dependencies_graph_to_lockfile::compute_corrected_optional), which re-derives the flag from the
/// importer graph because the resolver's per-node fold misses
/// transitive descendants on revisits; see
/// <https://github.com/pnpm/pnpm/issues/11916>.
/// `BuildModules` consults this flag to decide whether a build
/// failure is fatal or should be reported via
/// `pnpm:skipped-optional-dependency`.
pub(super) fn build_snapshot_entry(
    node: &DependenciesGraphNode,
    graph: &DependenciesGraph,
    optional_overrides: &HashMap<DepPath, bool>,
) -> SnapshotEntry {
    let optional_children = optional_children_of(node);

    let mut dependencies: HashMap<PkgName, SnapshotDepRef> = HashMap::new();
    let mut optional_dependencies: HashMap<PkgName, SnapshotDepRef> = HashMap::new();
    for (alias, child_dep_path) in &node.edges.children {
        let Ok(alias_name) = PkgName::parse(alias.as_str()) else { continue };
        let Some(child_ref) = snapshot_dep_ref(alias, child_dep_path, graph) else { continue };
        if optional_children.contains(alias.as_str()) {
            optional_dependencies.insert(alias_name, child_ref);
        } else {
            dependencies.insert(alias_name, child_ref);
        }
    }

    let transitive: Vec<String> = {
        let mut list: Vec<String> = node.edges.transitive_peer_dependencies
            .iter()
            .cloned()
            .collect();
        list.sort();
        list
    };

    let optional = optional_overrides
        .get(&node.dep_path)
        .copied()
        .unwrap_or(node.optional);

    SnapshotEntry {
        recorded_peer_bindings: node.recorded_peer_bindings.clone(),
        id: None,
        dependencies: (!dependencies.is_empty()).then_some(dependencies),
        optional_dependencies: (!optional_dependencies.is_empty()).then_some(optional_dependencies),
        transitive_peer_dependencies: (!transitive.is_empty()).then_some(transitive),
        patched: None,
        optional,
    }
}
/// Build the `<alias>: <ref>` value the snapshot writes per child edge.
/// Mirrors importer-side [`importer_dep_version`](crate::dependencies_graph_to_lockfile::importers::importer_dep_version): the `link:` branch
/// emits [`SnapshotDepRef::Link`] for workspace siblings, plain /
/// alias otherwise.
pub(super) fn snapshot_dep_ref(
    alias: &str,
    child_dep_path: &DepPath,
    graph: &DependenciesGraph,
) -> Option<SnapshotDepRef> {
    let dep_path_str = child_dep_path.as_str();
    if let Some(target) = dep_path_str.strip_prefix("link:") {
        return Some(SnapshotDepRef::Link(target.to_string()));
    }
    let real_name = graph.get(child_dep_path).and_then(|n| real_name(&n.resolve_result));
    if let Some(real) = real_name.as_deref() {
        let prefix = format!("{real}@");
        if alias == real
            && let Some(ver) = dep_path_str.strip_prefix(&prefix)
            && let Ok(parsed) = ver.parse::<PkgVerPeer>()
        {
            return Some(SnapshotDepRef::Plain(parsed));
        }
    }
    let key = dep_path_str.parse::<PkgNameVerPeer>().ok()?;
    if let Some(ver) = self_aliased_file_ver(alias, &key) {
        return Some(SnapshotDepRef::Plain(ver.clone()));
    }
    Some(SnapshotDepRef::Alias(key))
}
