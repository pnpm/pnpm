use super::{
    BomRef,
    DepType,
    SbomComponent,
    SbomRelationship,
    collection::sorted_importer_dependencies,
    confined_importer_dir,
    installed_layouts::{
        Install,
        InstalledLayouts,
    },
    manifest_reads::ManifestReads,
    metadata::{
        SanitizedRegistries,
        build_purl,
        build_purl_with_encoded_registry,
        extract_bugs_url,
        extract_repository,
        integrity_string,
        normalize_link_path,
        peer_names_from_manifest,
        platform_incompatible_optional,
    },
    tools::{
        platform_downloads,
        sole_binary,
        tool_purl,
    },
};
use pnpm_lockfile::{
    PackageKey,
    PackageMetadata,
    PeerSatisfactionEdges,
    PkgName,
    PkgNameVerPeer,
    SnapshotEntry,
};
use pnpm_modules_yaml::IncludedDependencies as IncludeFilter;
use pnpm_package_is_installable::InstallabilityOptions;
use pnpm_package_manifest::{
    extract_author,
    extract_homepage,
    extract_license,
    safe_read_project_manifest_from_dir,
};
use std::{
    collections::{
        BTreeMap,
        HashMap,
        HashSet,
        hash_map::Entry,
    },
    hash::Hash,
    path::Path,
};

pub(super) struct WalkContext<'a> {
    pub(super) snapshots: Option<&'a HashMap<PackageKey, SnapshotEntry>>,
    pub(super) packages: Option<&'a HashMap<PackageKey, PackageMetadata>>,
    pub(super) registries: SanitizedRegistries,
    pub(super) installed: &'a InstalledLayouts,
    pub(super) transitive: &'a TransitiveEdges,
    pub(super) installability: InstallabilityOptions<'a>,
}

/// The snapshot entries a walk follows past the importers' direct
/// dependencies.
pub(super) struct TransitiveEdges {
    pub(super) include: IncludeFilter,
    pub(super) peers: PeerSatisfactionEdges,
}

impl TransitiveEdges {
    fn children(
        &self,
        key: &PackageKey,
        snapshot: &SnapshotEntry,
        dep_type: DepType,
    ) -> Vec<(PackageKey, DepType)> {
        let optional =
            snapshot.optional_dependencies.as_ref().filter(|_| self.include.optional_dependencies);
        let mut children = Vec::new();
        for (alias, dep_ref) in snapshot.dependencies
            .iter()
            .chain(optional)
            .flatten()
        {
            let peer = self.peers.contains(key, alias);
            if peer && self.include.excludes_a_group() {
                continue;
            }
            if let Some(child) = dep_ref.resolve(alias) {
                children.push((child, if peer { DepType::PeerOnly } else { dep_type }));
            }
        }
        children.sort_by_cached_key(|(child, _)| child.to_string());
        children
    }
}

/// The collections the importer walk fills.
#[derive(Default)]
pub(super) struct WalkStores {
    /// Keyed by [`SbomComponent::bom_ref`], so the components come out in its
    /// order.
    pub(super) components_map: BTreeMap<BomRef, SbomComponent>,
    pub(super) relationships: Vec<SbomRelationship>,
    /// Keyed by install as well, see [`Install::id`].
    pub(super) visited: HashMap<(PackageKey, usize), DepType>,
    pub(super) parent_ref_by_importer: HashMap<String, BomRef>,
    pub(super) queue: Vec<(String, DepType)>,
    pub(super) visited_importers: HashMap<String, DepType>,
    pub(super) manifests: ManifestReads,
}

impl WalkStores {
    /// Adds a linked workspace project's component, described by the
    /// project's own manifest. A sibling already recorded keeps its
    /// component, which becomes production when reached as production.
    fn record_workspace_component(&mut self, component: SbomComponent) {
        if let Some(existing) = self.components_map.get_mut(&component.bom_ref) {
            existing.dep_type = existing.dep_type.max(component.dep_type);
            return;
        }
        self.manifests.mark_described(component.bom_ref.clone());
        self.components_map.insert(component.bom_ref.clone(), component);
    }
}

/// The inputs every importer's collection reads.
pub(super) struct ImporterComponents<'a> {
    pub(super) lockfile: &'a pnpm_lockfile::Lockfile,
    pub(super) lockfile_dir: &'a Path,
    pub(super) exclude_peers: bool,
    pub(super) root_ref: &'a BomRef,
    pub(super) ctx: &'a WalkContext<'a>,
}

fn collect_importer_components(
    inputs: &ImporterComponents<'_>,
    importer_id: &str,
    importer: &pnpm_lockfile::ProjectSnapshot,
    parent_type: DepType,
    walk: &mut WalkStores,
) -> miette::Result<()> {
    let parent_ref = walk.parent_ref_by_importer
        .get(importer_id)
        .cloned()
        .unwrap_or_else(|| inputs.root_ref.clone());

    let importer_peer_names = importer_peer_names(inputs, importer_id)?;

    for (name, spec, group) in sorted_importer_dependencies(inputs.ctx.transitive.include, importer)
    {
        if importer_peer_names.contains(&name.to_string()) {
            continue;
        }
        let dep_type = parent_type.min(group);
        let linked = collect_linked_workspace_component(
            inputs,
            importer_id,
            name,
            spec,
            &parent_ref,
            dep_type,
            walk,
        )?;
        if linked {
            continue;
        }
        if let Some(snapshot_key) = spec.version.resolved_key(name) {
            walk_snapshot(
                snapshot_key,
                dep_type,
                parent_ref.clone(),
                inputs.ctx,
                inputs.ctx.installed.for_importer(importer_id),
                walk,
            )?;
        }
    }
    Ok(())
}

/// The peer dependency names the importer's own manifest declares, when
/// peers are left out of the SBOM.
fn importer_peer_names(
    inputs: &ImporterComponents<'_>,
    importer_id: &str,
) -> miette::Result<HashSet<String>> {
    if !inputs.exclude_peers {
        return Ok(HashSet::new());
    }
    let Some(dir) = confined_importer_dir(inputs.lockfile_dir, importer_id) else {
        return Ok(HashSet::new());
    };
    Ok(safe_read_project_manifest_from_dir(&dir)?
        .map(|manifest| peer_names_from_manifest(&manifest))
        .unwrap_or_default())
}

/// Record a `link:` dependency that resolves to another workspace
/// importer as a component of its own, and queue that importer so its
/// dependencies hang off it. `false` when the dependency is not one.
fn collect_linked_workspace_component(
    inputs: &ImporterComponents<'_>,
    importer_id: &str,
    name: &PkgName,
    spec: &pnpm_lockfile::ResolvedDependencySpec,
    parent_ref: &BomRef,
    dep_type: DepType,
    walk: &mut WalkStores,
) -> miette::Result<bool> {
    let Some(link_target) = spec.version.as_link_target() else {
        return Ok(false);
    };
    let Some(target_id) = normalize_link_path(importer_id, link_target) else {
        return Ok(false);
    };
    if !inputs.lockfile.importers.contains_key(target_id.as_str()) {
        return Ok(false);
    }
    let Some(ws_dir) = confined_importer_dir(inputs.lockfile_dir, &target_id) else {
        return Ok(false);
    };
    let Some(ws_manifest) = safe_read_project_manifest_from_dir(&ws_dir)? else {
        return Ok(false);
    };
    let ws_name = ws_manifest
        .get("name")
        .and_then(|value| value.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| name.to_string());
    let ws_version = ws_manifest
        .get("version")
        .and_then(|value| value.as_str())
        .unwrap_or("0.0.0")
        .to_string();
    let mut component = workspace_component(&ws_manifest, ws_name, ws_version, dep_type);
    let ws_ref = component.bom_ref.clone();
    walk.relationships.push(SbomRelationship { from: parent_ref.clone(), to: ws_ref.clone() });
    if inputs.ctx.installed.reads_installed_packages() && !walk.components_map.contains_key(&ws_ref)
    {
        component.license_texts = walk.manifests.read_license_texts(&ws_dir);
    }
    walk.record_workspace_component(component);
    walk.parent_ref_by_importer.entry(target_id.clone()).or_insert(ws_ref);
    walk.queue.push((target_id, dep_type));
    Ok(true)
}

/// The SBOM component describing a linked workspace project.
fn workspace_component(
    ws_manifest: &serde_json::Value,
    name: String,
    version: String,
    dep_type: DepType,
) -> SbomComponent {
    let purl = build_purl(&name, &version);
    SbomComponent {
        bom_ref: BomRef::from_purl(purl.clone()),
        purl,
        name,
        version,
        dep_type,
        integrity: None,
        tarball_url: None,
        platform_downloads: Vec::new(),
        license: extract_license(ws_manifest),
        license_texts: Vec::new(),
        description: ws_manifest
            .get("description")
            .and_then(|value| value.as_str())
            .map(ToString::to_string),
        author: extract_author(ws_manifest),
        homepage: extract_homepage(ws_manifest),
        repository: extract_repository(ws_manifest),
        bugs_url: extract_bugs_url(ws_manifest),
    }
}

fn walk_snapshot(
    initial_key: PkgNameVerPeer,
    initial_type: DepType,
    initial_parent_ref: BomRef,
    ctx: &WalkContext<'_>,
    install: Option<Install<'_>>,
    walk: &mut WalkStores,
) -> miette::Result<()> {
    let install_id = install.map(|install| install.id).unwrap_or_default();
    let mut queue = vec![(initial_key, initial_type, initial_parent_ref)];

    while let Some((key, dep_type, parent_ref)) = queue.pop() {
        let pkg_meta = ctx.packages.and_then(|pkgs| pkgs.get(&key.without_peer()));
        if skipped_optional_package(&key, pkg_meta, ctx) {
            continue;
        }
        let locked = snapshot_component(&key, pkg_meta, ctx, dep_type)?;
        let bom_ref = locked.bom_ref.clone();
        walk.relationships.push(SbomRelationship { from: parent_ref, to: bom_ref.clone() });
        let component = walk.components_map.entry(bom_ref.clone()).or_insert(locked);
        walk.manifests.describe(component, &key, install.map(|install| install.layout));
        component.dep_type = component.dep_type.max(dep_type);
        if !should_walk(&mut walk.visited, (key.clone(), install_id), dep_type) {
            continue;
        }
        enqueue_snapshot_children(&mut queue, &key, dep_type, &bom_ref, ctx);
    }
    Ok(())
}

fn enqueue_snapshot_children(
    queue: &mut Vec<(PackageKey, DepType, BomRef)>,
    key: &PackageKey,
    dep_type: DepType,
    parent_ref: &BomRef,
    ctx: &WalkContext<'_>,
) {
    let Some(snapshot) = ctx.snapshots.and_then(|snapshots| snapshots.get(key)) else {
        return;
    };
    for (child, child_type) in ctx.transitive.children(key, snapshot, dep_type) {
        queue.push((child, child_type, parent_ref.clone()));
    }
}

/// A stronger path must reach the descendants even when the component
/// was already collected through a peer or development dependency.
fn should_walk<Key: Eq + Hash>(
    visited: &mut HashMap<Key, DepType>,
    key: Key,
    dep_type: DepType,
) -> bool {
    match visited.entry(key) {
        Entry::Occupied(entry) if *entry.get() >= dep_type => false,
        entry => {
            entry.insert_entry(dep_type);
            true
        }
    }
}

fn snapshot_version(key: &PkgNameVerPeer, pkg_meta: Option<&PackageMetadata>) -> String {
    pkg_meta
        .and_then(|meta| meta.version.clone())
        .or_else(|| key.suffix.registry_version().map(ToString::to_string))
        .unwrap_or_else(|| key.suffix.version().to_string())
}

/// Whether the package is an optional dependency this host cannot
/// install, and so is not part of the installed set the SBOM describes.
///
/// `--lockfile-only` describes the whole lockfile graph,
/// platform-independently.
fn skipped_optional_package(
    key: &PkgNameVerPeer,
    pkg_meta: Option<&pnpm_lockfile::PackageMetadata>,
    ctx: &WalkContext<'_>,
) -> bool {
    if !ctx.installed.reads_installed_packages() {
        return false;
    }
    let optional = ctx.snapshots.is_some_and(|snapshots| {
        snapshots.get(key).is_some_and(|snapshot| snapshot.optional)
    });
    platform_incompatible_optional(&key.name.bare, optional, pkg_meta, &ctx.installability)
}

/// The SBOM component describing one locked package, before
/// [`ManifestReads::describe`] adds what its installed manifest carries.
fn snapshot_component(
    key: &PkgNameVerPeer,
    pkg_meta: Option<&PackageMetadata>,
    ctx: &WalkContext<'_>,
    dep_type: DepType,
) -> miette::Result<SbomComponent> {
    let name = key.name.to_string();
    let version = snapshot_version(key, pkg_meta);
    let named_registry = ctx.registries.resolve_named(key)?;
    let resolution = pkg_meta.map(|meta| sole_binary(&meta.resolution));
    let (bom_ref, purl) = if let Some(purl) = tool_purl(key, &version, resolution)? {
        (BomRef::from_tool_key(key), purl)
    } else {
        let purl = build_purl_with_encoded_registry(
            &name,
            &version,
            named_registry.map(|entry| entry.encoded_repository_url.as_str()),
        );
        (BomRef::from_purl(purl.clone()), purl)
    };
    Ok(SbomComponent {
        bom_ref,
        purl,
        integrity: resolution.and_then(integrity_string),
        platform_downloads: resolution.map(platform_downloads).unwrap_or_default(),
        tarball_url: resolution.and_then(|resolution| {
            ctx.registries.tarball_url_for_component(resolution, &name, &version, named_registry)
        }),
        name,
        version,
        dep_type,
        license: None,
        license_texts: Vec::new(),
        description: None,
        author: None,
        homepage: None,
        repository: None,
        bugs_url: None,
    })
}

pub(super) fn walk_importer_components(
    inputs: &ImporterComponents<'_>,
    stores: &mut WalkStores,
) -> miette::Result<()> {
    for (importer_id, _) in &stores.queue {
        stores.parent_ref_by_importer.insert(importer_id.clone(), inputs.root_ref.clone());
    }
    while let Some((importer_id, dep_type)) = stores.queue.pop() {
        if !should_walk(&mut stores.visited_importers, importer_id.clone(), dep_type) {
            continue;
        }
        let Some(importer) = inputs.lockfile.importers.get(importer_id.as_str()) else {
            continue;
        };
        collect_importer_components(inputs, &importer_id, importer, dep_type, stores)?;
    }
    Ok(())
}
