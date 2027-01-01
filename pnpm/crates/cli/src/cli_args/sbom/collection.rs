use super::{
    BomRef,
    RootImporterId,
    SbomArgs,
    SbomComponentType,
    SbomResult,
    confined_importer_dir,
    installed_layouts::InstalledLayouts,
    manifest_reads::ManifestReads,
    metadata::{
        SanitizedRegistries,
        build_purl,
        extract_bugs_url,
        extract_description,
        extract_repository,
    },
    runtime_reach::RuntimeReach,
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
    PeerSatisfactionEdges,
    PkgName,
};
use pnpm_modules_yaml::IncludedDependencies as IncludeFilter;
use pnpm_package_is_installable::InstallabilityOptions;
use pnpm_package_manifest::{
    extract_author,
    extract_license,
    safe_read_project_manifest_from_dir,
};
use std::path::Path;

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

pub(super) fn collect_components(
    args: &SbomArgs,
    state: &State,
    peer_edges: &PeerSatisfactionEdges,
    importer_ids: &[String],
    project: Option<&str>,
    installed: &InstalledLayouts,
) -> miette::Result<SbomResult> {
    let lockfile = required_sbom_lockfile(state)?;
    let include = args.include_filter(state.config.optional);

    let lockfile_dir = state.lockfile_dir();
    let root_id = RootImporterId(project.unwrap_or("."));
    let (manifest, root_manifest) = read_sbom_manifests(state, lockfile_dir, root_id)?;
    let root = RootMetadata::from_manifests(&manifest, root_manifest.as_ref());
    let runtime = RuntimeReach::of_importers(
        lockfile,
        importer_ids.to_vec(),
        TransitiveEdges::classifying(include, peer_edges),
    );
    let ctx = component_walk_context(
        state,
        lockfile,
        &runtime,
        installed,
        TransitiveEdges::walking(include, peer_edges),
    );

    let mut stores = WalkStores {
        // The walk pops from the end, and the first importer to reach a
        // package installed in several projects decides its metadata.
        queue: importer_ids
            .iter()
            .rev()
            .cloned()
            .collect(),
        manifests: ManifestReads::new(args.license_text_mode()),
        ..Default::default()
    };
    walk_importer_components(
        &ImporterComponents {
            lockfile,
            lockfile_dir,
            include,
            exclude_peers: args.dependencies.exclude_peers,
            root_id,
            root_ref: &root.bom_ref,
            ctx: &ctx,
        },
        &mut stores,
    )?;

    Ok(assemble_sbom_result(root, args.document.sbom_type, stores))
}

fn component_walk_context<'a>(
    state: &'a State,
    lockfile: &'a Lockfile,
    runtime: &'a RuntimeReach,
    installed: &'a InstalledLayouts,
    transitive: TransitiveEdges<'a>,
) -> WalkContext<'a> {
    WalkContext {
        snapshots: lockfile.snapshots.as_ref(),
        packages: lockfile.packages.as_ref(),
        runtime,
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

/// The root component's name when its manifest declares none, or an empty one.
const UNNAMED_ROOT: &str = "unknown";

/// What the root manifest says about the SBOM's root component.
struct RootMetadata {
    name: Option<String>,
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
            .filter(|name| !name.is_empty())
            .map(str::to_string);
        let version = manifest
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("0.0.0")
            .to_string();

        let resolve = |field_keys: &[&str], extract: fn(&serde_json::Value) -> Option<String>| {
            resolve_root_field(manifest, root_manifest, field_keys, extract)
        };

        RootMetadata {
            bom_ref: BomRef::from_purl(build_purl(
                name.as_deref().unwrap_or(UNNAMED_ROOT),
                &version,
            )),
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
    RootImporterId(root_id): RootImporterId<'_>,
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

    if root_id == "." {
        return Ok((root_manifest, None));
    }

    let project_manifest = match confined_importer_dir(lockfile_dir, root_id) {
        Some(dir) => {
            safe_read_project_manifest_from_dir(&dir)?.unwrap_or_else(|| fallback(root_id))
        }
        None => fallback(root_id),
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
        root_has_name: root.name.is_some(),
        root_name: root.name.unwrap_or_else(|| UNNAMED_ROOT.to_string()),
        root_version: root.version,
        root_type: sbom_type,
        root_license: root.license,
        root_description: root.description,
        root_author: root.author,
        root_repository: root.repository,
        root_bugs_url: root.bugs_url,
    }
}
