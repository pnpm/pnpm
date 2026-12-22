use super::{
    DepType,
    HashMap,
    HashSet,
    IncludeFilter,
    Install,
    InstallabilityOptions,
    InstalledLayouts,
    ManifestReads,
    PackageKey,
    PackageMetadata,
    Path,
    PeerSatisfactionEdges,
    PkgName,
    PkgNameVerPeer,
    SanitizedRegistries,
    SbomComponent,
    SbomRelationship,
    SnapshotEntry,
    build_purl,
    build_purl_with_encoded_registry,
    confined_importer_dir,
    extract_author,
    extract_bugs_url,
    extract_homepage,
    extract_license,
    extract_repository,
    integrity_string,
    normalize_link_path,
    peer_names_from_manifest,
    platform_incompatible_optional,
    safe_read_project_manifest_from_dir,
};
use std::{
    collections::BTreeMap,
    sync::OnceLock,
};

pub(super) struct WalkContext<'a> {
    pub(super) snapshots: Option<&'a HashMap<PackageKey, SnapshotEntry>>,
    pub(super) packages: Option<&'a HashMap<PackageKey, PackageMetadata>>,
    pub(super) dep_types: &'a HashMap<PackageKey, DepType>,
    pub(super) registries: SanitizedRegistries,
    pub(super) installed: &'a InstalledLayouts,
    pub(super) transitive: TransitiveEdges<'a>,
    pub(super) installability: InstallabilityOptions<'a>,
}

/// The snapshot entries a walk follows past the importers' direct
/// dependencies.
#[derive(Clone, Copy)]
pub(super) struct TransitiveEdges<'a> {
    pub(super) include_optional: bool,
    /// The peer-satisfaction edges to leave out, when the walk excludes a
    /// dependency group.
    pub(super) skipped_peer_edges: Option<&'a PeerSatisfactionEdges>,
}

impl<'a> TransitiveEdges<'a> {
    /// The edges that classify a package's dependency type, which never
    /// include a peer-satisfaction edge.
    pub(super) fn classifying(
        include: IncludeFilter,
        peer_edges: &'a PeerSatisfactionEdges,
    ) -> Self {
        TransitiveEdges {
            include_optional: include.optional_dependencies,
            skipped_peer_edges: Some(peer_edges),
        }
    }

    /// The edges the component walk follows, which include the
    /// peer-satisfaction edges when `include` has every group.
    pub(super) fn walking(include: IncludeFilter, peer_edges: &'a PeerSatisfactionEdges) -> Self {
        TransitiveEdges {
            include_optional: include.optional_dependencies,
            skipped_peer_edges: include.excludes_a_group().then_some(peer_edges),
        }
    }

    /// The snapshots `snapshot`, stored under `key`, leads to.
    pub(super) fn children(
        self,
        key: &'a PkgNameVerPeer,
        snapshot: &'a SnapshotEntry,
    ) -> impl Iterator<Item = PkgNameVerPeer> + 'a {
        static FOLLOW_EVERY_EDGE: OnceLock<PeerSatisfactionEdges> = OnceLock::new();
        self.skipped_peer_edges
            .unwrap_or_else(|| FOLLOW_EVERY_EDGE.get_or_init(PeerSatisfactionEdges::default))
            .followed_entries(key, snapshot, self.include_optional)
            .filter_map(|(alias, dep_ref)| dep_ref.resolve(alias))
    }
}

/// The collections the importer walk fills.
#[derive(Default)]
pub(super) struct WalkStores {
    /// Keyed by purl, so the components come out in purl order.
    pub(super) components_map: BTreeMap<String, SbomComponent>,
    pub(super) relationships: Vec<SbomRelationship>,
    /// Keyed by install as well, see [`Install::id`].
    pub(super) visited: HashSet<(PackageKey, usize)>,
    pub(super) parent_purl_by_importer: HashMap<String, String>,
    pub(super) queue: Vec<String>,
    pub(super) visited_importers: HashSet<String>,
    pub(super) manifests: ManifestReads,
}

/// What the importer walk accumulates.
struct ImporterWalk<'a> {
    components_map: &'a mut BTreeMap<String, SbomComponent>,
    relationships: &'a mut Vec<SbomRelationship>,
    visited: &'a mut HashSet<(PackageKey, usize)>,
    /// The parent purl for each importer: the root for selected importers,
    /// its workspace component for importers reached only through links.
    parent_purl_by_importer: &'a mut HashMap<String, String>,
    queue: &'a mut Vec<String>,
    manifests: &'a mut ManifestReads,
}

impl ImporterWalk<'_> {
    /// Adds a linked workspace project's component, described by the
    /// project's own manifest. A sibling already recorded keeps its
    /// component, which becomes production when reached as production.
    fn record_workspace_component(&mut self, component: SbomComponent) {
        if let Some(existing) = self.components_map.get_mut(&component.purl) {
            if component.dep_type == DepType::ProdOnly && existing.dep_type == DepType::DevOnly {
                existing.dep_type = DepType::ProdOnly;
            }
            if existing.license_texts.is_empty() && !component.license_texts.is_empty() {
                existing.license_texts = component.license_texts;
            }
            return;
        }
        self.manifests.mark_described(component.purl.clone());
        self.components_map.insert(component.purl.clone(), component);
    }
}

/// The inputs every importer's collection reads.
pub(super) struct ImporterComponents<'a> {
    pub(super) lockfile: &'a pnpm_lockfile::Lockfile,
    pub(super) lockfile_dir: &'a Path,
    pub(super) include: IncludeFilter,
    pub(super) exclude_peers: bool,
    pub(super) root_purl: &'a str,
    pub(super) ctx: &'a WalkContext<'a>,
}

fn collect_importer_components(
    inputs: &ImporterComponents<'_>,
    importer_id: &str,
    importer: &pnpm_lockfile::ProjectSnapshot,
    walk: &mut ImporterWalk<'_>,
) -> miette::Result<()> {
    let parent_purl = walk.parent_purl_by_importer
        .get(importer_id)
        .cloned()
        .unwrap_or_else(|| inputs.root_purl.to_owned());

    let importer_peer_names = importer_peer_names(inputs, importer_id)?;
    let (dev_dep_names, prod_dep_names) = importer_dependency_names(importer);

    let dep_maps = included_importer_dependencies(inputs.include, importer);
    for (name, spec) in dep_maps.into_iter().flatten().flatten() {
        if importer_peer_names.contains(&name.to_string()) {
            continue;
        }
        let dev_only = dev_dep_names.contains(&name.to_string())
            && !prod_dep_names.contains(&name.to_string());
        let linked = collect_linked_workspace_component(
            inputs,
            importer_id,
            name,
            spec,
            &parent_purl,
            dev_only,
            walk,
        )?;
        if linked {
            continue;
        }
        if let Some(snapshot_key) = spec.version.resolved_key(name) {
            walk_snapshot(
                &snapshot_key,
                parent_purl.clone(),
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
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::needless_borrowed_parameters,
        reason = "Only a dependency linked to a workspace importer copies the parent purl, and the caller shares one borrowed purl across every dependency."
    )
)]
fn collect_linked_workspace_component(
    inputs: &ImporterComponents<'_>,
    importer_id: &str,
    name: &PkgName,
    spec: &pnpm_lockfile::ResolvedDependencySpec,
    parent_purl: &str,
    dev_only: bool,
    walk: &mut ImporterWalk<'_>,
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
        .unwrap_or(&name.to_string())
        .to_string();
    let ws_version = ws_manifest
        .get("version")
        .and_then(|value| value.as_str())
        .unwrap_or("0.0.0")
        .to_string();
    let mut component = workspace_component(&ws_manifest, ws_name, ws_version, dev_only);
    let ws_purl = component.purl.clone();
    walk.relationships.push(SbomRelationship { from: parent_purl.to_owned(), to: ws_purl.clone() });
    let should_read_license_texts = inputs.ctx.installed.reads_installed_packages()
        && walk.components_map
            .get(&ws_purl)
            .is_none_or(|existing| existing.license_texts.is_empty());
    if should_read_license_texts {
        component.license_texts = walk.manifests.read_license_texts(&ws_dir);
    }
    walk.record_workspace_component(component);
    walk.parent_purl_by_importer.entry(target_id.clone()).or_insert(ws_purl);
    walk.queue.push(target_id);
    Ok(true)
}

/// The SBOM component describing a linked workspace project.
fn workspace_component(
    ws_manifest: &serde_json::Value,
    name: String,
    version: String,
    dev_only: bool,
) -> SbomComponent {
    SbomComponent {
        purl: build_purl(&name, &version),
        name,
        version,
        dep_type: if dev_only { DepType::DevOnly } else { DepType::ProdOnly },
        integrity: None,
        tarball_url: None,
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
    initial_key: &PkgNameVerPeer,
    initial_parent_purl: String,
    ctx: &WalkContext<'_>,
    install: Option<Install<'_>>,
    walk: &mut ImporterWalk<'_>,
) -> miette::Result<()> {
    let install_id = install.map(|install| install.id).unwrap_or_default();
    let layout = install.map(|install| install.layout);
    let mut queue: Vec<(PkgNameVerPeer, String)> = vec![(initial_key.clone(), initial_parent_purl)];

    while let Some((key, parent_purl)) = queue.pop() {
        let pkg_meta = ctx.packages.and_then(|pkgs| pkgs.get(&key.without_peer()));
        if skipped_optional_package(&key, pkg_meta, ctx) {
            continue;
        }
        let locked = snapshot_component(&key, pkg_meta, ctx)?;
        let purl = locked.purl.clone();
        walk.relationships.push(SbomRelationship { from: parent_purl, to: purl.clone() });
        let first_visit = walk.visited.insert((key.clone(), install_id));
        let component = walk.components_map.entry(purl.clone()).or_insert(locked);
        walk.manifests.describe(component, &key, layout);
        if !first_visit {
            continue;
        }
        mark_production_variant(component, &key, ctx);
        enqueue_snapshot_children(&mut queue, &key, &purl, ctx);
    }
    Ok(())
}

/// Peer variants of one package share a purl and so one component. Whichever
/// variant the walk reaches first, one reachable as production makes the
/// component production.
fn mark_production_variant(
    component: &mut SbomComponent,
    key: &PkgNameVerPeer,
    ctx: &WalkContext<'_>,
) {
    if ctx.dep_types.get(key) != Some(&DepType::DevOnly) {
        component.dep_type = DepType::ProdOnly;
    }
}

fn snapshot_version(key: &PkgNameVerPeer, pkg_meta: Option<&PackageMetadata>) -> String {
    pkg_meta
        .and_then(|meta| meta.version.clone())
        .or_else(|| key.suffix.registry_version().map(ToString::to_string))
        .unwrap_or_else(|| key.suffix.version().to_string())
}

fn enqueue_snapshot_children(
    queue: &mut Vec<(PkgNameVerPeer, String)>,
    key: &PkgNameVerPeer,
    parent_purl: &str,
    ctx: &WalkContext<'_>,
) {
    let Some(snapshot) = ctx.snapshots.and_then(|snapshots| snapshots.get(key)) else {
        return;
    };
    queue.extend(
        ctx.transitive
            .children(key, snapshot)
            .map(|child| (child, parent_purl.to_owned())),
    );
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
) -> miette::Result<SbomComponent> {
    let name = key.name.to_string();
    let version = snapshot_version(key, pkg_meta);
    let named_registry = ctx.registries.resolve_named(key)?;
    let purl = build_purl_with_encoded_registry(
        &name,
        &version,
        named_registry.map(|entry| entry.encoded_repository_url.as_str()),
    );
    Ok(SbomComponent {
        purl,
        integrity: pkg_meta.and_then(|meta| integrity_string(&meta.resolution)),
        tarball_url: pkg_meta.and_then(|meta| {
            ctx.registries.tarball_url_for_component(
                &meta.resolution,
                &name,
                &version,
                named_registry,
            )
        }),
        name,
        version,
        dep_type: ctx.dep_types
            .get(key)
            .copied()
            .unwrap_or(DepType::ProdOnly),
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
    for importer_id in &stores.queue {
        stores.parent_purl_by_importer.insert(importer_id.clone(), inputs.root_purl.to_owned());
    }
    let mut walk = ImporterWalk {
        components_map: &mut stores.components_map,
        relationships: &mut stores.relationships,
        visited: &mut stores.visited,
        parent_purl_by_importer: &mut stores.parent_purl_by_importer,
        queue: &mut stores.queue,
        manifests: &mut stores.manifests,
    };
    while let Some(importer_id) = walk.queue.pop() {
        if !stores.visited_importers.insert(importer_id.clone()) {
            continue;
        }
        let Some(importer) = inputs.lockfile.importers.get(importer_id.as_str()) else {
            continue;
        };
        collect_importer_components(inputs, &importer_id, importer, &mut walk)?;
    }
    Ok(())
}

fn importer_dependency_names(
    importer: &pnpm_lockfile::ProjectSnapshot,
) -> (HashSet<String>, HashSet<String>) {
    let dev_dep_names: HashSet<String> = importer.dev_dependencies
        .as_ref()
        .map(|deps| {
            deps.keys()
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();
    let prod_dep_names: HashSet<String> = importer.dependencies
        .iter()
        .chain(importer.optional_dependencies.iter())
        .flat_map(|deps| deps.keys())
        .map(ToString::to_string)
        .collect();

    (dev_dep_names, prod_dep_names)
}

fn included_importer_dependencies(
    include: IncludeFilter,
    importer: &pnpm_lockfile::ProjectSnapshot,
) -> [Option<&pnpm_lockfile::ResolvedDependencyMap>; 3] {
    [
        include.dependencies.then_some(importer.dependencies.as_ref()).flatten(),
        include.dev_dependencies.then_some(importer.dev_dependencies.as_ref()).flatten(),
        include
            .includes_project_optional_dependencies()
            .then_some(importer.optional_dependencies.as_ref())
            .flatten(),
    ]
}
