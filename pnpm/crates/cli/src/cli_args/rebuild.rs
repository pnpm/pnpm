use crate::{
    cli_args::pipelines::{
        InstallFamilySelection,
        installed_project_config,
        project_names,
        select_workspace_projects,
    },
    state::State,
};
use clap::Args;
use miette::{
    Context,
    IntoDiagnostic,
};
use pnpm_config::Config;
use pnpm_lockfile::PackageKey;
use pnpm_modules_yaml::{
    Host,
    read_modules_layout,
    read_modules_manifest,
};
use pnpm_package_manager::{
    ProjectMutation,
    RebuildOptions,
    allow_build_key_from_ignored_build,
};
use pnpm_package_manifest::{
    DependencyGroup,
    project_manifest_path,
};
use pnpm_reporter::Reporter;
use pnpm_workspace_task_scheduler::{
    ScheduleGraphAsyncOptions,
    TaskCompletion,
    schedule_graph_async,
};
use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
    sync::Mutex,
};

/// `pnpm rebuild`: re-run the lifecycle scripts of installed
/// dependencies.
#[derive(Debug, Clone, Args)]
pub struct RebuildArgs {
    /// Rebuild only the named packages. With no names, every dependency
    /// that requires a build is rebuilt.
    pub packages: Vec<String>,

    /// Rebuild packages that were not built during installation, such as
    /// under `--ignore-scripts`.
    #[clap(long, overrides_with = "no_pending")]
    pub pending: bool,

    /// Rebuild all matching packages, including those without pending builds.
    #[clap(long = "no-pending", hide = true, overrides_with = "pending")]
    pub no_pending: bool,
}

impl RebuildArgs {
    pub(crate) async fn run<Reporter: self::Reporter + 'static>(
        self,
        state: State,
        workspace_selection: Option<InstallFamilySelection>,
    ) -> miette::Result<()> {
        let selection = resolve_selection(&self.packages, self.pending, &state)?;
        run_rebuild::<Reporter>(&state, selection, workspace_selection).await
    }

    pub async fn run_from_cli<Reporter: self::Reporter + 'static>(
        self,
        cfg: &'static Config,
        prefix: PathBuf,
        manifest_path: PathBuf,
        recursive_sort: bool,
        no_bail: bool,
    ) -> miette::Result<()> {
        let workspace_selection =
            select_workspace_projects(cfg, &prefix, &manifest_path, recursive_sort)?;
        if workspace_selection
            .as_ref()
            .is_some_and(|selection| selection.selected_dirs.is_empty())
        {
            return Ok(());
        }
        if !cfg.shares_one_lockfile()
            && let Some(workspace_selection) = workspace_selection
        {
            return self.run_per_project::<Reporter>(cfg, workspace_selection, no_bail).await;
        }

        let cfg = installed_project_config(cfg, &manifest_path);
        let state = State::init(manifest_path, cfg, true).wrap_err("initialize the rebuild state")?;
        Box::pin(self.run::<Reporter>(state, workspace_selection)).await
    }

    async fn rebuild_project<Reporter: self::Reporter + 'static>(
        self,
        project_config: Config,
        project_dir: &Path,
    ) -> miette::Result<()> {
        let project_config = Config::leak(project_config);
        let state = State::init(project_dir.join("package.json"), project_config, true)
            .wrap_err_with(|| {
                format!("initialize the rebuild state for {}", project_dir.display())
            })?;
        Box::pin(self.run::<Reporter>(state, None)).await
    }

    /// One rebuild per selected project, each against its own lockfile.
    async fn run_per_project<Reporter: self::Reporter + 'static>(
        self,
        cfg: &'static Config,
        workspace_selection: InstallFamilySelection,
        no_bail: bool,
    ) -> miette::Result<()> {
        let base_config = cfg.clone();
        let names = project_names(cfg, &workspace_selection.projects);
        let concurrency = usize::try_from(cfg.workspace_concurrency).unwrap_or(usize::MAX).max(1);
        let first_error: Mutex<Option<miette::Report>> = Mutex::new(None);
        let run_node = |project_dir: PathBuf| {
            let args = self.clone();
            let mut project_config = base_config.clone();
            project_config.anchor_dedicated_project(
                &project_dir,
                names.get(&project_dir).map(String::as_str),
            );
            let first_error = &first_error;
            async move {
                let result = args.rebuild_project::<Reporter>(project_config, &project_dir).await;
                match result {
                    Ok(()) => TaskCompletion::Passed,
                    Err(error) => {
                        first_error
                            .lock()
                            .expect("rebuild error lock is not poisoned")
                            .get_or_insert(error);
                        TaskCompletion::Failed
                    }
                }
            }
        };
        let on_node_skipped: fn(&PathBuf) = |_| {};
        schedule_graph_async(
            &workspace_selection.project_dependencies,
            &ScheduleGraphAsyncOptions::new(concurrency, !no_bail, &run_node, &on_node_skipped)
                .continue_on_failure(no_bail),
        )
        .await;
        if let Some(error) = first_error.into_inner().expect("rebuild error lock is not poisoned") {
            return Err(error);
        }
        Ok(())
    }
}

/// What a `pnpm rebuild` invocation was asked to rebuild.
#[derive(Debug, Default)]
pub(crate) struct RebuildSelection {
    /// Allow-build keys of the dependencies to rebuild, or `None` for
    /// every build-needing package.
    pub(crate) names: Option<Vec<String>>,
    /// Exact snapshot keys, overriding the name selection for `edit`.
    pub(crate) snapshots: Option<Vec<PackageKey>>,
    /// [`RebuildOptions::pending_projects`]; only `--pending` populates it.
    pub(crate) projects: Vec<String>,
}

/// Resolve the rebuild's selection. Explicit `packages` win; otherwise
/// `--pending` selects what `.modules.yaml` recorded as not-yet-built;
/// otherwise every build-needing package.
///
/// A `pendingBuilds` record is a dep path for a dependency and an
/// importer id for a project, and both are plain strings on disk. They
/// are told apart by [`pending_entry_is_project`], asking the string's
/// shape instead would misread a workspace directory named `foo@1.0.0`
/// as a dependency and then drop its debt without running anything.
fn resolve_selection(
    packages: &[String],
    pending: bool,
    state: &State,
) -> miette::Result<RebuildSelection> {
    let config = state.config;
    if !packages.is_empty() {
        return Ok(RebuildSelection {
            snapshots: None,
            names: Some(packages.to_vec()),
            projects: Vec::new(),
        });
    }
    if !pending {
        return Ok(RebuildSelection::default());
    }
    let Some(modules) = read_modules_manifest::<Host>(&config.modules_dir).into_diagnostic()?
    else {
        return Ok(RebuildSelection {
            snapshots: None,
            names: Some(Vec::new()),
            projects: Vec::new(),
        });
    };
    let lockfile_dir = config.modules_dir_anchor().unwrap_or(&config.modules_dir);
    let active_importer_id = state.active_importer_id();
    let (projects, dep_paths): (Vec<&String>, Vec<&String>) = modules
        .pending_builds
        .iter()
        .partition(|entry| pending_entry_is_project(lockfile_dir, &active_importer_id, entry));
    Ok(RebuildSelection {
        snapshots: None,
        names: Some(
            dep_paths
                .into_iter()
                .map(|dep_path| allow_build_key_from_ignored_build(dep_path))
                .collect(),
        ),
        projects: projects.into_iter().cloned().collect(),
    })
}

/// Whether a `pendingBuilds` entry is an importer id: the active project,
/// whose manifest may still be the in-memory scaffold of a project that
/// has none on disk, or a directory with a manifest.
///
/// An importer id is always a relative path; a dep path can be
/// absolute-looking (`/lodash@1.0.0`), and Rust's `Path::join` replaces
/// the base on an absolute component, so only a relative entry is
/// probed, an absolute one is a dependency by construction.
pub(crate) fn pending_entry_is_project(
    lockfile_dir: &Path,
    active_importer_id: &str,
    entry: &str,
) -> bool {
    !Path::new(entry).is_absolute()
        && (entry == active_importer_id
            || project_manifest_path(&lockfile_dir.join(entry)).is_file())
}

/// Drive a forced rebuild of the selected packages (or every build-needing
/// package when `selected_names` is `None`) through the frozen-install
/// pipeline. Shared by `pnpm rebuild` and the rebuild step of
/// `pnpm approve-builds`.
pub(crate) async fn run_rebuild<Reporter: self::Reporter + 'static>(
    state: &State,
    selection: RebuildSelection,
    workspace_selection: Option<InstallFamilySelection>,
) -> miette::Result<()> {
    let lockfile_path = state.lockfile_path();
    let rebuild = RebuildOptions {
        selected_names: selection.names
            .map(std::iter::IntoIterator::into_iter)
            .map(std::iter::Iterator::collect::<HashSet<_>>),
        selected_snapshots: selection.snapshots
            .map(std::iter::IntoIterator::into_iter)
            .map(std::iter::Iterator::collect),
        pending_projects: selection.projects,
        check_lockfile_patches_only: false,
        skip_if_has_side_effects_cache: false,
    };

    let dependency_groups = rebuild_dependency_groups(state.config)?;
    let mut install = state.install(dependency_groups);
    install.lockfile_policy.frozen = true;
    install.execution.mutation = ProjectMutation::NoInstall;
    install.context.lockfile_path = Some(&lockfile_path);
    match workspace_selection.as_ref() {
        Some(selection) => {
            install.run_selected_rebuild::<Reporter>(
                pnpm_package_manager::WorkspaceInstallSelection {
                    install: pnpm_package_manager::InstallTargets {
                        dirs: selection.selected_dirs.as_ref(),
                        direct_dependency_filter: None,
                    },
                    workspace_cycles: pnpm_package_manager::PrecomputedWorkspaceCycles::Unknown,
                    ..super::install::workspace_install_selection(selection)
                },
                rebuild,
            )
            .await
        }
        None => install.run_rebuild::<Reporter>(rebuild).await,
    }
    .wrap_err("rebuilding dependencies")?;

    Ok(())
}

/// The dependency groups the current `node_modules` was materialized with,
/// read from `.modules.yaml`'s `included`. A rebuild must keep the
/// installed set unchanged, so it reuses exactly these groups rather than
/// widening to all of them; otherwise a `--prod` / `--no-optional`
/// install would have its excluded dev/optional dependencies fetched and
/// their lifecycle scripts run. Falls back to every group when there is no
/// `.modules.yaml`, or when it records no included groups (a legacy
/// manifest written before `included` existed, or a corrupt one); neither
/// is a recorded "include nothing" intent to preserve.
fn rebuild_dependency_groups(config: &Config) -> miette::Result<Vec<DependencyGroup>> {
    const ALL: [DependencyGroup; 3] =
        [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional];
    let Some(modules) = read_modules_layout::<Host>(&config.modules_dir).into_diagnostic()? else {
        return Ok(ALL.to_vec());
    };
    let included = modules.included;
    let mut groups = Vec::with_capacity(3);
    if included.dependencies {
        groups.push(DependencyGroup::Prod);
    }
    if included.dev_dependencies {
        groups.push(DependencyGroup::Dev);
    }
    if included.optional_dependencies {
        groups.push(DependencyGroup::Optional);
    }
    // An all-false `included` would otherwise narrow the rebuild to no
    // groups and persist that empty state into `.modules.yaml` and the
    // current lockfile, breaking later installs.
    Ok(if groups.is_empty() { ALL.to_vec() } else { groups })
}

#[cfg(test)]
mod tests;
