//! Turns `--filter` / `--filter-prod` selector strings into the set of
//! workspace projects they select. The pieces are:
//!
//! - [`parse_project_selector()`] parses one selector string into a
//!   [`ProjectSelector`] (name glob, directory, `...`-dependents /
//!   dependencies, `^` exclude-self, `!` exclude, `[<since>]` diff).
//! - [`filter_workspace_projects`] resolves selectors against a
//!   pre-built [`ProjectGraph`].
//! - [`filter_projects`] / [`filter_projects_by_selector_objects`] build
//!   the graph (via `pnpm-workspace-projects-graph`) and run the
//!   filter, handling the `--filter-prod` production-only graph.
//!
//! A `[<since>]` changed-packages selector selects the projects whose
//! files changed since the merge base of `HEAD` and the given git ref
//! (`git diff --name-only`), including uncommitted changes,
//! honoring `testPattern` / `changedFilesIgnorePattern`. Without a merge
//! base (a shallow clone, unrelated histories, or an invalid ref), it
//! diffs against the ref itself.

pub(crate) use pnpm_process as process;

pub use dependency_selector::{
    DependencyGroupSelector,
    DependencySelector,
    InvalidDependencySelector,
    SplitSelector,
    split_dependency_selector,
};
pub use filter::{
    FilterError,
    FilterProjectsOptions,
    FilterWorkspaceProjectsOptions,
    FilteredGraphProjects,
    FilteredProjects,
    WorkspaceFilter,
    filter_projects,
    filter_projects_by_selector_objects,
    filter_workspace_projects,
    filter_workspace_projects_with_prod_graph,
};
pub use get_changed_projects::{
    ChangedProjects,
    GetChangedProjectsOptions,
    ProjectDependencies,
    get_changed_projects,
};
pub use parse_project_selector::{
    ProjectSelector,
    parse_project_selector,
    rebase_project_selector,
};
pub use pnpm_workspace_projects_graph::{
    BaseProject,
    ProjectGraph,
    ProjectGraphNode,
};

mod dependency_selector;
mod filter;
mod get_changed_projects;
mod glob;
mod parse_project_selector;
mod path_util;
