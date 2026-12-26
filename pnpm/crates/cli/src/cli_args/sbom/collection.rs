use super::{
    BomRef,
    DepType,
    SbomComponentType,
    SbomResult,
    confined_importer_dir,
    installed_layouts::InstalledLayouts,
    license_texts::LicenseTextMode,
    manifest_reads::ManifestReads,
    metadata::{
        SanitizedRegistries,
        build_purl,
        extract_bugs_url,
        extract_description,
        extract_repository,
    },
    walk::{
        ImporterComponents,
        TransitiveEdges,
        WalkContext,
        WalkStores,
        walk_importer_components,
    },
    workspace::required_sbom_lockfile,
};
use crate::state::State;
use pnpm_lockfile::{
    Lockfile,
    PackageKey,
    PeerSatisfactionEdges,
    PkgName,
    SnapshotEntry,
};
use pnpm_modules_yaml::IncludedDependencies as IncludeFilter;
use pnpm_package_is_installable::InstallabilityOptions;
use pnpm_package_manifest::{
    extract_author,
    extract_license,
    safe_read_project_manifest_from_dir,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::Path,
};

/// Every package's dependency type. A peer-satisfaction edge does not pass
/// the dependent's type on, whatever groups the run includes.
fn detect_dep_types(
    lockfile: &pnpm_lockfile::Lockfile,
    transitive: TransitiveEdges<'_>,
) -> HashMap<PackageKey, DepType> {
    let snapshots = lockfile.snapshots.as_ref();
    let mut dep_types: HashMap<PackageKey, DepType> = HashMap::new();

    let dev_keys =
        importer_roots(lockfile, |importer| std::slice::from_ref(&importer.dev_dependencies));
    let prod_keys =
        importer_roots(lockfile, |importer| std::slice::from_ref(&importer.dependencies));
    let optional_keys =
        importer_roots(lockfile, |importer| std::slice::from_ref(&importer.optional_dependencies));
    let prod_keys = [prod_keys, optional_keys].concat();

    for key in reachable_keys(snapshots, dev_keys, transitive) {
        dep_types.insert(key, DepType::DevOnly);
    }
    // A package the dev walk reached and the prod walk reaches too is
    // production, not dev-only.
    for key in reachable_keys(snapshots, prod_keys, transitive) {
        dep_types.insert(key, DepType::ProdOnly);
    }
    dep_types
}

/// The snapshot keys every importer's chosen dependency maps resolve to.
fn importer_roots<'a>(
    lockfile: &'a pnpm_lockfile::Lockfile,
    maps: impl Fn(
        &'a pnpm_lockfile::ProjectSnapshot,
    ) -> &'a [Option<pnpm_lockfile::ResolvedDependencyMap>],
) -> Vec<PackageKey> {
    lockfile.importers
        .values()
        .map(maps)
        .map(|maps| maps.iter())
        .flat_map(std::iter::Iterator::flatten)
        .flatten()
        .filter_map(|(name, spec)| spec.version.resolved_key(name))
        .collect()
}

/// The dependencies of `importer` that `include` keeps, in name order within each
/// group. Production dependencies come first: when several dependencies share a
/// `bom_ref`, the first one walked describes the component.
pub(super) fn sorted_importer_dependencies(
    include: IncludeFilter,
    importer: &pnpm_lockfile::ProjectSnapshot,
) -> Vec<(&PkgName, &pnpm_lockfile::ResolvedDependencySpec)> {
    let dep_maps = [
        include.dependencies.then_some(importer.dependencies.as_ref()).flatten(),
        include.dev_dependencies.then_some(importer.dev_dependencies.as_ref()).flatten(),
        include
            .includes_project_optional_dependencies()
            .then_some(importer.optional_dependencies.as_ref())
            .flatten(),
    ];
    dep_maps
        .into_iter()
        .flatten()
        .flat_map(|dep_map| {
            let mut dependencies: Vec<_> = dep_map.iter().collect();
            dependencies.sort_by_cached_key(|(name, _)| name.to_string());
            dependencies
        })
        .collect()
}

/// Every package `initial_keys` reach, each listed once.
fn reachable_keys(
    snapshots: Option<&HashMap<PackageKey, SnapshotEntry>>,
    initial_keys: Vec<PackageKey>,
    transitive: TransitiveEdges<'_>,
) -> Vec<PackageKey> {
    let mut walked: HashSet<PackageKey> = HashSet::new();
    let mut reached = Vec::new();
    let mut queue = initial_keys;

    while let Some(key) = queue.pop() {
        if !walked.insert(key.clone()) {
            continue;
        }
        if let Some(snapshot) = snapshots.and_then(|snapshots| snapshots.get(&key)) {
            queue.extend(transitive.children(&key, snapshot));
        }
        reached.push(key);
    }
    reached
}

pub(super) fn collect_components(
    state: &State,
    include: IncludeFilter,
    sbom_type: SbomComponentType,
    exclude_peers: bool,
    filter_importer_ids: Option<&[&str]>,
    installed: &InstalledLayouts,
    license_texts: LicenseTextMode,
) -> miette::Result<SbomResult> {
    let lockfile = required_sbom_lockfile(state)?;

    let lockfile_dir = state.lockfile_dir().to_path_buf();
    let (manifest, root_manifest) = read_sbom_manifests(state, &lockfile_dir, filter_importer_ids)?;
    let root = RootMetadata::from_manifests(&manifest, root_manifest.as_ref());
    let peer_edges = PeerSatisfactionEdges::of_lockfile(lockfile, state.config.peer_edge_options());
    let dep_types = detect_dep_types(lockfile, TransitiveEdges::classifying(include, &peer_edges));

    let ctx = component_walk_context(
        state,
        lockfile,
        &dep_types,
        installed,
        TransitiveEdges::walking(include, &peer_edges),
    );

    let mut stores = WalkStores {
        queue: initial_importer_ids(lockfile, filter_importer_ids),
        manifests: ManifestReads::new(license_texts),
        ..Default::default()
    };
    walk_importer_components(
        &ImporterComponents {
            lockfile,
            lockfile_dir: &lockfile_dir,
            include,
            exclude_peers,
            root_ref: &root.bom_ref,
            ctx: &ctx,
        },
        &mut stores,
    )?;

    Ok(assemble_sbom_result(root, sbom_type, stores))
}

fn component_walk_context<'a>(
    state: &'a State,
    lockfile: &'a pnpm_lockfile::Lockfile,
    dep_types: &'a HashMap<pnpm_lockfile::PackageKey, DepType>,
    installed: &'a InstalledLayouts,
    transitive: TransitiveEdges<'a>,
) -> WalkContext<'a> {
    WalkContext {
        snapshots: lockfile.snapshots.as_ref(),
        packages: lockfile.packages.as_ref(),
        dep_types,
        registries: SanitizedRegistries::new(state.config.registry_context()),
        installed,
        transitive,
        installability: InstallabilityOptions {
            supported_architectures: state.config.supported_architectures.as_ref(),
            current_os: pnpm_detect_libc::host_platform(),
            current_cpu: pnpm_detect_libc::host_arch(),
            current_libc: pnpm_graph_hasher::host_libc(),
            ..Default::default()
        },
    }
}

/// What the root manifest says about the SBOM's root component.
struct RootMetadata {
    name: String,
    version: String,
    license: Option<String>,
    description: Option<String>,
    author: Option<String>,
    repository: Option<String>,
    bugs_url: Option<String>,
    bom_ref: BomRef,
}

impl RootMetadata {
    pub(super) fn from_manifests(
        manifest: &serde_json::Value,
        root_manifest: Option<&serde_json::Value>,
    ) -> Self {
        let name = manifest
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        let version = manifest
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("0.0.0")
            .to_string();

        let resolve = |field_keys: &[&str], extract: fn(&serde_json::Value) -> Option<String>| {
            resolve_root_field(manifest, root_manifest, field_keys, extract)
        };

        RootMetadata {
            bom_ref: BomRef::from_purl(build_purl(&name, &version)),
            license: resolve(&["license", "licenses"], extract_license),
            description: resolve(&["description"], extract_description),
            author: resolve(&["author"], extract_author),
            repository: resolve(&["repository"], extract_repository),
            bugs_url: resolve(&["bugs"], extract_bugs_url),
            name,
            version,
        }
    }
}

/// The root component's value for one manifest field, read from the workspace
/// root manifest only when the filtered project declares none of `field_keys`.
///
/// A field the project declares stays the project's own even when the value
/// resolves to nothing: blank, `null`, or a form no SBOM may publish. The
/// workspace root's author, license, or repository would name the wrong party.
fn resolve_root_field(
    manifest: &serde_json::Value,
    root_manifest: Option<&serde_json::Value>,
    field_keys: &[&str],
    extract: fn(&serde_json::Value) -> Option<String>,
) -> Option<String> {
    let declared = field_keys
        .iter()
        .any(|key| manifest.get(key).is_some());
    if declared { extract(manifest) } else { root_manifest.and_then(extract) }
}

/// The importers the walk starts from, in reverse order: the walk pops
/// them from the end, and the first importer to reach a package installed in
/// several projects decides its metadata.
fn initial_importer_ids(lockfile: &Lockfile, filter_importer_ids: Option<&[&str]>) -> Vec<String> {
    let mut importer_ids: Vec<String> = lockfile.importers
        .keys()
        .filter(|id| filter_importer_ids.is_none_or(|ids| ids.contains(&id.as_str())))
        .cloned()
        .collect();
    importer_ids.sort_unstable_by(|left, right| right.cmp(left));
    importer_ids
}

/// The manifest the SBOM's root component describes, and the workspace root
/// manifest it inherits absent fields from. Only a `--filter` that narrows the
/// run to one importer below the lockfile directory has the second: otherwise
/// the root component already describes the lockfile directory's own manifest.
///
/// An importer id is a raw lockfile key, so it is confined to the
/// workspace before it turns into an on-disk path: neither a crafted
/// `../foo` / absolute key nor a symlinked importer dir may read a
/// project manifest outside the workspace.
fn read_sbom_manifests(
    state: &State,
    lockfile_dir: &Path,
    filter_importer_ids: Option<&[&str]>,
) -> miette::Result<(serde_json::Value, Option<serde_json::Value>)> {
    let fallback = |importer_id: &str| {
        if state.active_importer_id() == importer_id && state.manifest.path().exists() {
            state.manifest.value().clone()
        } else {
            serde_json::json!({})
        }
    };
    let root_manifest =
        safe_read_project_manifest_from_dir(lockfile_dir)?.unwrap_or_else(|| fallback("."));

    let single_id = match filter_importer_ids {
        Some(&[single_id]) if single_id != "." => single_id,
        _ => return Ok((root_manifest, None)),
    };

    let project_manifest = match confined_importer_dir(lockfile_dir, single_id) {
        Some(dir) => {
            safe_read_project_manifest_from_dir(&dir)?.unwrap_or_else(|| fallback(single_id))
        }
        None => fallback(single_id),
    };

    Ok((project_manifest, Some(root_manifest)))
}

fn assemble_sbom_result(
    root: RootMetadata,
    sbom_type: SbomComponentType,
    stores: WalkStores,
) -> SbomResult {
    let mut relationships = stores.relationships;
    relationships.sort_unstable_by(|left, right| {
        (&left.from, &left.to).cmp(&(&right.from, &right.to))
    });
    relationships.dedup_by(|left, right| left.from == right.from && left.to == right.to);
    SbomResult {
        components: stores.components_map.into_values().collect(),
        relationships,
        root_name: root.name,
        root_version: root.version,
        root_type: sbom_type,
        root_license: root.license,
        root_description: root.description,
        root_author: root.author,
        root_repository: root.repository,
        root_bugs_url: root.bugs_url,
    }
}
