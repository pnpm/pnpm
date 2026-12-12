//! Select shared-lockfile importers for a filtered `pnpm fetch`.
//!
//! Builds the workspace dependency graph from `pnpm-lock.yaml`'s `importers`
//! entries and their `link:` / local-directory edges, so path and graph
//! selectors (`./packages/a`, `{packages/a}...`, `--filter-prod`) work even
//! when project `package.json` manifests are absent from disk. On-disk
//! manifests are discovered only when a selector matches by package name or
//! filters direct dependencies.

use super::super::{
    InstallFamilySelection,
    selection::install_targets,
};
use crate::cli_args::recursive::{
    AutoExcludeRoot,
    discover_workspace_projects,
    filter_graphs,
    overridden_project_dependencies,
    parse_configured_selectors,
    recursive_filter_options,
    unmatched_filters,
};
use indexmap::IndexMap;
use pnpm_config::Config;
use pnpm_deps_restorer::importer_root_dir;
use pnpm_fs::lexical_normalize;
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
    PkgName,
    ProjectSnapshot,
    ResolvedDependencySpec,
    VersionPart,
};
use pnpm_package_manifest::PackageManifest;
use pnpm_reporter::{
    GlobalLog,
    LogEvent,
    LogLevel,
    Reporter,
    ScopeLog,
};
use pnpm_workspace::Project;
use pnpm_workspace_projects_filter::{
    FilteredGraphProjects,
    ProjectSelector,
};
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
    sync::Arc,
};

#[derive(Debug, Default, Clone)]
struct ImporterSpecifiers {
    prod: Vec<(String, String)>,
    optional: Vec<(String, String)>,
    dev: Vec<(String, String)>,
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
            peer: Vec::new(),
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

pub(super) fn select_lockfile_importers<Rep: Reporter>(
    lockfile: &Lockfile,
    config: &Config,
    prefix: &Path,
    manifest_path: &Path,
) -> miette::Result<InstallFamilySelection> {
    let lockfile_dir = config.lockfile_dir_for(prefix);
    let workspace_root = config.workspace_dir.as_deref().unwrap_or(lockfile_dir);
    let root_selector = AutoExcludeRoot::Disabled.root_selector(config, prefix);
    let selectors = parse_configured_selectors(config, root_selector.as_deref(), prefix);
    let discovered = discover_manifests_if_needed(&selectors, config, workspace_root)?;

    let has_diff_selector = selectors.iter().any(|selector| selector.diff.is_some());
    let graphs = build_lockfile_projects_and_graphs(
        lockfile,
        lockfile_dir,
        discovered,
        !config.filter_prod.is_empty(),
        has_diff_selector,
    );
    let mut walk_opts = recursive_filter_options(config, prefix);
    if has_diff_selector {
        walk_opts.project_dependencies =
            overridden_project_dependencies(&graphs.all_graph, config, workspace_root)?;
    }
    let filtered =
        filter_graphs(&graphs.all_graph, graphs.prod_graph.as_ref(), &selectors, &walk_opts)?;
    warn_on_unmatched_name_filter::<Rep>(&selectors, &filtered, graphs.has_missing_manifest);
    if let Some(unmatched) =
        unmatched_filters(filtered.selected_projects.len(), graphs.all_graph.len(), config, prefix)
    {
        return Err(unmatched.report());
    }

    let selected_dirs: HashSet<PathBuf> = filtered.selected_projects
        .iter()
        .cloned()
        .collect();
    Rep::emit(&LogEvent::Scope(ScopeLog {
        level: LogLevel::Debug,
        selected: selected_dirs.len(),
        total: Some(graphs.all_graph.len()),
        workspace_prefix: Some(workspace_root.to_string_lossy().into_owned()),
    }));

    let install =
        install_targets(&selected_dirs, &graphs.projects, workspace_root, (config, prefix))?;
    let project_dependencies = filtered.selected_projects
        .iter()
        .map(|dir| (dir.clone(), Vec::new()))
        .collect::<IndexMap<_, _>>();
    Ok(InstallFamilySelection {
        workspace_root: workspace_root.to_path_buf(),
        projects: graphs.projects,
        project_dependencies,
        ordered_dirs: filtered.selected_projects,
        selected_dirs: Arc::new(selected_dirs),
        install,
        active_manifest_is_standin: !manifest_path.is_file(),
        workspace_cycles: None,
    })
}

fn discover_manifests_if_needed(
    selectors: &[ProjectSelector],
    config: &Config,
    workspace_root: &Path,
) -> miette::Result<HashMap<PathBuf, Project>> {
    let has_overrides = config.overrides
        .as_ref()
        .is_some_and(|overrides| !overrides.is_empty());
    let needs_manifests = selectors.iter().any(|selector| selector.name_pattern.is_some())
        || !config.dependency_filters.is_empty()
        || (selectors.iter().any(|selector| selector.diff.is_some()) && has_overrides);
    if !needs_manifests {
        return Ok(HashMap::new());
    }
    let (projects, _) = discover_workspace_projects(workspace_root, config)?;
    Ok(projects
        .into_iter()
        .map(|project| (lexical_normalize(&project.root_dir), project))
        .collect())
}

fn warn_on_unmatched_name_filter<Rep: Reporter>(
    selectors: &[ProjectSelector],
    filtered: &FilteredGraphProjects,
    has_missing_manifest: bool,
) {
    if !has_missing_manifest {
        return;
    }
    let has_name_selector =
        selectors.iter().any(|selector| selector.name_pattern.is_some());
    let has_unmatched_name = selectors
        .iter()
        .filter_map(|selector| selector.name_pattern.as_deref())
        .any(|pattern| {
            filtered.unmatched_filters
                .iter()
                .any(|unmatched| unmatched == pattern)
        });
    if has_unmatched_name || (has_name_selector && filtered.selected_projects.is_empty()) {
        Rep::emit(&LogEvent::Global(GlobalLog {
            level: LogLevel::Warn,
            message: "Package-name filters require package.json files on disk. Use a directory selector such as `{packages/app}...` to filter from pnpm-lock.yaml alone.".to_string(),
        }));
    }
}

pub(super) fn build_lockfile_projects_and_graphs(
    lockfile: &Lockfile,
    lockfile_dir: &Path,
    mut discovered: HashMap<PathBuf, Project>,
    include_prod_graph: bool,
    include_specifiers: bool,
) -> LockfileGraphs {
    let mut importer_ids: Vec<&str> = lockfile.importers
        .keys()
        .map(String::as_str)
        .collect();
    importer_ids.sort_unstable();

    let resolver = LockfileEdgeResolver::new(lockfile, lockfile_dir, &importer_ids);
    let mut projects = Vec::with_capacity(importer_ids.len());
    let mut all_graph = ProjectGraph::with_capacity(importer_ids.len());
    let mut prod_graph =
        include_prod_graph.then(|| ProjectGraph::with_capacity(importer_ids.len()));
    let mut has_missing_manifest = false;

    for importer_id in importer_ids {
        let snapshot = &lockfile.importers[importer_id];
        let root_dir = lexical_normalize(&importer_root_dir(lockfile_dir, importer_id));
        let project = discovered
            .remove(&root_dir)
            .unwrap_or_else(|| {
                has_missing_manifest = true;
                synthetic_project(&root_dir)
            });
        let name = manifest_string(&project, "name");
        let version = manifest_string(&project, "version");
        let specifiers = if include_specifiers {
            importer_specifiers(snapshot)
        } else {
            ImporterSpecifiers::default()
        };
        let node_pkg = LockfileImporter { root_dir: root_dir.clone(), name, version, specifiers };
        let all_edges = resolver.edges(&root_dir, snapshot, true);
        all_graph.insert(
            root_dir.clone(),
            ProjectGraphNode { package: node_pkg.clone(), dependencies: all_edges },
        );
        if let Some(prod_graph) = &mut prod_graph {
            let prod_edges = resolver.edges(&root_dir, snapshot, false);
            prod_graph.insert(
                root_dir,
                ProjectGraphNode { package: node_pkg, dependencies: prod_edges },
            );
        }
        projects.push(project);
    }

    LockfileGraphs { projects, all_graph, prod_graph, has_missing_manifest }
}

fn manifest_string(project: &Project, key: &str) -> Option<String> {
    project.manifest
        .value()
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

fn importer_specifiers(snapshot: &ProjectSnapshot) -> ImporterSpecifiers {
    ImporterSpecifiers {
        prod: sorted_specifiers(snapshot.dependencies.as_ref()),
        optional: sorted_specifiers(snapshot.optional_dependencies.as_ref()),
        dev: sorted_specifiers(snapshot.dev_dependencies.as_ref()),
    }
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

fn synthetic_project(root_dir: &Path) -> Project {
    Project {
        root_dir: root_dir.to_path_buf(),
        manifest: PackageManifest::from_value(root_dir.join("package.json"), serde_json::json!({})),
        dependency_manifest: None,
    }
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
    fn new(lockfile: &'a Lockfile, lockfile_dir: &'a Path, importer_ids: &[&str]) -> Self {
        let mut known_importers = HashMap::with_capacity(importer_ids.len());
        for importer_id in importer_ids {
            let root_dir = lexical_normalize(&importer_root_dir(lockfile_dir, importer_id));
            known_importers.insert(root_dir.clone(), root_dir.clone());
            if let Some(publish_dir) = lockfile.importers[*importer_id].linked_publish_directory() {
                let published_target = lexical_normalize(&root_dir.join(publish_dir));
                known_importers.entry(published_target).or_insert(root_dir);
            }
        }
        Self { lockfile, lockfile_dir, known_importers }
    }

    fn edges(
        &self,
        importer_dir: &Path,
        snapshot: &ProjectSnapshot,
        include_dev: bool,
    ) -> Vec<PathBuf> {
        let maps = [
            snapshot.dependencies.as_ref(),
            snapshot.optional_dependencies.as_ref(),
            include_dev.then_some(snapshot.dev_dependencies.as_ref()).flatten(),
        ];
        let edges: BTreeSet<PathBuf> = maps
            .into_iter()
            .flatten()
            .flatten()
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

#[cfg(test)]
mod tests;
