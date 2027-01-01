//! The workspace-project-graph walks the recursive commands share: the
//! dependency edges among the `--filter`-selected projects, their topological
//! order, and the workspace dependencies a selection reaches.

use super::{
    RecursiveSelection,
    filter_graphs,
    filter_graphs::selector_filter_options,
    linked_dependencies::LinkedEdgesConfig,
};
use indexmap::IndexMap;
use pnpm_config::Config;
use pnpm_package_manager::{
    GraphSequencerResult,
    graph_sequencer,
};
use pnpm_workspace_projects_filter::{
    parse_project_selector,
    project_selector_with_dependencies,
};
use pnpm_workspace_projects_graph::ProjectGraph;
use rayon::prelude::*;
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// The dependency edges among the `--filter`-selected projects, resolved
/// through the full workspace graph so a relationship between two selected
/// projects via an unselected one becomes a direct edge. Keys keep the
/// selection order.
pub fn filtered_projects_dependencies<Pkg: Sync>(
    selected: &ProjectGraph<Pkg>,
    all: &ProjectGraph<Pkg>,
    prod_all: Option<&ProjectGraph<Pkg>>,
    prod_only_selected: &HashSet<PathBuf>,
) -> IndexMap<PathBuf, Vec<PathBuf>> {
    let sorted: HashSet<&Path> = selected
        .keys()
        .map(PathBuf::as_path)
        .collect();
    // Each project's tunneling walk reads only shared references, so
    // the projects fan out across the rayon pool; collecting the
    // parallel iterator into a `Vec` keeps the selection order.
    selected
        .keys()
        .collect::<Vec<_>>()
        .par_iter()
        .map(|&project_dir| {
            let full_graph = match prod_all {
                Some(prod_all) if prod_only_selected.contains(project_dir) => prod_all,
                _ => all,
            };
            (project_dir.clone(), sorted_dependencies(selected, full_graph, project_dir, &sorted))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .collect()
}

/// Sequence `projects_graph` into one deterministic topological order,
/// resolving transitive edges through `full_projects_graph`.
pub fn sequence_graph<Pkg>(
    projects_graph: &ProjectGraph<Pkg>,
    full_projects_graph: &ProjectGraph<Pkg>,
) -> GraphSequencerResult<PathBuf> {
    sequence_graph_by_project(projects_graph, |_| full_projects_graph)
}

/// Sequence `projects_graph`, resolving each project's transitive edges
/// through the full graph that `full_graph_for` returns for it. A
/// `--filter-prod` selection routes its projects to the prod-pruned graph so
/// pruned dev edges stay pruned, while regular projects route to the full
/// graph.
pub(super) fn sequence_graph_by_project<'g, Pkg: 'g>(
    projects_graph: &ProjectGraph<Pkg>,
    full_graph_for: impl Fn(&Path) -> &'g ProjectGraph<Pkg>,
) -> GraphSequencerResult<PathBuf> {
    let sorted_dirs: Vec<PathBuf> = projects_graph.keys().cloned().collect();
    let sorted: HashSet<&Path> = sorted_dirs
        .iter()
        .map(PathBuf::as_path)
        .collect();
    let dependency_graph: HashMap<PathBuf, Vec<PathBuf>> = projects_graph
        .keys()
        .map(|project_dir| {
            let dependencies = sorted_dependencies(
                projects_graph,
                full_graph_for(project_dir),
                project_dir,
                &sorted,
            );
            (project_dir.clone(), dependencies)
        })
        .collect();
    graph_sequencer(&dependency_graph, &sorted_dirs)
}

/// The dependencies of `project_dir` that are themselves in `sorted`, reached
/// by tunneling past any project outside `sorted`. A transitive dependency
/// between two sorted projects thus becomes a direct edge.
///
/// `project_dir`'s own edges are read from `projects_graph`, so a selection
/// that deliberately narrows them (e.g. a prod-only filter that drops dev
/// edges) is respected; `full_projects_graph` is consulted only to walk
/// through the projects outside `sorted`.
fn sorted_dependencies<Pkg>(
    projects_graph: &ProjectGraph<Pkg>,
    full_projects_graph: &ProjectGraph<Pkg>,
    project_dir: &Path,
    sorted: &HashSet<&Path>,
) -> Vec<PathBuf> {
    let mut dependencies: Vec<PathBuf> = Vec::new();
    // Borrowed paths and an FxHash set: this walk runs once per
    // selected project, and cloning every visited `PathBuf` into a
    // SipHash set dominated it on a workspace-scale graph.
    let mut visited: rustc_hash::FxHashSet<&Path> = rustc_hash::FxHashSet::default();
    let mut stack: Vec<&Path> = projects_graph
        .get(project_dir)
        .map(|node| {
            node.dependencies
                .iter()
                .map(PathBuf::as_path)
                .collect()
        })
        .unwrap_or_default();
    while let Some(dependency_dir) = stack.pop() {
        if dependency_dir == project_dir || !visited.insert(dependency_dir) {
            continue;
        }
        if sorted.contains(dependency_dir) {
            dependencies.push(dependency_dir.to_path_buf());
        } else if let Some(node) = full_projects_graph.get(dependency_dir) {
            stack.extend(node.dependencies.iter().map(PathBuf::as_path));
        }
    }
    dependencies
}

/// The projects a gated recursive command holds to the modules-directory
/// requirement: `project_dirs` themselves, plus every workspace dependency
/// they reach that the installs the gate spawns cover.
///
/// A workspace dependency that is not installed leaves the selection out of
/// date too. With one shared lockfile, the install the gate spawns selects the
/// dependencies of the selected projects, and a negated selector reaches it
/// unchanged, so a dependency it excludes is not required; `project_dirs`
/// themselves always are. A workspace dependency the project injects as a copy
/// ([`Config::injects_workspace_copies`]) is part of that project's own
/// install, though what the copy links is still required. `prefix` is where
/// the command's path selectors resolve.
pub fn projects_to_verify<'dirs>(
    project_dirs: impl IntoIterator<Item = &'dirs Path>,
    selection: &RecursiveSelection<'_>,
    config: &Config,
    prefix: &Path,
) -> miette::Result<Vec<PathBuf>> {
    if !config.verify_deps_before_run.is_enabled() {
        return Ok(Vec::new());
    }
    let project_dirs: Vec<&Path> = project_dirs.into_iter().collect();
    let linked_edges_config = config
        .injects_workspace_copies()
        .then(|| LinkedEdgesConfig::load(config, prefix, selection.full_graph()))
        .transpose()?;
    let linked_edges = linked_edges_config
        .as_ref()
        .map(|linked_edges_config| linked_edges_config.edges(config));
    let mut projects = projects_with_workspace_dependencies_filtered(
        project_dirs.iter().copied(),
        selection.full_graph(),
        selection.prod_all.as_ref(),
        &selection.prod_only_selected,
        |parent, pkg, deps| match &linked_edges {
            Some(linked_edges) => linked_edges.reach(parent, *pkg, deps),
            None => deps
                .iter()
                .map(|dep_dir| (dep_dir.as_path(), Reach::Linked))
                .collect(),
        },
    );
    if config.shares_one_lockfile() && has_negated_selector(config) {
        let mut kept = install_selected_projects(selection, config, prefix)?;
        kept.extend(project_dirs.iter().map(|dir| dir.to_path_buf()));
        projects.retain(|project_dir| kept.contains(project_dir));
    }
    Ok(projects)
}

fn has_negated_selector(config: &Config) -> bool {
    config.filter
        .iter()
        .chain(&config.filter_prod)
        .any(|selector| selector.starts_with('!'))
}

/// The projects the install the gate spawns selects, evaluated against the
/// graphs the command's own selection was drawn from.
fn install_selected_projects(
    selection: &RecursiveSelection<'_>,
    config: &Config,
    prefix: &Path,
) -> miette::Result<HashSet<PathBuf>> {
    let selectors: Vec<_> = config
        .ordered_filters()
        .into_iter()
        .map(|(source, filter)| {
            let expanded = project_selector_with_dependencies(filter);
            let mut selector = parse_project_selector(&expanded, prefix);
            selector.follow_prod_deps_only = source == pnpm_config::FilterSource::FilterProd;
            selector
        })
        .collect();
    let walk_opts = selector_filter_options(selection.full_graph(), &selectors, config, prefix)?;
    let filtered =
        filter_graphs(selection.full_graph(), selection.prod_all.as_ref(), &selectors, &walk_opts)?;
    Ok(filtered.selected_projects.into_iter().collect())
}

/// How a dependent reaches a workspace project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Reach {
    /// A symlink to the project's source, which needs the project installed.
    Linked,
    /// A copy inside the dependent. The project needs no install, but the
    /// copy links what the project links.
    Copied,
}

/// `project_dirs` together with every workspace project they reach through
/// links, directly or transitively, passing through copies. `filter_edges`
/// gives the dependency edges of each parent node `((parent_dir, reach),
/// &parent_node.package, &parent_node.dependencies)` with their [`Reach`],
/// where `reach` is how the walk reached the parent.
///
/// The install a gated command spawns selects the dependencies of the projects
/// the command selected, so a project whose workspace dependency has no modules
/// directory is not up to date either. `all` is the graph the walk reads;
/// a project named by `prod_only_selected` reads `prod_all` instead, as
/// [`filtered_projects_dependencies`] does, so a dev-only workspace dependency
/// of a `--filter-prod` selection is not required.
///
/// Each graph keeps one visited set across all roots, so a dependency shared
/// by several selected projects is walked once.
pub(super) fn projects_with_workspace_dependencies_filtered<'graph, 'dirs, Pkg, Filter>(
    project_dirs: impl IntoIterator<Item = &'dirs Path>,
    all: &'graph ProjectGraph<Pkg>,
    prod_all: Option<&'graph ProjectGraph<Pkg>>,
    prod_only_selected: &HashSet<PathBuf>,
    filter_edges: Filter,
) -> Vec<PathBuf>
where
    Filter: Fn((&Path, Reach), &Pkg, &'graph [PathBuf]) -> Vec<(&'graph Path, Reach)>,
{
    let mut all_walk = DependencyWalk::new(all, &filter_edges);
    let mut prod_walk = prod_all.map(|graph| DependencyWalk::new(graph, &filter_edges));
    let mut outside_graph: Vec<&Path> = Vec::new();
    for project_dir in project_dirs {
        let walk = match &mut prod_walk {
            Some(prod_walk) if prod_only_selected.contains(project_dir) => prod_walk,
            _ => &mut all_walk,
        };
        if !walk.visit_from(project_dir) {
            outside_graph.push(project_dir);
        }
    }
    let mut collected: rustc_hash::FxHashSet<&Path> = rustc_hash::FxHashSet::default();
    all_walk.visited
        .into_iter()
        .chain(prod_walk.into_iter().flat_map(|walk| walk.visited))
        .chain(outside_graph)
        .filter(|project_dir| collected.insert(project_dir))
        .map(Path::to_path_buf)
        .collect()
}

/// A walk along the dependency edges of one graph, from any number of roots.
struct DependencyWalk<'graph, 'filter, Pkg, Filter> {
    graph: &'graph ProjectGraph<Pkg>,
    filter_edges: &'filter Filter,
    /// The projects whose edges the walk has followed, by how it reached
    /// them: a copy has fewer edges than a link.
    walked: rustc_hash::FxHashSet<(&'graph Path, Reach)>,
    held: rustc_hash::FxHashSet<&'graph Path>,
    /// The projects reached through links, in the order they were first
    /// reached.
    visited: Vec<&'graph Path>,
}

impl<'graph, 'filter, Pkg, Filter> DependencyWalk<'graph, 'filter, Pkg, Filter>
where
    Filter: Fn((&Path, Reach), &Pkg, &'graph [PathBuf]) -> Vec<(&'graph Path, Reach)>,
{
    fn new(graph: &'graph ProjectGraph<Pkg>, filter_edges: &'filter Filter) -> Self {
        DependencyWalk {
            graph,
            filter_edges,
            walked: rustc_hash::FxHashSet::default(),
            held: rustc_hash::FxHashSet::default(),
            visited: Vec::new(),
        }
    }

    /// Visit `root` and every project it reaches through links that no earlier
    /// root reached. Returns `false`, visiting nothing, when `root` is not in
    /// the graph.
    fn visit_from(&mut self, root: &Path) -> bool {
        let Some(root) = self.graph.get_key_value(root).map(|(root, _)| root.as_path()) else {
            return false;
        };
        let mut stack = vec![(root, Reach::Linked)];
        while let Some((project_dir, reach)) = stack.pop() {
            if reach == Reach::Linked && self.held.insert(project_dir) {
                self.visited.push(project_dir);
            }
            if !self.walked.insert((project_dir, reach)) {
                continue;
            }
            if let Some(node) = self.graph.get(project_dir) {
                stack.extend((self.filter_edges)(
                    (project_dir, reach),
                    &node.package,
                    &node.dependencies,
                ));
            }
        }
        true
    }
}
