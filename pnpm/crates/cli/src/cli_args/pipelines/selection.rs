//! Which workspace projects an install-family command acts on: the
//! `--filter` / `-r` selection, and how it is dispatched.

use super::{
    DedicatedProjects,
    InstallFamilyPlan,
    InstallFamilySelection,
    InstallFamilyTargets,
    configuration,
    nested_workspace_manifests::report_nested_workspace_manifests,
    precomputed_workspace_cycles,
    project_dependencies,
    sequence_project_dependencies,
};
use crate::{
    cli_args::{
        ecosystem_deps::{
            select_standalone_ecosystem_dirs,
            standalone::StandaloneEcosystemSelection,
        },
        recursive::{
            AutoExcludeRoot,
            NarrowedInstall,
            RecursiveSelection,
            UnmatchedFilters,
            direct_dependency_filter,
            discover_workspace_projects,
            select_recursive_projects_deferring_no_match,
        },
    },
    state::{
        ProjectHost,
        host_requirements,
    },
};
use indexmap::IndexMap;
use pnpm_config::Config;
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    Reporter,
    ScopeLog,
};
use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// Whether a recursive selection leaves the workspace root out, resolved
/// into an [`AutoExcludeRoot`] once the workspace patterns are read.
#[derive(Clone, Copy)]
pub(super) enum RootExclusion {
    /// [`AutoExcludeRoot::Enabled`].
    Auto,
    /// [`AutoExcludeRoot::Disabled`].
    Never,
}

/// A dispatched install-family selection: how to run it, what the other
/// ecosystems narrow themselves by, and whether the selectors matched no
/// npm project at all.
pub(crate) struct InstallFamily {
    pub(crate) plan: InstallFamilyPlan,
    pub(crate) scope: Option<WorkspaceScope>,
    pub(crate) unmatched: Option<UnmatchedFilters>,
}

impl InstallFamily {
    pub(super) async fn standalone_dirs(
        &mut self,
        config: &Config,
        prefix: &Path,
    ) -> miette::Result<Vec<PathBuf>> {
        let standalone = if let Some(scope) = &self.scope {
            select_standalone_ecosystem_dirs(
                config.workspace_dir.as_deref().unwrap_or(prefix),
                prefix,
                &scope.projects,
                &scope.selected,
                config,
            )
            .await?
        } else {
            StandaloneEcosystemSelection::default()
        };
        standalone.resolve(self.unmatched.take())
    }
}

/// What a `--filter` selection resolved to among the npm workspace
/// projects.
///
/// The other ecosystems narrow themselves by it: a project of theirs that
/// shares a directory with one of `projects` is installed exactly when that
/// project is selected, which is the only identity the workspace knows that
/// directory by. One in a directory of its own is selected by its own name
/// and path instead.
#[derive(Clone)]
pub(crate) struct WorkspaceScope {
    pub(crate) projects: Arc<HashSet<PathBuf>>,
    pub(crate) selected: Arc<HashSet<PathBuf>>,
    /// The `{<workspace-root>}` selector pnpm appends to the run's own,
    /// which decides the workspace root for them the way it decides it for
    /// npm: a recursive `add` leaves it out, an install keeps it.
    pub(crate) root_selector: Option<String>,
}

pub(super) fn select_install_family_plan<Reporter: self::Reporter>(
    cfg: &Config,
    prefix: &Path,
    manifest_path: &Path,
    recursive_sort: bool,
    root_exclusion: RootExclusion,
) -> miette::Result<InstallFamilyPlan> {
    let family = select_install_family::<Reporter>(
        cfg,
        prefix,
        manifest_path,
        recursive_sort,
        root_exclusion,
        false,
    )?;
    match family.unmatched {
        Some(unmatched) => Err(unmatched.report()),
        None => Ok(family.plan),
    }
}

/// [`select_install_family_plan`], with the workspace scope the other
/// ecosystems narrow themselves by and an empty `--filter` selection left
/// for the caller to resolve.
pub(super) fn select_install_family<Reporter: self::Reporter>(
    cfg: &Config,
    prefix: &Path,
    manifest_path: &Path,
    recursive_sort: bool,
    root_exclusion: RootExclusion,
    precompute_workspace_cycles: bool,
) -> miette::Result<InstallFamily> {
    let Some(narrowed) = select_workspace_projects_with_cycles(
        cfg,
        prefix,
        manifest_path,
        recursive_sort,
        root_exclusion,
        precompute_workspace_cycles,
    )?
    else {
        check_single_project_workspace::<Reporter>(cfg)?;
        return Ok(InstallFamily { plan: InstallFamilyPlan::Single, scope: None, unmatched: None });
    };
    let NarrowedWorkspace { selection, unmatched, root_selector } = narrowed;
    check_project_requirements::<Reporter>(cfg, &selection.workspace_root, &selection.projects)?;
    let scope = workspace_scope(cfg, &selection, root_selector);
    // Report what the `--filter` / `-r` selection resolved to, so the user
    // can confirm it before the install acts on it. Emitted once here for
    // every plan shape below, a `PerProject` plan installs each selected
    // project separately, and those child installs must not each report
    // the workspace again. The unnarrowed install reports its own scope
    // from inside the installer, where the workspace walk it already does
    // supplies the count.
    Reporter::emit(&LogEvent::Scope(ScopeLog {
        level: LogLevel::Debug,
        selected: selection.selected_dirs.len(),
        total: Some(selection.projects.len()),
        workspace_prefix: Some(selection.workspace_root.to_string_lossy().into_owned()),
    }));
    report_nested_workspace_manifests::<Reporter>(
        &selection.workspace_root,
        selection.selected_dirs.iter().map(PathBuf::as_path),
    );
    let plan = if cfg.shares_one_lockfile() {
        InstallFamilyPlan::Shared(Box::new(selection))
    } else if let Some(selector) = cfg.dependency_selector() {
        miette::bail!(
            code = "ERR_PNPM_DEPENDENCY_SELECTOR_CONFLICT",
            r#"The "{selector}" selector cannot be combined with sharedWorkspaceLockfile: false"#,
        );
    } else {
        InstallFamilyPlan::PerProject(Box::new(DedicatedProjects::new(cfg, selection)))
    };
    Ok(InstallFamily { plan, scope, unmatched })
}

/// The scope the other ecosystems narrow themselves by. Only an install
/// another ecosystem takes part in reads it. The npm install reads the
/// selection itself, so it pays nothing for this.
fn workspace_scope(
    cfg: &Config,
    selection: &InstallFamilySelection,
    root_selector: Option<String>,
) -> Option<WorkspaceScope> {
    crate::ecosystem_install::is_enabled(cfg)
        .then(|| WorkspaceScope {
            projects: Arc::new(
                selection.projects
                    .iter()
                    .map(|project| project.root_dir.clone())
                    .collect(),
            ),
            selected: Arc::clone(&selection.selected_dirs),
            root_selector,
        })
}

/// Check what every workspace project, selected or not, requires of the
/// host, per [`ProjectHost`].
pub(super) fn check_project_requirements<Reporter: self::Reporter>(
    cfg: &Config,
    workspace_root: &Path,
    projects: &[pnpm_workspace::Project],
) -> miette::Result<()> {
    let host = ProjectHost::new(cfg, workspace_root);
    for warning in host.check_projects(&host_requirements(
        projects,
        cfg.runtime_on_fail.map(pnpm_config::RuntimeOnFail::as_str),
    ))? {
        Reporter::emit(&warning);
    }
    Ok(())
}

/// A command that acts on one project of a workspace checks every project
/// of it too, as one that acts on the whole workspace does.
fn check_single_project_workspace<Reporter: self::Reporter>(cfg: &Config) -> miette::Result<()> {
    let Some(workspace_root) = cfg.workspace_dir.as_deref() else {
        return Ok(());
    };
    let (projects, _) = discover_workspace_projects(workspace_root, cfg)?;
    check_project_requirements::<Reporter>(cfg, workspace_root, &projects)
}

pub(crate) fn select_workspace_projects(
    cfg: &Config,
    prefix: &Path,
    manifest_path: &Path,
    recursive_sort: bool,
) -> miette::Result<Option<InstallFamilySelection>> {
    let selected = select_workspace_projects_with_cycles(
        cfg,
        prefix,
        manifest_path,
        recursive_sort,
        RootExclusion::Never,
        false,
    )?;
    match selected {
        Some(NarrowedWorkspace { unmatched: Some(unmatched), .. }) => Err(unmatched.report()),
        Some(NarrowedWorkspace { selection, .. }) => Ok(Some(selection)),
        None => Ok(None),
    }
}

/// [`select_workspace_projects`], optionally running the install's
/// workspace-cycle search over the selection graph while it is still in
/// hand. Callers pass `true` only for a run that is certain to reach
/// the cycle check, the "Already up to date" fast path returns before
/// it, and a search it never reads would tax exactly that path.
fn select_workspace_projects_with_cycles(
    cfg: &Config,
    prefix: &Path,
    manifest_path: &Path,
    recursive_sort: bool,
    root_exclusion: RootExclusion,
    precompute_workspace_cycles: bool,
) -> miette::Result<Option<NarrowedWorkspace>> {
    if !cfg.recursive {
        return Ok(None);
    }

    let workspace_root = cfg.workspace_dir.clone().unwrap_or_else(|| prefix.to_path_buf());
    let (mut projects, workspace_patterns) = discover_workspace_projects(&workspace_root, cfg)?;
    pnpm_package_manager::apply_runtime_on_fail_to_projects(cfg, &mut projects);
    let resolved = resolve_selection(
        &projects,
        cfg,
        prefix,
        match root_exclusion {
            RootExclusion::Auto => {
                AutoExcludeRoot::Enabled { workspace_patterns: workspace_patterns.as_deref() }
            }
            RootExclusion::Never => AutoExcludeRoot::Disabled,
        },
        (recursive_sort, precompute_workspace_cycles),
    )?;

    let active_dir = manifest_path.parent().expect("manifest path always has a parent dir");
    let active_manifest_is_standin =
        configuration::active_manifest_is_standin(active_dir, &projects)?;
    let install =
        install_targets(&resolved.selected_dirs, &projects, &workspace_root, (cfg, prefix))?;

    Ok(Some(NarrowedWorkspace {
        selection: InstallFamilySelection {
            workspace_root,
            projects,
            project_dependencies: resolved.project_dependencies,
            ordered_dirs: resolved.ordered_dirs,
            selected_dirs: resolved.selected_dirs,
            install,
            active_manifest_is_standin,
            workspace_cycles: resolved.workspace_cycles,
        },
        unmatched: resolved.unmatched,
        root_selector: resolved.root_selector,
    }))
}

/// A workspace a `--filter` / `-r` selection narrowed.
struct NarrowedWorkspace {
    selection: InstallFamilySelection,
    unmatched: Option<UnmatchedFilters>,
    root_selector: Option<String>,
}

struct ResolvedSelection {
    project_dependencies: IndexMap<PathBuf, Vec<PathBuf>>,
    ordered_dirs: Vec<PathBuf>,
    selected_dirs: Arc<HashSet<PathBuf>>,
    workspace_cycles: Option<Vec<Vec<PathBuf>>>,
    unmatched: Option<UnmatchedFilters>,
    root_selector: Option<String>,
}

fn resolve_selection(
    projects: &[pnpm_workspace::Project],
    cfg: &Config,
    prefix: &Path,
    auto_exclude_root: AutoExcludeRoot<'_>,
    (recursive_sort, precompute_workspace_cycles): (bool, bool),
) -> miette::Result<ResolvedSelection> {
    let root_selector = auto_exclude_root.root_selector(cfg, prefix);
    let (selection, unmatched) =
        select_recursive_projects_deferring_no_match(projects, cfg, prefix, auto_exclude_root)?;
    let workspace_cycles =
        precomputed_workspace_cycles(&selection, cfg, precompute_workspace_cycles);
    let project_dependencies = project_dependencies(&selection, recursive_sort);
    Ok(ResolvedSelection {
        ordered_dirs: sequence_project_dependencies(&project_dependencies),
        selected_dirs: selected_project_dirs(&selection),
        project_dependencies,
        workspace_cycles,
        unmatched,
        root_selector,
    })
}

fn selected_project_dirs(selection: &RecursiveSelection<'_>) -> Arc<HashSet<PathBuf>> {
    Arc::new(
        selection.selected
            .keys()
            .cloned()
            .collect(),
    )
}

/// The projects an install materializes, per [`install_dirs`], and the
/// direct dependencies of them it keeps.
pub(super) fn install_targets(
    selected_dirs: &HashSet<PathBuf>,
    projects: &[pnpm_workspace::Project],
    workspace_root: &Path,
    (cfg, prefix): (&Config, &Path),
) -> miette::Result<InstallFamilyTargets> {
    let dirs = install_dirs(selected_dirs, projects, workspace_root, cfg);
    let direct_dependency_filter = (!cfg.dependency_filters.is_empty())
        .then(|| {
            direct_dependency_filter(
                &NarrowedInstall { projects, install_dirs: &dirs },
                cfg,
                prefix,
            )
        })
        .transpose()?;
    Ok(InstallFamilyTargets { dirs: Arc::new(dirs), direct_dependency_filter })
}

/// The selected projects plus the workspace root project, when the
/// workspace root is a project and the install does not prune direct
/// dependencies on a filtered selection.
fn install_dirs(
    selected_dirs: &HashSet<PathBuf>,
    projects: &[pnpm_workspace::Project],
    workspace_root: &Path,
    cfg: &Config,
) -> HashSet<PathBuf> {
    let mut install_dirs = selected_dirs.clone();
    if (!cfg.prune_direct_dependencies
        || (cfg.filter.is_empty() && cfg.filter_prod.is_empty()))
        && let normalized_workspace_root = pnpm_fs::lexical_normalize(workspace_root)
        && let Some(workspace_root_project) = projects
            .iter()
            .find(|project| {
                pnpm_fs::lexical_normalize(&project.root_dir) == normalized_workspace_root
            })
    {
        install_dirs.insert(workspace_root_project.root_dir.clone());
    }
    install_dirs
}
