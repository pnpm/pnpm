use super::{
    OutdatedArgs,
    OutdatedOutcome,
    OutdatedPackage,
    OutdatedQuery,
    OutdatedRun,
    collect_importer_outdated_in_run,
    collect_outdated_for_importer_in_run,
    filters::OutdatedFilters,
    render::sort_workspace_outdated,
};
use crate::{
    cli_args::{
        ecosystem_deps::{
            collect_ecosystem_outdated,
            declared_ecosystem_dep_names,
            ecosystem_project_name,
            requires_ecosystem_lockfile,
            select_recursive_and_standalone_projects,
        },
        recursive::{
            discover_workspace_projects,
            load_project_current_lockfile,
        },
    },
    state::State,
};
use futures_util::future::join_all;
use miette::{
    IntoDiagnostic,
    WrapErr,
};
use pnpm_config::Config;
use pnpm_lockfile::Lockfile;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_reporter::Reporter;
use std::{
    borrow::Cow,
    collections::{
        HashMap,
        HashSet,
    },
    path::PathBuf,
    sync::Arc,
};

pub(super) struct OutdatedInWorkspace {
    pub(super) package: OutdatedPackage,
    pub(super) dependents: Vec<DependentProject>,
    /// How many selected projects declare the package in `package.json`,
    /// outdated or not. `None` for an entry with no such declaration, such
    /// as a GitHub Action, a Rust toolchain, a Cargo crate, or a Python
    /// package.
    pub(super) declaring_projects: Option<usize>,
}

#[derive(Clone)]
pub(super) struct DependentProject {
    pub(super) name: String,
    pub(super) location: PathBuf,
    /// [`Declaration::specifier`](super::query::Declaration::specifier) of the
    /// entry in this project.
    pub(super) declared_specifier: Option<String>,
}

/// The directory the manifest sits in, or its path when it has no parent.
pub(super) fn project_dir(manifest: &PackageManifest) -> &std::path::Path {
    manifest
        .path()
        .parent()
        .unwrap_or_else(|| manifest.path())
}

/// The wanted lockfile, or else the current lockfile that install records in
/// the install state directory, which also exists under `lockfile: false`.
pub(super) fn loaded_lockfile(state: &State) -> miette::Result<Option<Cow<'_, Lockfile>>> {
    if let Some(lockfile) = wanted_lockfile(state)? {
        return Ok(Some(Cow::Borrowed(lockfile)));
    }
    Lockfile::load_current_from_install_state_dir(&state.config.install_state_dir)
        .into_diagnostic()
        .map(|lockfile| lockfile.map(Cow::Owned))
}

/// Global groups share one [`Config`], so its install state directory is not
/// theirs to fall back to.
fn wanted_lockfile(state: &State) -> miette::Result<Option<&Lockfile>> {
    state.lockfile.get().wrap_err("load the lockfile")
}

pub(super) fn isolated_global_config(config: &Config) -> &'static Config {
    let mut isolated_config = config.clone();
    isolated_config.workspace_dir = None;
    isolated_config.shared_workspace_lockfile = false;
    isolated_config.configured_lockfile_dir = None;
    isolated_config.lockfile_dir = None;
    isolated_config.lockfile = true;
    Config::leak(isolated_config)
}

pub(super) fn global_states(
    global_pkg_dir: &std::path::Path,
    config: &'static Config,
) -> miette::Result<Vec<State>> {
    pnpm_global::scan_global_packages(global_pkg_dir)
        .map_err(|err| miette::miette!("failed to scan global packages: {err}"))?
        .into_iter()
        .map(|pkg| {
            State::init(pkg.install_dir.join("package.json"), config, false)
                .wrap_err("initialize global state")
        })
        .collect()
}

/// Every selected project's outdated dependencies, grouped by package.
pub(super) async fn workspace_outdated(
    inputs: &ProjectOutdatedInputs<'_>,
    project_inputs: &[(&PathBuf, &pnpm_workspace::Project, Option<Lockfile>)],
    standalone_dirs: &[PathBuf],
) -> miette::Result<Vec<OutdatedInWorkspace>> {
    let concurrency =
        usize::try_from(inputs.config.workspace_concurrency).unwrap_or(usize::MAX).max(1);
    let mut project_results = Vec::with_capacity(project_inputs.len());
    for batch in project_inputs.chunks(concurrency) {
        let queries = batch.iter().map(|project_input| outdated_for_project(inputs, project_input));
        project_results.extend(join_all(queries).await);
    }
    if !standalone_dirs.is_empty() {
        project_results.extend(
            collect_standalone_ecosystem_outdated(standalone_dirs, inputs.query, inputs.run).await?,
        );
    }
    group_workspace_outdated(project_results)
}

/// One project's outdated dependencies.
struct ProjectOutdated {
    outdated: Vec<OutdatedPackage>,
    dependent: DependentProject,
    /// [`ImporterOutdated::declared_package_names`](super::query::ImporterOutdated::declared_package_names)
    /// of the project.
    declared_package_names: HashSet<String>,
}

/// The number of projects that declare each package.
fn count_declaring_projects(projects: &[ProjectOutdated]) -> HashMap<String, usize> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for project in projects {
        for package_name in &project.declared_package_names {
            *counts.entry(package_name.clone()).or_default() += 1;
        }
    }
    counts
}

/// Only an entry with a `package.json` declaration has one to count.
fn declaring_projects(package: &OutdatedPackage, counts: &HashMap<String, usize>) -> Option<usize> {
    let declaration = package.metadata.declaration.as_ref()?;
    counts.get(&declaration.package_name).copied()
}

pub(super) fn no_lockfile_error(dir: &std::path::Path) -> miette::Report {
    let dir = dir.display();
    miette::miette!(
        code = "ERR_PNPM_OUTDATED_NO_LOCKFILE",
        r#"No lockfile in directory "{dir}". Run `pnpm install` to generate one."#,
    )
}

/// The inputs every project's outdated query shares.
pub(super) async fn recursive_workspace_outdated(
    state: &State,
    selection: &crate::cli_args::recursive::RecursiveSelection<'_>,
    standalone_dirs: &[PathBuf],
    query: &OutdatedQuery<'_>,
    raw_packages: Vec<String>,
) -> miette::Result<Vec<OutdatedInWorkspace>> {
    let config = state.config;
    let shared_lockfile = if config.shares_one_lockfile() { loaded_lockfile(state)? } else { None };
    let shared_lockfile = shared_lockfile.as_deref();
    let project_inputs = recursive_project_inputs(config, selection)?;
    let run = OutdatedRun::new(config, Arc::clone(&state.http_client), query)?
        .with_raw_packages(raw_packages);
    workspace_outdated(
        &ProjectOutdatedInputs {
            config,
            lockfile_root: state.lockfile_dir(),
            shared_lockfile,
            query,
            run: &run,
        },
        &project_inputs,
        standalone_dirs,
    )
    .await
}

async fn collect_standalone_ecosystem_outdated(
    dirs: &[PathBuf],
    query: &OutdatedQuery<'_>,
    run: &OutdatedRun,
) -> miette::Result<Vec<miette::Result<ProjectOutdated>>> {
    let mut project_results = Vec::new();
    for dir in dirs {
        let (name, outdated) = standalone_project_outdated(dir, query, run).await?;
        if !outdated.is_empty() {
            project_results.push(Ok(ProjectOutdated {
                outdated,
                dependent: DependentProject {
                    name,
                    location: dir.clone(),
                    declared_specifier: None,
                },
                declared_package_names: HashSet::new(),
            }));
        }
    }
    Ok(project_results)
}

pub(crate) async fn standalone_project_outdated(
    dir: &std::path::Path,
    query: &OutdatedQuery<'_>,
    run: &OutdatedRun,
) -> miette::Result<(String, Vec<OutdatedPackage>)> {
    if requires_ecosystem_lockfile(dir, &run.config, query, &run.raw_packages)? {
        return Err(no_lockfile_error(dir));
    }
    let name = ecosystem_project_name(dir, &run.config)
        .unwrap_or_else(|| dir.to_string_lossy().into_owned());
    let outdated = collect_ecosystem_outdated(dir, &name, query, &run.raw_packages, run).await?;
    Ok((name, outdated))
}

pub(super) struct ProjectOutdatedInputs<'a> {
    pub(super) config: &'a Config,
    pub(super) lockfile_root: &'a std::path::Path,
    pub(super) shared_lockfile: Option<&'a Lockfile>,
    pub(super) query: &'a OutdatedQuery<'a>,
    pub(super) run: &'a OutdatedRun,
}

async fn outdated_for_project(
    inputs: &ProjectOutdatedInputs<'_>,
    (project_dir, project, project_lockfile): &(
        &PathBuf,
        &pnpm_workspace::Project,
        Option<Lockfile>,
    ),
) -> miette::Result<ProjectOutdated> {
    let shares_one_lockfile = inputs.config.shares_one_lockfile();
    let (lockfile, importer_id) = if shares_one_lockfile {
        (
            inputs.shared_lockfile,
            pnpm_workspace::importer_id_from_root_dir(inputs.lockfile_root, project_dir),
        )
    } else {
        (project_lockfile.as_ref(), Lockfile::ROOT_IMPORTER_KEY.to_string())
    };
    ensure_project_lockfiles(inputs, project_dir)?;
    let importer = collect_importer_outdated_in_run(
        &project.manifest,
        lockfile,
        &importer_id,
        inputs.query,
        inputs.run,
    )
    .await?;
    let dependent = DependentProject {
        name: project.manifest
            .value()
            .get("name")
            .and_then(|name| name.as_str())
            .map(str::to_owned)
            .or_else(|| ecosystem_project_name(project_dir, inputs.config))
            .unwrap_or_else(|| project_dir.to_string_lossy().into_owned()),
        location: (*project_dir).clone(),
        declared_specifier: None,
    };
    Ok(ProjectOutdated {
        outdated: importer.outdated,
        dependent,
        declared_package_names: importer.declared_package_names,
    })
}

fn ensure_project_lockfiles(
    inputs: &ProjectOutdatedInputs<'_>,
    project_dir: &std::path::Path,
) -> miette::Result<()> {
    let raw_packages = &inputs.run.raw_packages;
    if requires_ecosystem_lockfile(project_dir, inputs.config, inputs.query, raw_packages)? {
        return Err(no_lockfile_error(project_dir));
    }
    Ok(())
}

pub(super) fn recursive_project_inputs<'a>(
    config: &Config,
    selection: &'a crate::cli_args::recursive::RecursiveSelection<'a>,
) -> miette::Result<Vec<(&'a PathBuf, &'a pnpm_workspace::Project, Option<Lockfile>)>> {
    let mut project_inputs = Vec::new();
    let all_groups = [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional];
    for (project_dir, node) in &selection.selected {
        let project = node.package.project;
        let has_any_dependency = project.manifest
            .dependencies(all_groups)
            .next()
            .is_some()
            || !crate::cli_args::engine_deps::declared_engine_deps(
                &project.manifest,
                config,
                &all_groups,
            )
            .is_empty()
            || !declared_ecosystem_dep_names(project_dir, config, &all_groups)?.is_empty();
        if !has_any_dependency {
            continue;
        }
        let project_lockfile = if config.shares_one_lockfile() {
            None
        } else {
            match Lockfile::load_wanted_from_dir(project_dir).into_diagnostic()? {
                Some(lockfile) => Some(lockfile),
                None => load_project_current_lockfile(config, project).into_diagnostic()?,
            }
        };
        project_inputs.push((project_dir, project, project_lockfile));
    }
    Ok(project_inputs)
}

fn group_workspace_outdated(
    project_results: Vec<miette::Result<ProjectOutdated>>,
) -> miette::Result<Vec<OutdatedInWorkspace>> {
    let projects = project_results.into_iter().collect::<miette::Result<Vec<_>>>()?;
    let declaring_project_counts = count_declaring_projects(&projects);
    let mut outdated: Vec<OutdatedInWorkspace> = Vec::new();
    let mut outdated_indexes: HashMap<String, usize> = HashMap::new();
    for ProjectOutdated {
        outdated: project_outdated,
        dependent,
        ..
    } in projects
    {
        for package in project_outdated {
            let dependency_type: &'static str = package.belongs_to.into();
            let key = format!(
                "{}\0{}\0{}\0{}",
                package.package_name,
                package.current_str(),
                package.target_str(),
                dependency_type,
            );
            let dependent = DependentProject {
                declared_specifier: package.metadata.declaration
                    .as_ref()
                    .map(|declaration| declaration.specifier.clone()),
                ..dependent.clone()
            };
            if let Some(&index) = outdated_indexes.get(&key) {
                outdated[index].dependents.push(dependent);
            } else {
                outdated_indexes.insert(key, outdated.len());
                let declaring_projects = declaring_projects(&package, &declaring_project_counts);
                outdated.push(OutdatedInWorkspace {
                    package,
                    dependents: vec![dependent],
                    declaring_projects,
                });
            }
        }
    }
    Ok(outdated)
}

impl OutdatedArgs {
    pub(super) async fn run_recursive<Reporter: self::Reporter>(
        self,
        state: State,
    ) -> miette::Result<OutdatedOutcome> {
        let config = state.config;
        let workspace_root = config.workspace_dir
            .clone()
            .unwrap_or_else(|| state.lockfile_dir().to_path_buf());
        let (projects, _) = discover_workspace_projects(&workspace_root, config)?;
        let (selection, standalone_dirs) = select_recursive_and_standalone_projects(
            &workspace_root,
            project_dir(&state.manifest),
            &projects,
            config,
        )
        .await?;
        let package_patterns = self.package_patterns();
        let filters = OutdatedFilters::validated_with_standalone(
            &self,
            config,
            &package_patterns,
            selection.selected.values().map(|node| &node.package.project.manifest),
            &standalone_dirs,
            true,
        )?;
        let mut outdated = if self.selects_github_actions_only(&package_patterns) {
            Vec::new()
        } else {
            recursive_workspace_outdated(
                &state,
                &selection,
                &standalone_dirs,
                &filters.query(self.target_version()),
                package_patterns,
            )
            .await?
        };
        outdated.extend(
            self.workspace_outdated_actions::<Reporter>(config, &workspace_root, &filters.include)
                .await?,
        );

        sort_workspace_outdated(&mut outdated);
        self.write_recursive_rendered(config, &outdated).await?;

        Ok(if outdated.is_empty() { OutdatedOutcome::UpToDate } else { OutdatedOutcome::Outdated })
    }

    async fn workspace_outdated_actions<Reporter: self::Reporter>(
        &self,
        config: &Config,
        workspace_root: &std::path::Path,
        include: &[DependencyGroup],
    ) -> miette::Result<Vec<OutdatedInWorkspace>> {
        let action_matcher = crate::github_actions::action_matcher(&self.packages, config);
        Ok(self
            .outdated_actions::<Reporter>(config, workspace_root, include, action_matcher.as_ref())
            .await?
            .into_iter()
            .map(|action| OutdatedInWorkspace {
                package: OutdatedPackage::from(action),
                dependents: vec![DependentProject {
                    name: ".github".to_string(),
                    location: workspace_root.to_path_buf(),
                    declared_specifier: None,
                }],
                declaring_projects: None,
            })
            .collect())
    }

    pub async fn run_global(self, config: &'static Config) -> miette::Result<OutdatedOutcome> {
        let global_pkg_dir = config.global_pkg_dir
            .clone()
            .ok_or_else(|| {
                miette::miette!(
                    code = "ERR_PNPM_NO_GLOBAL_BIN_DIR",
                    "Unable to find the global packages directory"
                )
            })?;
        let config = isolated_global_config(config);
        let package_patterns = self.package_patterns();
        let states = global_states(&global_pkg_dir, config)?;
        let filters = OutdatedFilters::validated(
            &self,
            config,
            &package_patterns,
            states.iter().map(|state| &state.manifest),
            false,
        )?;
        let query = filters.query(self.target_version());
        let mut outdated = Vec::new();
        if !self.selects_github_actions_only(&package_patterns) {
            for state in states {
                let run = OutdatedRun::new(config, Arc::clone(&state.http_client), &query)?
                    .with_raw_packages(package_patterns.clone());
                outdated.extend(
                    collect_outdated_for_importer_in_run(
                        &state.manifest,
                        wanted_lockfile(&state)?,
                        Lockfile::ROOT_IMPORTER_KEY,
                        &query,
                        &run,
                    )
                    .await?,
                );
            }
        }

        self.report_outdated(config, &mut outdated).await
    }
}
