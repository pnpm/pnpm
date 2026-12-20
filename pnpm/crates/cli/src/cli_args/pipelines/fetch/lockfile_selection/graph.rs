use crate::cli_args::recursive::ManifestEdges;
use pnpm_deps_restorer::{
    SymlinkDirectDependenciesError,
    importer_root_dir,
    validate_importer_id,
};
use pnpm_fs::lexical_normalize;
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
    PkgName,
    ProjectSnapshot,
    ResolvedDependencySpec,
    VersionPart,
};
use pnpm_package_manifest::{
    PackageManifest,
    project_manifest_path,
    safe_read_project_manifest_from_dir,
};
use pnpm_workspace::Project;
use pnpm_workspace_projects_graph::{
    BaseProject,
    DependencyGroups,
    GraphProject,
    ProjectGraph,
    ProjectGraphNode,
};
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
};

#[derive(Debug, Default, Clone)]
struct ImporterSpecifiers {
    peer: Vec<(String, String)>,
    prod: Vec<(String, String)>,
    optional: Vec<(String, String)>,
    dev: Vec<(String, String)>,
}

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct LockfileGraphOptions {
    pub(super) include_prod_graph: bool,
    pub(super) include_specifiers: bool,
}

#[derive(Clone, Copy)]
enum EdgeScope {
    All,
    ProdOnly,
}

#[derive(Debug, Clone)]
pub(super) struct LockfileImporter {
    root_dir: PathBuf,
    name: Option<String>,
    version: Option<String>,
    specifiers: ImporterSpecifiers,
}

impl BaseProject for LockfileImporter {
    fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    fn manifest_name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    fn merged_dependencies(&self, ignore_dev_deps: bool) -> Vec<(String, String)> {
        self.dependency_groups(ignore_dev_deps).merge()
    }
}

impl GraphProject for LockfileImporter {
    fn manifest_version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    fn dependency_groups(&self, ignore_dev_deps: bool) -> DependencyGroups {
        DependencyGroups {
            peer: self.specifiers.peer.clone(),
            dev: (!ignore_dev_deps).then(|| self.specifiers.dev.clone()),
            optional: self.specifiers.optional.clone(),
            prod: self.specifiers.prod.clone(),
        }
    }
}

pub(super) struct LockfileGraphs {
    pub(super) projects: Vec<Project>,
    pub(super) all_graph: ProjectGraph<LockfileImporter>,
    pub(super) prod_graph: Option<ProjectGraph<LockfileImporter>>,
    pub(super) has_missing_manifest: bool,
}

impl LockfileGraphs {
    fn with_capacity(capacity: usize, options: LockfileGraphOptions) -> Self {
        Self {
            projects: Vec::with_capacity(capacity),
            all_graph: ProjectGraph::with_capacity(capacity),
            prod_graph: options.include_prod_graph.then(|| ProjectGraph::with_capacity(capacity)),
            has_missing_manifest: false,
        }
    }

    /// Add the edges `manifest_edges` gives the importers whose manifests are
    /// on disk, so a dependency the lockfile does not record as a link, such
    /// as a peer dependency on a sibling, still connects them. Edges to
    /// directories that are not importers are dropped.
    pub(super) fn add_manifest_edges(&mut self, manifest_edges: &ManifestEdges) {
        add_edges(&mut self.all_graph, &manifest_edges.all);
        if let (Some(prod_graph), Some(prod_edges)) = (&mut self.prod_graph, &manifest_edges.prod) {
            add_edges(prod_graph, prod_edges);
        }
    }

    fn insert_importer(
        &mut self,
        root_dir: PathBuf,
        project: Option<Project>,
        snapshot: &ProjectSnapshot,
        resolver: &LockfileEdgeResolver<'_>,
        options: LockfileGraphOptions,
    ) {
        let node_pkg = LockfileImporter {
            root_dir: root_dir.clone(),
            name: project.as_ref().and_then(|project| manifest_string(project, "name")),
            version: project.as_ref().and_then(|project| manifest_string(project, "version")),
            specifiers: if options.include_specifiers {
                importer_specifiers(project.as_ref(), snapshot)
            } else {
                ImporterSpecifiers::default()
            },
        };
        let all_edges = resolver.edges(&root_dir, snapshot, EdgeScope::All);
        self.all_graph.insert(
            root_dir.clone(),
            ProjectGraphNode { package: node_pkg.clone(), dependencies: all_edges },
        );
        if let Some(prod_graph) = &mut self.prod_graph {
            let prod_edges = resolver.edges(&root_dir, snapshot, EdgeScope::ProdOnly);
            prod_graph.insert(
                root_dir,
                ProjectGraphNode { package: node_pkg, dependencies: prod_edges },
            );
        }
        if let Some(project) = project {
            self.projects.push(project);
        }
    }
}

fn add_edges(graph: &mut ProjectGraph<LockfileImporter>, edges: &HashMap<PathBuf, Vec<PathBuf>>) {
    let importer_dirs: HashSet<PathBuf> = graph.keys().cloned().collect();
    for (dir, targets) in edges {
        let dir = lexical_normalize(dir);
        let Some(node) = graph.get_mut(&dir) else { continue };
        let merged: BTreeSet<PathBuf> = node.dependencies
            .drain(..)
            .chain(targets.iter().map(|target| lexical_normalize(target)))
            .filter(|target| *target != dir)
            .filter(|target| importer_dirs.contains(target))
            .collect();
        node.dependencies = merged.into_iter().collect();
    }
}

fn resolve_importer_root_dir(
    importer_id: &str,
    lockfile_dir: &Path,
    workspace_root: &Path,
) -> Result<PathBuf, SymlinkDirectDependenciesError> {
    let err = match validate_importer_id(importer_id) {
        Ok(()) => return Ok(lexical_normalize(&importer_root_dir(lockfile_dir, importer_id))),
        Err(err) => err,
    };
    let normalized_lockfile_dir = lexical_normalize(lockfile_dir);
    let normalized_workspace_root = lexical_normalize(workspace_root);
    if normalized_lockfile_dir == normalized_workspace_root || !is_relative_importer_id(importer_id)
    {
        return Err(err);
    }
    let resolved = lexical_normalize(&importer_root_dir(&normalized_lockfile_dir, importer_id));
    if resolved.starts_with(&normalized_workspace_root) { Ok(resolved) } else { Err(err) }
}

fn is_relative_importer_id(importer_id: &str) -> bool {
    if importer_id.is_empty() || importer_id.contains('\0') || Path::new(importer_id).is_absolute()
    {
        return false;
    }
    let bytes = importer_id.as_bytes();
    let has_drive_prefix = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    !has_drive_prefix && !importer_id.starts_with(['/', '\\'])
}

pub(super) fn build_lockfile_projects_and_graphs(
    lockfile: &Lockfile,
    lockfile_dir: &Path,
    workspace_root: &Path,
    mut discovered: HashMap<PathBuf, Project>,
    options: LockfileGraphOptions,
) -> miette::Result<LockfileGraphs> {
    let mut importer_ids: Vec<&str> = lockfile.importers
        .keys()
        .map(String::as_str)
        .collect();
    importer_ids.sort_unstable();
    let resolved_importers: Vec<(&str, PathBuf)> = importer_ids
        .into_iter()
        .map(|importer_id| {
            let root_dir = resolve_importer_root_dir(importer_id, lockfile_dir, workspace_root)?;
            Ok((importer_id, root_dir))
        })
        .collect::<Result<_, SymlinkDirectDependenciesError>>()?;

    let resolver = LockfileEdgeResolver::new(lockfile, lockfile_dir, &resolved_importers);
    let mut graphs = LockfileGraphs::with_capacity(resolved_importers.len(), options);
    for (importer_id, root_dir) in resolved_importers {
        let project = load_project_if_present(&mut discovered, &root_dir)?;
        graphs.has_missing_manifest |= project.is_none();
        graphs.insert_importer(
            root_dir,
            project,
            &lockfile.importers[importer_id],
            &resolver,
            options,
        );
    }
    Ok(graphs)
}

fn load_project_if_present(
    discovered: &mut HashMap<PathBuf, Project>,
    root_dir: &Path,
) -> miette::Result<Option<Project>> {
    if let Some(project) = discovered.remove(root_dir) {
        return Ok(Some(project));
    }
    match safe_read_project_manifest_from_dir(root_dir)? {
        Some(value) => {
            let manifest = PackageManifest::from_value(project_manifest_path(root_dir), value);
            Ok(Some(Project {
                root_dir: root_dir.to_path_buf(),
                manifest,
                dependency_manifest: None,
            }))
        }
        None => Ok(None),
    }
}

fn manifest_string(project: &Project, key: &str) -> Option<String> {
    project.manifest
        .value()
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

fn importer_specifiers(
    project: Option<&Project>,
    snapshot: &ProjectSnapshot,
) -> ImporterSpecifiers {
    ImporterSpecifiers {
        peer: project.map(manifest_peer_specifiers).unwrap_or_default(),
        prod: sorted_specifiers(snapshot.dependencies.as_ref()),
        optional: sorted_specifiers(snapshot.optional_dependencies.as_ref()),
        dev: sorted_specifiers(snapshot.dev_dependencies.as_ref()),
    }
}

fn manifest_peer_specifiers(project: &Project) -> Vec<(String, String)> {
    let sorted: BTreeMap<String, String> = project.manifest
        .value()
        .get("peerDependencies")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_string())))
        .collect();
    sorted.into_iter().collect()
}

fn sorted_specifiers(
    dep_map: Option<&HashMap<PkgName, ResolvedDependencySpec>>,
) -> Vec<(String, String)> {
    let sorted: BTreeMap<String, String> = dep_map
        .into_iter()
        .flatten()
        .map(|(pkg_name, spec)| (pkg_name.to_string(), spec.specifier.clone()))
        .collect();
    sorted.into_iter().collect()
}

/// Resolves inter-importer dependency edges recorded in `pnpm-lock.yaml`.
struct LockfileEdgeResolver<'a> {
    lockfile: &'a Lockfile,
    lockfile_dir: &'a Path,
    /// Maps normalized importer root directories, and their linked
    /// `publishDirectory` targets, back to the owning importer's root directory.
    known_importers: HashMap<PathBuf, PathBuf>,
}

impl<'a> LockfileEdgeResolver<'a> {
    fn new(
        lockfile: &'a Lockfile,
        lockfile_dir: &'a Path,
        resolved_importers: &[(&str, PathBuf)],
    ) -> Self {
        let mut known_importers = HashMap::with_capacity(resolved_importers.len());
        for (importer_id, root_dir) in resolved_importers {
            known_importers.insert(root_dir.clone(), root_dir.clone());
            if let Some(publish_dir) = lockfile.importers[*importer_id].linked_publish_directory() {
                let published_target = lexical_normalize(&root_dir.join(publish_dir));
                known_importers.entry(published_target).or_insert_with(|| root_dir.clone());
            }
        }
        Self { lockfile, lockfile_dir, known_importers }
    }

    fn edges(
        &self,
        importer_dir: &Path,
        snapshot: &ProjectSnapshot,
        scope: EdgeScope,
    ) -> Vec<PathBuf> {
        let include_dev = match scope {
            EdgeScope::All => true,
            EdgeScope::ProdOnly => false,
        };
        let mut by_name = HashMap::new();
        let maps = [
            include_dev.then_some(snapshot.dev_dependencies.as_ref()).flatten(),
            snapshot.optional_dependencies.as_ref(),
            snapshot.dependencies.as_ref(),
        ];
        for (pkg_name, spec) in maps.into_iter().flatten().flatten() {
            by_name.insert(pkg_name, spec);
        }
        let edges: BTreeSet<PathBuf> = by_name
            .into_iter()
            .filter_map(|(pkg_name, spec)| self.resolve_dependency(importer_dir, pkg_name, spec))
            .filter(|target| target != importer_dir)
            .collect();
        edges.into_iter().collect()
    }

    fn resolve_dependency(
        &self,
        importer_dir: &Path,
        pkg_name: &PkgName,
        spec: &ResolvedDependencySpec,
    ) -> Option<PathBuf> {
        if let Some(link_target) = spec.version.as_link_target() {
            return self.lookup_target(importer_dir, link_target);
        }
        if let Some(alias) = spec.version.as_alias()
            && let VersionPart::NonSemver(reference) = alias.suffix.version()
            && let Some(link_target) = reference.strip_prefix("link:")
        {
            return self.lookup_target(importer_dir, link_target);
        }
        let key = spec.version.resolved_key(pkg_name)?;
        let package = self.lockfile.packages
            .as_ref()?
            .get(&key.without_peer())?;
        let LockfileResolution::Directory(dir_resolution) = &package.resolution else {
            return None;
        };
        self.lookup_target(self.lockfile_dir, &dir_resolution.directory)
    }

    fn lookup_target(&self, base_dir: &Path, target: &str) -> Option<PathBuf> {
        let resolved = lexical_normalize(&base_dir.join(target));
        self.known_importers.get(&resolved).cloned()
    }
}
