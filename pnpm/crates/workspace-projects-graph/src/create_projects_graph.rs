use crate::{
    base_project::GraphProject,
    dependency_rewriter::DependencyRewriter,
    graph::{
        ProjectGraph,
        ProjectGraphNode,
    },
};
use indexmap::IndexMap;
use node_semver::Version;
use pnpm_catalogs_protocol_parser::parse_catalog_protocol;
use pnpm_catalogs_resolver::{
    CatalogAnchor,
    CatalogResolutionResult,
    WantedDependency,
    resolve_from_catalog,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_fs::lexical_normalize;
use pnpm_semver_include_prerelease::is_valid_semver_range;
use pnpm_workspace_range_resolver::{
    matches_any_workspace_version,
    resolve_workspace_range,
};
use pnpm_workspace_spec::WorkspaceSpec;
use rayon::prelude::*;
use std::{
    collections::HashMap,
    fmt,
    path::{
        Path,
        PathBuf,
    },
};

/// The workspace's catalogs, and the directory their relative paths are
/// measured from.
#[derive(Debug, Clone, Copy)]
pub struct WorkspaceCatalogs<'a> {
    pub catalogs: &'a Catalogs,
    pub workspace_dir: &'a Path,
}

/// Options for [`create_projects_graph()`].
#[derive(Default, Clone, Copy)]
pub struct CreateProjectsGraphOptions<'a> {
    /// Exclude `devDependencies` from edge computation. Set when building
    /// the `--filter-prod` graph so dependency walks follow production
    /// deps only.
    pub ignore_dev_deps: bool,
    /// Whether workspace packages are linked. The tri-state mirrors the
    /// `linkWorkspacePackages` setting.
    pub link_workspace_packages: Option<bool>,
    /// The catalogs a `catalog:` specifier resolves through. Without
    /// them, a `catalog:` dependency adds no edge.
    pub catalogs: Option<WorkspaceCatalogs<'a>>,
    /// Applied to every project's dependencies before they are matched
    /// against the siblings, so the edges follow what the install
    /// resolves rather than what the manifests declare. See
    /// [`DependencyRewriter`].
    pub dependency_rewriter: Option<&'a dyn DependencyRewriter>,
}

impl fmt::Debug for CreateProjectsGraphOptions<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateProjectsGraphOptions")
            .field("ignore_dev_deps", &self.ignore_dev_deps)
            .field("link_workspace_packages", &self.link_workspace_packages)
            .field("catalogs", &self.catalogs)
            .field("dependency_rewriter", &self.dependency_rewriter.map(|_| ".."))
            .finish()
    }
}

/// A dependency that named a workspace sibling but whose version range
/// no sibling satisfied (or that was rejected by strict
/// `linkWorkspacePackages: false` matching).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unmatched {
    pub pkg_name: String,
    pub range: String,
}

/// Return value of [`create_projects_graph()`]: the graph plus the list
/// of dependencies that named a sibling but matched no version.
#[derive(Debug, Clone)]
pub struct CreateProjectsGraphResult<Pkg> {
    pub graph: ProjectGraph<Pkg>,
    pub unmatched: Vec<Unmatched>,
}

/// Build the workspace dependency graph from a project list.
///
/// Each project becomes a node keyed by its root directory; its edges
/// are the root directories of the workspace siblings its dependencies
/// resolve to.
///
/// A non-`workspace:` specifier is classified with a small local-path /
/// semver check rather than a full `npm-package-arg` resolve. The cases
/// this graph acts on (`directory`, `version`, `range`) are covered; the
/// on-disk file-vs-directory disambiguation `npm-package-arg` performs
/// for `file:` tarballs is not, because a workspace sibling is always a
/// directory.
#[must_use]
pub fn create_projects_graph<Pkg>(
    projects: Vec<Pkg>,
    opts: &CreateProjectsGraphOptions<'_>,
) -> CreateProjectsGraphResult<Pkg>
where
    Pkg: GraphProject,
{
    let count = projects.len();
    let fields = snapshot_project_fields(&projects, opts);
    let by_name = index_by_name(&fields.names);
    let by_dir = index_by_dir(&fields.node_keys);
    let lookups = Lookups {
        node_keys: &fields.node_keys,
        names: &fields.names,
        versions: &fields.versions,
        by_name: &by_name,
        by_dir: &by_dir,
        link_workspace_packages: opts.link_workspace_packages,
        catalogs: opts.catalogs,
    };
    let (all_edges, unmatched) = resolve_all_edges(&fields.dependency_lists, &lookups);

    let mut graph: ProjectGraph<Pkg> = IndexMap::with_capacity(count);
    for (package, (key, dependencies)) in projects
        .into_iter()
        .zip(fields.node_keys.into_iter().zip(all_edges))
    {
        graph.insert(key, ProjectGraphNode { package, dependencies });
    }

    CreateProjectsGraphResult { graph, unmatched }
}

/// The per-project fields edge resolution reads, taken before the projects
/// are moved into the graph nodes so the lookups own their data and don't
/// contend with the node-building move.
struct ProjectFields {
    node_keys: Vec<PathBuf>,
    names: Vec<Option<String>>,
    versions: Vec<Option<String>>,
    dependency_lists: Vec<Vec<(String, String)>>,
}

fn snapshot_project_fields<Pkg>(
    projects: &[Pkg],
    opts: &CreateProjectsGraphOptions<'_>,
) -> ProjectFields
where
    Pkg: GraphProject,
{
    ProjectFields {
        node_keys: projects
            .iter()
            .map(super::base_project::BaseProject::root_dir)
            .map(Path::to_path_buf)
            .collect(),
        names: projects
            .iter()
            .map(|project| project.manifest_name())
            .map(|manifest_name| manifest_name.map(str::to_string))
            .collect(),
        versions: projects
            .iter()
            .map(|project| project.manifest_version())
            .map(|manifest_version| manifest_version.map(str::to_string))
            .collect(),
        dependency_lists: projects
            .iter()
            .map(|project| project_dependencies(project, opts))
            .collect(),
    }
}

/// The `(name, raw_specifier)` pairs edge resolution reads for one project.
///
/// A [`DependencyRewriter`] sees the groups before the merge, so a rule
/// scoped to one field or one declaration's range leaves that
/// declaration's namesake in another group alone, exactly as resolution does.
fn project_dependencies<Pkg>(
    project: &Pkg,
    opts: &CreateProjectsGraphOptions<'_>,
) -> Vec<(String, String)>
where
    Pkg: GraphProject,
{
    let Some(rewriter) = opts.dependency_rewriter else {
        return project.merged_dependencies(opts.ignore_dev_deps);
    };
    let mut groups = project.dependency_groups(opts.ignore_dev_deps);
    rewriter.rewrite_dependencies(project, &mut groups);
    groups.merge()
}

/// Each importer's edges resolve against the immutable lookup tables only,
/// so the importers fan out across the rayon pool; the per-importer
/// unmatched lists are flattened in importer order, keeping the reported
/// set and its order deterministic.
fn resolve_all_edges(
    dependency_lists: &[Vec<(String, String)>],
    lookups: &Lookups<'_>,
) -> (Vec<Vec<PathBuf>>, Vec<Unmatched>) {
    let per_importer: Vec<(Vec<PathBuf>, Vec<Unmatched>)> = dependency_lists
        .par_iter()
        .enumerate()
        .map(|(importer, dependencies)| resolve_importer_edges(importer, dependencies, lookups))
        .collect();
    let mut all_edges: Vec<Vec<PathBuf>> = Vec::with_capacity(per_importer.len());
    let mut unmatched = Vec::new();
    for (edges, importer_unmatched) in per_importer {
        all_edges.push(edges);
        unmatched.extend(importer_unmatched);
    }
    (all_edges, unmatched)
}

/// Every importer that declares each manifest name.
fn index_by_name(names: &[Option<String>]) -> HashMap<String, Vec<usize>> {
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, name) in names.iter().enumerate() {
        if let Some(name) = name {
            by_name
                .entry(name.clone())
                .or_default()
                .push(index);
        }
    }
    by_name
}

/// The importer each root directory belongs to, keyed by its normalized path.
fn index_by_dir(node_keys: &[PathBuf]) -> HashMap<PathBuf, usize> {
    let mut by_dir = HashMap::with_capacity(node_keys.len());
    for (index, key) in node_keys.iter().enumerate() {
        by_dir.insert(lexical_normalize(key), index);
    }
    by_dir
}

/// The sibling projects one importer's dependencies resolve to, and the
/// specifiers that matched none.
fn resolve_importer_edges(
    importer: usize,
    dependencies: &[(String, String)],
    lookups: &Lookups<'_>,
) -> (Vec<PathBuf>, Vec<Unmatched>) {
    let mut edges = Vec::new();
    let mut unmatched = Vec::new();
    for (dep_name, raw_spec) in dependencies {
        if let Some(target) = resolve_edge(importer, dep_name, raw_spec, lookups, &mut unmatched) {
            edges.push(target);
        }
    }
    (edges, unmatched)
}

/// Immutable lookup tables shared across edge resolution, snapshotted
/// from the project list so the helpers borrow rather than re-read.
struct Lookups<'a> {
    node_keys: &'a [PathBuf],
    names: &'a [Option<String>],
    versions: &'a [Option<String>],
    by_name: &'a HashMap<String, Vec<usize>>,
    by_dir: &'a HashMap<PathBuf, usize>,
    link_workspace_packages: Option<bool>,
    catalogs: Option<WorkspaceCatalogs<'a>>,
}

/// How a non-`workspace:` specifier is matched against siblings.
enum SpecKind<'a> {
    /// A local path (`file:` / `link:` / relative / absolute), matched
    /// by directory. Carries the path portion to resolve against the
    /// importer's root directory.
    Directory(&'a str),
    /// A semver version or range, matched by name + version.
    VersionOrRange,
    /// Neither (tag, git URL, `npm:` alias, ...), no edge.
    Skip,
}

fn resolve_edge(
    importer: usize,
    dep_name: &str,
    raw_spec: &str,
    lookups: &Lookups,
    unmatched: &mut Vec<Unmatched>,
) -> Option<PathBuf> {
    let catalog_spec = resolve_catalog_spec(importer, dep_name, raw_spec, lookups);
    let raw_spec = catalog_spec.as_deref().unwrap_or(raw_spec);
    if raw_spec.starts_with("workspace:") {
        let spec = WorkspaceSpec::parse(raw_spec)?;
        let name = spec.alias.as_deref().unwrap_or(dep_name);
        if let SpecKind::Directory(path) = classify(&spec.version) {
            return resolve_directory(importer, path, lookups);
        }
        let range =
            if matches_any_workspace_version(&spec.version) { "*" } else { spec.version.as_str() };
        return resolve_workspace_spec(name, range, lookups, unmatched);
    }

    if let Some((name, selector)) = npm_alias_target(dep_name, raw_spec) {
        return match classify(selector) {
            SpecKind::VersionOrRange => resolve_by_name_version(name, selector, lookups, unmatched),
            SpecKind::Directory(_) | SpecKind::Skip => None,
        };
    }

    match classify(raw_spec) {
        SpecKind::Directory(path) => resolve_directory(importer, path, lookups),
        SpecKind::VersionOrRange => resolve_by_name_version(dep_name, raw_spec, lookups, unmatched),
        SpecKind::Skip => None,
    }
}

/// The package an `npm:` alias points at and the selector it asks for,
/// split the way the npm resolver splits them: the last `@` past the
/// first character separates `<name>@<selector>`, and without one the
/// body is a selector for `dep_name` itself. `None` for a specifier that
/// is not an `npm:` alias.
///
/// The npm resolver claims only a version, range or tag as the selector,
/// so a caller must not read a path-shaped selector as a directory.
fn npm_alias_target<'a>(dep_name: &'a str, raw_spec: &'a str) -> Option<(&'a str, &'a str)> {
    let aliased = raw_spec.strip_prefix("npm:")?;
    if !aliased.is_empty() && is_valid_semver_range(aliased) {
        return Some((dep_name, aliased));
    }
    Some(match aliased.rfind('@') {
        Some(index) if index >= 1 && index + 1 < aliased.len() => {
            (&aliased[..index], &aliased[index + 1..])
        }
        Some(index) if index >= 1 => (&aliased[..index], "latest"),
        _ => (aliased, "latest"),
    })
}

/// The catalog entry a `catalog:` specifier names, with a local path
/// re-anchored from the workspace directory to the importer's.
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::needless_borrowed_parameters,
        reason = "`dep_name` is copied only for a `catalog:` specifier when catalogs exist, after the early returns, so an owned parameter would allocate for every dependency."
    )
)]
fn resolve_catalog_spec(
    importer: usize,
    dep_name: &str,
    raw_spec: &str,
    lookups: &Lookups,
) -> Option<String> {
    let catalogs = lookups.catalogs?;
    parse_catalog_protocol(raw_spec)?;
    let wanted =
        WantedDependency { alias: dep_name.to_string(), bare_specifier: raw_spec.to_string() };
    let anchor = CatalogAnchor::Reanchor {
        workspace_dir: catalogs.workspace_dir,
        consumer_dir: Some(&lookups.node_keys[importer]),
    };
    match resolve_from_catalog(catalogs.catalogs, &wanted, anchor) {
        CatalogResolutionResult::Found(found) => Some(found.resolution.specifier),
        CatalogResolutionResult::Misconfiguration(_) | CatalogResolutionResult::Unused => None,
    }
}

/// Resolve a local-path dependency to a sibling by directory: join the
/// path onto the importer's root, normalize, and look it up in the
/// by-directory index.
fn resolve_directory(importer: usize, path: &str, lookups: &Lookups) -> Option<PathBuf> {
    let resolved = lexical_normalize(&lookups.node_keys[importer].join(path));
    lookups.by_dir
        .get(&resolved)
        .map(|&index| lookups.node_keys[index].clone())
}

/// Resolve a `workspace:` range to a sibling. A sibling without a
/// version matches by name alone.
fn resolve_workspace_spec(
    dep_name: &str,
    range: &str,
    lookups: &Lookups,
    unmatched: &mut Vec<Unmatched>,
) -> Option<PathBuf> {
    let candidates = lookups.by_name.get(dep_name)?;
    if candidates
        .iter()
        .all(|&index| lookups.versions[index].is_none())
    {
        let index = *candidates
            .iter()
            .find(|&&index| lookups.names[index].as_deref() == Some(dep_name))?;
        return Some(lookups.node_keys[index].clone());
    }
    resolve_among_candidates(dep_name, range, candidates, lookups, unmatched)
}

/// Resolve a plain version or range to a sibling when
/// `link-workspace-packages` allows it.
fn resolve_by_name_version(
    dep_name: &str,
    raw_spec: &str,
    lookups: &Lookups,
    unmatched: &mut Vec<Unmatched>,
) -> Option<PathBuf> {
    let candidates = lookups.by_name.get(dep_name)?;
    if !lookups.link_workspace_packages.unwrap_or(true) {
        unmatched.push(Unmatched { pkg_name: dep_name.to_string(), range: raw_spec.to_string() });
        return None;
    }
    resolve_among_candidates(dep_name, raw_spec, candidates, lookups, unmatched)
}

fn resolve_among_candidates(
    dep_name: &str,
    raw_spec: &str,
    candidates: &[usize],
    lookups: &Lookups,
    unmatched: &mut Vec<Unmatched>,
) -> Option<PathBuf> {
    let candidate_versions: Vec<&str> = candidates
        .iter()
        .filter_map(|&index| lookups.versions[index].as_deref())
        .collect();

    if candidate_versions.contains(&raw_spec) {
        let index = *candidates
            .iter()
            .find(|&&index| lookups.versions[index].as_deref() == Some(raw_spec))?;
        return Some(lookups.node_keys[index].clone());
    }

    let owned_versions: Vec<String> = candidate_versions
        .iter()
        .map(|&version| version.to_string())
        .collect();
    match resolve_workspace_range(raw_spec, &owned_versions) {
        None => {
            unmatched.push(Unmatched {
                pkg_name: dep_name.to_string(),
                range: raw_spec.to_string(),
            });
            None
        }
        Some(matched) => {
            let index = *candidates
                .iter()
                .find(|&&index| lookups.versions[index].as_deref() == Some(matched.as_str()))?;
            Some(lookups.node_keys[index].clone())
        }
    }
}

/// Classify a non-`workspace:` specifier into the shapes
/// [`create_projects_graph()`] acts on. See the function's doc comment
/// for why this is a focused check rather than a full
/// `npm-package-arg` resolve.
fn classify(spec: &str) -> SpecKind<'_> {
    if let Some(rest) = spec
        .strip_prefix("file:")
        .or_else(|| spec.strip_prefix("link:"))
    {
        return SpecKind::Directory(rest);
    }
    if is_path_like(spec) {
        return SpecKind::Directory(spec);
    }
    if Version::parse(spec).is_ok() || is_valid_semver_range(spec) {
        return SpecKind::VersionOrRange;
    }
    SpecKind::Skip
}

/// Whether `spec` looks like a filesystem path rather than a version or
/// protocol-prefixed selector.
fn is_path_like(spec: &str) -> bool {
    matches!(spec, "." | "..")
        || spec.starts_with("./")
        || spec.starts_with("../")
        || spec.starts_with(r".\")
        || spec.starts_with(r"..\")
        || spec.starts_with('/')
        || spec.starts_with('\\')
        || spec.starts_with("~/")
        || has_windows_drive_prefix(spec)
}

/// `C:\` / `C:/` style Windows drive prefixes.
fn has_windows_drive_prefix(spec: &str) -> bool {
    let mut chars = spec.chars();
    matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(letter), Some(':'), Some('/' | '\\')) if letter.is_ascii_alphabetic(),
    )
}

#[cfg(test)]
mod tests;
