pub mod from_projects;

pub use from_projects::{
    filter_projects,
    filter_projects_by_selector_objects,
};
pub use with_prod_graph::{
    FilteredGraphProjects,
    filter_workspace_projects,
    filter_workspace_projects_with_prod_graph,
};

use crate::{
    get_changed_projects::{
        GetChangedProjectsOptions,
        ProjectDependencies,
        get_changed_projects,
    },
    glob,
    parse_project_selector::{
        DependencyTraversal,
        ProjectSelector,
    },
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_catalogs_types::Catalogs;
use pnpm_matcher::WildcardMatcher;
use pnpm_workspace_projects_graph::{
    BaseProject,
    ProjectGraph,
};
use std::{
    borrow::Cow,
    collections::HashSet,
    ops::Range,
    path::{
        Component,
        Path,
        PathBuf,
    },
};

/// One raw `--filter` / `--filter-prod` entry, before parsing.
#[derive(Debug, Clone)]
pub struct WorkspaceFilter {
    pub filter: String,
    /// `true` for `--filter-prod` entries, which follow production
    /// dependencies only.
    pub follow_prod_deps_only: bool,
}

/// Outcome of a filter run: the selected projects (in selection order)
/// and the selectors that matched nothing.
#[derive(Debug, Default, Clone)]
pub struct FilteredProjects {
    /// Selected project root directories, in selection order.
    pub selected_projects: Vec<PathBuf>,
    pub unmatched_filters: Vec<String>,
}

/// Options for [`filter_workspace_projects`].
#[derive(Debug, Default, Clone)]
pub struct FilterWorkspaceProjectsOptions {
    /// Match directory selectors with glob semantics (`{packages/*}`)
    /// rather than the default subdirectory check.
    pub use_glob_dir_filtering: bool,
    /// Directory a `[<since>]` selector's git diff runs in when the
    /// selector has no `{dir}` part, normally the workspace root.
    pub workspace_dir: PathBuf,
    /// `testPattern`: glob patterns naming test files. A `[<since>]`
    /// selector selects a project whose changed files all match these
    /// patterns without the project's dependents.
    pub test_pattern: Vec<String>,
    /// `changedFilesIgnorePattern`: glob patterns of changed files a
    /// `[<since>]` selector ignores.
    pub changed_files_ignore_pattern: Vec<String>,
    /// The dependencies a `[<since>]` selector checks for changed catalog
    /// entries, keyed by root directory. `None` checks the dependencies each
    /// graph node declares.
    pub project_dependencies: Option<ProjectDependencies>,
}

/// Options for [`filter_projects`] / [`filter_projects_by_selector_objects`].
#[derive(Debug, Clone)]
pub struct FilterProjectsOptions {
    /// Directory that path selectors resolve against.
    pub prefix: PathBuf,
    /// Tri-state `linkWorkspacePackages`, forwarded to
    /// [`create_projects_graph()`](pnpm_workspace_projects_graph::create_projects_graph).
    pub link_workspace_packages: Option<bool>,
    pub use_glob_dir_filtering: bool,
    /// See [`FilterWorkspaceProjectsOptions::workspace_dir`].
    pub workspace_dir: PathBuf,
    /// See [`FilterWorkspaceProjectsOptions::test_pattern`].
    pub test_pattern: Vec<String>,
    /// See [`FilterWorkspaceProjectsOptions::changed_files_ignore_pattern`].
    pub changed_files_ignore_pattern: Vec<String>,
    /// The workspace catalogs a `catalog:` dependency resolves through,
    /// with relative paths measured from `workspace_dir`.
    pub catalogs: Option<Catalogs>,
}

/// Error type of the filter functions.
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum FilterError {
    /// The `git diff` behind a `[<since>]` changed-packages selector
    /// failed, unknown revision, not a git repository, or git could
    /// not be spawned. Carries git's stderr under pnpm's
    /// `ERR_PNPM_FILTER_CHANGED` code.
    #[display("Filtering by changed packages failed. {stderr}")]
    #[diagnostic(code(ERR_PNPM_FILTER_CHANGED))]
    FilterChanged {
        #[error(not(source))]
        stderr: String,
    },

    /// The installed git is too old for the `[<since>]` selector.
    #[display(
        "Filtering by changed packages failed. The [<since>] selector requires git {}.{} or newer, but git {}.{} is installed.",
        crate::get_changed_projects::MIN_GIT_VERSION.0,
        crate::get_changed_projects::MIN_GIT_VERSION.1,
        found.0,
        found.1
    )]
    #[diagnostic(code(ERR_PNPM_FILTER_CHANGED))]
    GitTooOld { found: (u32, u32) },

    /// A `testPattern` / `changedFilesIgnorePattern` glob did not
    /// compile.
    #[display("Invalid pattern {pattern:?}: {message}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_PROJECTS_FILTER_INVALID_PATTERN))]
    InvalidPattern { pattern: String, message: String },

    /// A selector resolved to neither a name pattern, a directory, nor a
    /// diff. The message includes the offending selector so CLI input is
    /// debuggable.
    #[display("Unsupported project selector: {selector}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_PROJECTS_FILTER_UNSUPPORTED_SELECTOR))]
    UnsupportedSelector {
        #[error(not(source))]
        selector: String,
    },
}

pub(super) struct FilterGraphResult {
    pub(super) selected: Vec<PathBuf>,
    pub(super) unmatched_filters: Vec<String>,
}

pub(super) fn filter_graph<Pkg>(
    projects_graph: &ProjectGraph<Pkg>,
    opts: &FilterWorkspaceProjectsOptions,
    selectors: &[&ProjectSelector],
) -> Result<FilterGraphResult, FilterError>
where
    Pkg: BaseProject,
{
    let mut walk = WalkState::default();
    let mut unmatched_filters: Vec<String> = Vec::new();
    let mut glob_cache = GlobDirCache::for_selectors(selectors, opts);

    let forward =
        |id: &Path| projects_graph.get(id).map(|node| node.dependencies.as_slice());
    let reversed_graph = selectors
        .iter()
        .any(|selector| selector.traversal.include_dependents)
        .then(|| reverse_graph(projects_graph));
    let reverse = |id: &Path| {
        reversed_graph
            .as_ref()
            .and_then(|graph| graph.get(id))
            .map(Vec::as_slice)
    };

    for selector in selectors {
        let entries = resolve_selector_entries(selector, projects_graph, opts, &mut glob_cache)?;
        if entries.regular.is_empty() && entries.test_only.is_empty() {
            record_unmatched_filter(selector, &mut unmatched_filters);
        }

        if !entries.test_only.is_empty() {
            walk.select_entries(
                DependencyTraversal { include_dependents: false, ..selector.traversal },
                &entries.test_only,
                &forward,
                &reverse,
            );
        }
        walk.select_entries(selector.traversal, &entries.regular, &forward, &reverse);
    }

    Ok(FilterGraphResult { selected: walk.into_selected(), unmatched_filters })
}

struct SelectorEntries<'graph> {
    regular: Vec<Cow<'graph, Path>>,
    test_only: Vec<Cow<'graph, Path>>,
}

fn resolve_selector_entries<'graph, Pkg: BaseProject>(
    selector: &ProjectSelector,
    projects_graph: &'graph ProjectGraph<Pkg>,
    opts: &FilterWorkspaceProjectsOptions,
    glob_cache: &mut GlobDirCache<'graph>,
) -> Result<SelectorEntries<'graph>, FilterError> {
    let mut test_only: Vec<Cow<'graph, Path>> = Vec::new();
    let mut entries = if let Some(diff) = &selector.diff {
        let changed = changed_selector_projects(projects_graph, opts, selector, diff)?;
        test_only = changed.ignore_dependent_for_projects
            .into_iter()
            .map(Cow::Owned)
            .collect();
        Some(
            changed.changed_projects
                .into_iter()
                .map(Cow::Owned)
                .collect(),
        )
    } else {
        match_selector_path(projects_graph, selector, opts, glob_cache)
    };

    if let Some(pattern) = &selector.name_pattern {
        if !test_only.is_empty() {
            // Resolve unscoped names across both groups before applying their different walks.
            let test_dirs: HashSet<&Path> = test_only
                .iter()
                .map(AsRef::as_ref)
                .collect();
            let mut candidates = entries.unwrap_or_default();
            candidates.extend(test_only.iter().cloned());
            let (test_only, regular) =
                match_named_entries(projects_graph, Some(&candidates), pattern)
                    .into_iter()
                    .partition(|dir| test_dirs.contains(dir.as_ref()));
            return Ok(SelectorEntries { regular, test_only });
        }
        entries = Some(match_named_entries(projects_graph, entries.as_deref(), pattern));
    }

    let regular = entries.ok_or_else(|| FilterError::UnsupportedSelector {
        selector: format!("{selector:?}"),
    })?;
    Ok(SelectorEntries { regular, test_only })
}

fn match_selector_path<'graph, Pkg: BaseProject>(
    projects_graph: &'graph ProjectGraph<Pkg>,
    selector: &ProjectSelector,
    opts: &FilterWorkspaceProjectsOptions,
    glob_cache: &mut GlobDirCache<'graph>,
) -> Option<Vec<Cow<'graph, Path>>> {
    selector.parent_dir
        .as_deref()
        .map(|parent_dir| {
            match_projects_by_path(
                projects_graph,
                parent_dir,
                selector.use_glob_dir_filtering.unwrap_or(opts.use_glob_dir_filtering),
                glob_cache,
            )
        })
}

fn changed_selector_projects<Pkg: BaseProject>(
    projects_graph: &ProjectGraph<Pkg>,
    opts: &FilterWorkspaceProjectsOptions,
    selector: &ProjectSelector,
    diff: &str,
) -> Result<crate::get_changed_projects::ChangedProjects, FilterError> {
    let project_dependencies = match &opts.project_dependencies {
        Some(project_dependencies) => Cow::Borrowed(project_dependencies),
        None => Cow::Owned(
            projects_graph
                .iter()
                .map(|(dir, node)| (dir.clone(), node.package.merged_dependencies(false)))
                .collect(),
        ),
    };
    get_changed_projects(
        projects_graph.keys().cloned().collect(),
        diff,
        &GetChangedProjectsOptions {
            include_untracked: false,
            workspace_dir: &opts.workspace_dir,
            working_dir: selector.parent_dir.as_deref(),
            test_pattern: &opts.test_pattern,
            changed_files_ignore_pattern: &opts.changed_files_ignore_pattern,
            project_dependencies: Some(&project_dependencies),
            use_glob_dir_filtering: selector.use_glob_dir_filtering.unwrap_or(
                opts.use_glob_dir_filtering,
            ),
        },
    )
}

/// Select candidate projects whose name matches `pattern`, falling back
/// to a `@*/`-scoped match when an unscoped pattern matches nothing.
fn match_named_entries<'graph, Pkg: BaseProject>(
    graph: &'graph ProjectGraph<Pkg>,
    entries: Option<&[Cow<'graph, Path>]>,
    pattern: &str,
) -> Vec<Cow<'graph, Path>> {
    let matches = filter_by_name_pattern(graph, entries, pattern, None);
    if matches.is_empty() && !pattern.starts_with('@') && !pattern.contains('/') {
        let scoped_pattern = format!("@*/{pattern}");
        let scoped_matches = filter_by_name_pattern(graph, entries, &scoped_pattern, Some(2));
        return if scoped_matches.len() == 1 { scoped_matches } else { Vec::new() };
    }
    matches
}

fn filter_by_name_pattern<'graph, Pkg: BaseProject>(
    graph: &'graph ProjectGraph<Pkg>,
    entries: Option<&[Cow<'graph, Path>]>,
    pattern: &str,
    limit: Option<usize>,
) -> Vec<Cow<'graph, Path>> {
    let (is_ignore, body) = match pattern.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (false, pattern),
    };
    let matcher = WildcardMatcher::new(body);
    let matches_name =
        |name: Option<&str>| name.is_some_and(|name| matcher.matches(name) != is_ignore);
    let max_count = limit.unwrap_or(usize::MAX);

    match entries {
        None => graph
            .iter()
            .filter(|(_, node)| matches_name(node.package.manifest_name()))
            .map(|(id, _)| Cow::Borrowed(id.as_path()))
            .take(max_count)
            .collect(),
        Some(ids) => ids
            .iter()
            .filter(|id| {
                let name = graph.get(id.as_ref()).and_then(|node| node.package.manifest_name());
                matches_name(name)
            })
            .take(max_count)
            .cloned()
            .collect(),
    }
}

fn record_unmatched_filter(selector: &ProjectSelector, unmatched_filters: &mut Vec<String>) {
    if let Some(name_pattern) = &selector.name_pattern {
        unmatched_filters.push(name_pattern.clone());
    }
    if let Some(parent_dir) = &selector.parent_dir {
        unmatched_filters.push(parent_dir.to_string_lossy().into_owned());
    }
}

enum NormalizedDirs<'graph> {
    Uncached,
    Pending,
    Cached(Vec<(&'graph PathBuf, Cow<'graph, str>)>),
}

struct GlobDirCache<'graph> {
    normalized_dirs: NormalizedDirs<'graph>,
    segments_buf: Vec<Range<usize>>,
    dp_buf: Vec<bool>,
}

impl<'graph> GlobDirCache<'graph> {
    fn for_selectors(
        selectors: &[&ProjectSelector],
        opts: &FilterWorkspaceProjectsOptions,
    ) -> Self {
        let glob_selector_count = selectors
            .iter()
            .filter(|selector| {
                selector.diff.is_none()
                    && selector.parent_dir.is_some()
                    && selector.use_glob_dir_filtering.unwrap_or(opts.use_glob_dir_filtering)
            })
            .take(2)
            .count();
        let normalized_dirs = if glob_selector_count >= 2 {
            NormalizedDirs::Pending
        } else {
            NormalizedDirs::Uncached
        };
        Self { normalized_dirs, segments_buf: Vec::new(), dp_buf: Vec::new() }
    }

    fn match_projects<Pkg>(
        &mut self,
        projects_graph: &'graph ProjectGraph<Pkg>,
        pattern: &Path,
    ) -> Vec<Cow<'graph, Path>> {
        let dir_glob = glob::DirGlob::new(&pattern.to_string_lossy());
        if matches!(self.normalized_dirs, NormalizedDirs::Uncached) {
            return match_projects_uncached(
                projects_graph,
                &dir_glob,
                &mut self.segments_buf,
                &mut self.dp_buf,
            );
        }
        let dirs = ensure_cached_dirs(&mut self.normalized_dirs, projects_graph);
        dirs.iter()
            .filter(|(_, normalized)| {
                dir_glob.is_match_normalized(normalized, &mut self.segments_buf, &mut self.dp_buf)
            })
            .map(|(id, _)| Cow::Borrowed(id.as_path()))
            .collect()
    }
}

fn match_projects_uncached<'graph, Pkg>(
    projects_graph: &'graph ProjectGraph<Pkg>,
    dir_glob: &glob::DirGlob,
    segments_buf: &mut Vec<Range<usize>>,
    dp_buf: &mut Vec<bool>,
) -> Vec<Cow<'graph, Path>> {
    let mut normalized_buf = String::new();
    projects_graph
        .keys()
        .filter(|id| {
            let lossy = id.to_string_lossy();
            let normalized = glob::normalize_with_buf(&lossy, &mut normalized_buf);
            dir_glob.is_match_normalized(normalized, segments_buf, dp_buf)
        })
        .map(PathBuf::as_path)
        .map(Cow::Borrowed)
        .collect()
}

fn ensure_cached_dirs<'cache, 'graph, Pkg>(
    slot: &'cache mut NormalizedDirs<'graph>,
    projects_graph: &'graph ProjectGraph<Pkg>,
) -> &'cache [(&'graph PathBuf, Cow<'graph, str>)] {
    if matches!(slot, NormalizedDirs::Pending) {
        let dirs = projects_graph
            .keys()
            .map(|id| {
                let normalized = match id.to_string_lossy() {
                    Cow::Borrowed(text) => glob::normalize(text),
                    Cow::Owned(text) => Cow::Owned(glob::normalize(&text).into_owned()),
                };
                (id, normalized)
            })
            .collect();
        *slot = NormalizedDirs::Cached(dirs);
    }
    match slot {
        NormalizedDirs::Cached(dirs) => dirs,
        NormalizedDirs::Pending | NormalizedDirs::Uncached => {
            unreachable!("ensure_cached_dirs only handles Pending/Cached")
        }
    }
}

fn match_projects_by_path<'graph, Pkg>(
    projects_graph: &'graph ProjectGraph<Pkg>,
    path_starts_with: &Path,
    use_glob_dir_filtering: bool,
    glob_cache: &mut GlobDirCache<'graph>,
) -> Vec<Cow<'graph, Path>> {
    if use_glob_dir_filtering {
        glob_cache.match_projects(projects_graph, path_starts_with)
    } else {
        projects_graph
            .keys()
            .filter(|id| is_subdir(path_starts_with, id))
            .map(PathBuf::as_path)
            .map(Cow::Borrowed)
            .collect()
    }
}

/// Whether `child` is `parent` or inside it, matching the semantics of
/// the [`is-subdir`](https://github.com/zkochan/packages/tree/23511d9909/is-subdir) package.
fn is_subdir(parent: &Path, child: &Path) -> bool {
    pathdiff::diff_paths(child, parent)
        .is_some_and(|relative| {
            !matches!(relative.components().next(), Some(Component::ParentDir | Component::CurDir))
        })
}

#[cfg(test)]
mod tests;

mod subgraph;
mod with_prod_graph;
use subgraph::{
    WalkState,
    reverse_graph,
};
