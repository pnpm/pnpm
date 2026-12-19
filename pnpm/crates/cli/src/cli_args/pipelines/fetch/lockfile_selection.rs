//! Select shared-lockfile importers for a filtered `pnpm fetch`.
//!
//! Builds the workspace dependency graph from `pnpm-lock.yaml`'s `importers`
//! entries and their `link:` / local-directory edges, so path and graph
//! selectors (`./packages/a`, `{packages/a}...`, `--filter-prod`) work even
//! when project `package.json` manifests are absent from disk. Any importer
//! manifest present on disk is still loaded for hooks and metadata; full
//! workspace discovery runs only when a selector matches by package name,
//! filters direct dependencies, or evaluates a diff with overrides.

mod graph;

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
use graph::{
    LockfileGraphOptions,
    LockfileGraphs,
    build_lockfile_projects_and_graphs,
    resolve_importer_root_dir,
};
use indexmap::IndexMap;
use pnpm_config::Config;
use pnpm_fs::lexical_normalize;
use pnpm_lockfile::Lockfile;
use pnpm_package_manifest::PROJECT_MANIFEST_BASENAMES;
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
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

pub(super) fn all_importer_manifests_exist(
    lockfile: &Lockfile,
    config: &Config,
    prefix: &Path,
) -> bool {
    let lockfile_dir = config.lockfile_dir_for(prefix);
    let workspace_root = config.workspace_dir.as_deref().unwrap_or(lockfile_dir);
    lockfile.importers
        .keys()
        .all(|importer_id| {
            let Ok(dir) = resolve_importer_root_dir(importer_id, lockfile_dir, workspace_root)
            else {
                return false;
            };
            PROJECT_MANIFEST_BASENAMES
                .iter()
                .any(|basename| dir.join(basename).is_file())
        })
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
        workspace_root,
        discovered,
        LockfileGraphOptions {
            include_prod_graph: !config.filter_prod.is_empty(),
            include_specifiers: has_diff_selector,
        },
    )?;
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
    build_install_selection::<Rep>(
        graphs,
        filtered.selected_projects,
        workspace_root,
        manifest_path,
        (config, prefix),
    )
}

fn build_install_selection<Rep: Reporter>(
    graphs: LockfileGraphs,
    ordered_dirs: Vec<PathBuf>,
    workspace_root: &Path,
    manifest_path: &Path,
    (config, prefix): (&Config, &Path),
) -> miette::Result<InstallFamilySelection> {
    let selected_dirs: HashSet<PathBuf> = ordered_dirs.iter().cloned().collect();
    Rep::emit(&LogEvent::Scope(ScopeLog {
        level: LogLevel::Debug,
        selected: selected_dirs.len(),
        total: Some(graphs.all_graph.len()),
        workspace_prefix: Some(workspace_root.to_string_lossy().into_owned()),
    }));

    let mut target_dirs = selected_dirs.clone();
    let normalized_workspace_root = lexical_normalize(workspace_root);
    if !config.prune_direct_dependencies
        && graphs.all_graph.contains_key(&normalized_workspace_root)
    {
        target_dirs.insert(normalized_workspace_root);
    }
    let install =
        install_targets(&target_dirs, &graphs.projects, workspace_root, (config, prefix))?;
    let project_dependencies = ordered_dirs
        .iter()
        .map(|dir| (dir.clone(), Vec::new()))
        .collect::<IndexMap<_, _>>();
    Ok(InstallFamilySelection {
        workspace_root: workspace_root.to_path_buf(),
        projects: graphs.projects,
        project_dependencies,
        ordered_dirs,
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

#[cfg(test)]
mod tests;
