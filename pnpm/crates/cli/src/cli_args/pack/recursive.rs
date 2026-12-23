use super::PackArgs;
use crate::cli_args::{
    catalogs::configured_catalogs,
    recursive::{
        AutoExcludeRoot,
        check_workspace_requirements,
        discover_workspace_projects,
        filtered_projects_dependencies,
        select_recursive_projects,
    },
};
use pnpm_catalogs_types::Catalogs;
use pnpm_config::Config;
use pnpm_hooks::PnpmfileHooks;
use pnpm_pack::{
    PackError,
    PackOutputLocks,
    PackResultJson,
    WorkspacePackageManifest,
    canonicalize_pack_dir,
    format_pack_output,
    pack_output_parts,
};
use pnpm_reporter::Reporter;
use pnpm_workspace_task_scheduler::graph_sequencer;
use std::{
    collections::HashMap,
    path::{
        Path,
        PathBuf,
    },
    sync::{
        Arc,
        Mutex,
    },
};

/// The shared inputs of every project's pack in a recursive run, and the
/// results the packs report into.
pub(super) struct RecursivePack<'a, 'graph> {
    pub(super) config: &'a Config,
    pub(super) graph:
        &'a pnpm_workspace_projects_filter::ProjectGraph<pnpm_package_manager::GraphPkg<'graph>>,
    pub(super) catalogs: Catalogs,
    pub(super) before_packing_hooks: Vec<Arc<dyn PnpmfileHooks>>,
    pub(super) workspace_packages: Option<Arc<HashMap<String, WorkspacePackageManifest>>>,
    pub(super) output: PackOutput,
    pub(super) results: PackResults,
}

pub(crate) struct PackOutput {
    pub(super) base_dir: PathBuf,
    pub(super) out: Option<String>,
    pub(super) destination: Option<String>,
    pub(super) locks: Arc<PackOutputLocks>,
}

pub(crate) struct PackResults {
    /// Each project's position in dependency order, which the results are
    /// listed in.
    pub(super) order_index: HashMap<PathBuf, usize>,
    pub(super) packed: Mutex<Vec<(usize, PackResultJson)>>,
    pub(super) first_error: Mutex<Option<miette::Report>>,
}

fn dependency_order(
    project_dependencies: &indexmap::IndexMap<PathBuf, Vec<PathBuf>>,
) -> Vec<PathBuf> {
    graph_sequencer(
        &project_dependencies
            .iter()
            .map(|(project, dependencies)| (project.clone(), dependencies.clone()))
            .collect::<HashMap<_, _>>(),
        &project_dependencies
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
    )
    .order
}

/// Whether `--out` names one file for every project, with no `%s` / `%v`
/// placeholders telling them apart.
fn output_is_literal(out: Option<&str>) -> bool {
    out.filter(|out| !out.contains("%s"))
        .is_some_and(|out| !out.contains("%v"))
}

pub(super) fn order_index(dependency_order: Vec<PathBuf>) -> HashMap<PathBuf, usize> {
    dependency_order
        .into_iter()
        .enumerate()
        .map(|(index, project)| (project, index))
        .collect()
}

/// Order two projects that pack to the same output path against each
/// other, so the later one overwrites the earlier deterministically
/// rather than racing it.
fn serialize_shared_outputs(
    project_dependencies: &mut indexmap::IndexMap<PathBuf, Vec<PathBuf>>,
    graph: &pnpm_workspace_projects_filter::ProjectGraph<pnpm_package_manager::GraphPkg<'_>>,
    dependency_order: &[PathBuf],
    base_dir: &Path,
    out: Option<&str>,
    pack_destination: Option<&str>,
) {
    let planned = collect_planned_outputs(graph, dependency_order, base_dir, out, pack_destination);
    let mut tarball_counts = HashMap::<&str, usize>::new();
    for (_, _, tarball_name) in &planned {
        *tarball_counts.entry(tarball_name.as_str()).or_default() += 1;
    }
    let mut canonical_dirs = HashMap::<PathBuf, PathBuf>::new();
    let mut previous_by_output = HashMap::<PathBuf, PathBuf>::new();
    for (root, dest_dir, tarball_name) in &planned {
        if tarball_counts
            .get(tarball_name.as_str())
            .copied()
            .unwrap_or(0)
            < 2
        {
            continue;
        }
        let canonical_dir = canonical_dirs
            .entry(dest_dir.clone())
            .or_insert_with(|| canonicalize_pack_dir(dest_dir));
        let output = canonical_dir.join(tarball_name);
        if let Some(predecessor) = previous_by_output.insert(output, root.clone()) {
            let dependencies = project_dependencies
                .get_mut(root)
                .expect("ordered project exists in dependency graph");
            if !dependencies.contains(&predecessor) {
                dependencies.push(predecessor);
            }
        }
    }
}

fn collect_planned_outputs(
    graph: &pnpm_workspace_projects_filter::ProjectGraph<pnpm_package_manager::GraphPkg<'_>>,
    dependency_order: &[PathBuf],
    base_dir: &Path,
    out: Option<&str>,
    pack_destination: Option<&str>,
) -> Vec<(PathBuf, PathBuf, String)> {
    dependency_order
        .iter()
        .filter_map(|root| {
            let manifest = graph[root].package.project.manifest.value();
            let name = manifest
                .get("name")
                .and_then(serde_json::Value::as_str)
                .filter(|name| !name.is_empty())?;
            let version = manifest
                .get("version")
                .and_then(serde_json::Value::as_str)
                .filter(|version| !version.is_empty())?;
            let published_name =
                crate::cli_args::changelog::published_name(manifest).unwrap_or(name);
            let (dest_dir, tarball_name) =
                pack_output_parts(base_dir, out, pack_destination, published_name, version).ok()?;
            Some((root.clone(), dest_dir, tarball_name))
        })
        .collect()
}

/// Whether a project's tarball path can change while the run packs, so
/// two projects that would otherwise share an output must be ordered
/// against each other rather than checked up front. A `prepack` or
/// `prepare` script and a `publishConfig.directory` both rewrite the
/// manifest the output name comes from.
fn output_can_change_while_packing(
    config: &Config,
    graph: &pnpm_workspace_projects_filter::ProjectGraph<pnpm_package_manager::GraphPkg<'_>>,
    before_packing_hooks: &[Arc<dyn PnpmfileHooks>],
) -> bool {
    if !before_packing_hooks.is_empty() {
        return true;
    }
    let runs_pack_scripts = !config.ignore_scripts
        && graph
            .values()
            .any(|node| {
                let manifest = node.package.project.manifest.value();
                ["prepack", "prepare"]
                    .iter()
                    .any(|script| {
                        manifest
                            .pointer(&format!("/scripts/{script}"))
                            .and_then(serde_json::Value::as_str)
                            .is_some_and(|body| !body.is_empty())
                    })
            });
    runs_pack_scripts
        || graph
            .values()
            .any(|node| {
                node.package.project.manifest
                    .value()
                    .pointer("/publishConfig/directory")
                    .is_some()
            })
}

fn render_recursive_pack(packed: &[PackResultJson], dir: &Path, json: bool) -> String {
    if packed.is_empty() {
        tracing::info!(
            target: "pnpm::pack",
            prefix = %dir.display(),
            "There are no packages that should be packed",
        );
        return String::new();
    }
    format_pack_output(packed, json, false)
}

fn prepare_project_dependencies(
    project_dependencies: &mut indexmap::IndexMap<PathBuf, Vec<PathBuf>>,
    graph: &pnpm_workspace_projects_filter::ProjectGraph<pnpm_package_manager::GraphPkg<'_>>,
    config: &Config,
    hooks: &[Arc<dyn PnpmfileHooks>],
    output: &PackOutput,
) -> Vec<PathBuf> {
    let order = dependency_order(project_dependencies);
    let out = output.out.as_deref();
    if !output_can_change_while_packing(config, graph, hooks) || output_is_literal(out) {
        serialize_shared_outputs(
            project_dependencies,
            graph,
            &order,
            &output.base_dir,
            out,
            output.destination.as_deref(),
        );
    }
    order
}

impl PackArgs {
    pub(super) async fn run_recursive<Reporter: self::Reporter>(
        &self,
        dir: &Path,
        config: &Config,
        before_packing_hooks: Vec<Arc<dyn PnpmfileHooks>>,
    ) -> miette::Result<String> {
        self.validate_recursive_destination()?;
        // `pack` is not in pnpm's root-auto-exclusion command set, so the
        // workspace root stays in the selection (its own name/version
        // eligibility check still applies below).
        let workspace_root = config.workspace_dir.as_deref().unwrap_or(dir);
        let (projects, _) = discover_workspace_projects(workspace_root, config)?;
        let workspace_packages = Arc::new(
            crate::cli_args::workspace_packages::build_workspace_package_manifest_map(&projects),
        );
        let selection =
            select_recursive_projects(&projects, config, dir, AutoExcludeRoot::Disabled)?;
        check_workspace_requirements(&selection, config, workspace_root, Reporter::emit)?;
        let graph = &selection.selected;
        let mut project_dependencies = filtered_projects_dependencies(
            graph,
            selection.full_graph(),
            selection.prod_all.as_ref(),
            &selection.prod_only_selected,
        );

        // Keep `--out` raw so `%s` / `%v` expand only inside the user's
        // template, and anchor relative destinations at the CLI `dir` so
        // every tarball lands in one place regardless of each project's root.
        let output = PackOutput {
            base_dir: dir.to_path_buf(),
            out: self.out.clone(),
            destination: self.pack_destination.clone(),
            locks: Arc::new(PackOutputLocks::default()),
        };
        let dependency_order = prepare_project_dependencies(
            &mut project_dependencies,
            graph,
            config,
            &before_packing_hooks,
            &output,
        );

        let pack = RecursivePack {
            config,
            graph,
            catalogs: configured_catalogs(config)?,
            before_packing_hooks,
            workspace_packages: Some(workspace_packages),
            output,
            results: PackResults::new(dependency_order),
        };
        pack.execute::<Reporter>(self, &project_dependencies).await;
        Ok(render_recursive_pack(&pack.finish()?, dir, self.json))
    }

    fn validate_recursive_destination(&self) -> miette::Result<()> {
        if self.out.is_some() && self.pack_destination.is_some() {
            return Err(miette::Report::new(PackError::OutAndPackDestination));
        }
        Ok(())
    }
}

impl PackResults {
    fn new(dependency_order: Vec<PathBuf>) -> Self {
        Self {
            order_index: order_index(dependency_order),
            packed: Mutex::new(Vec::new()),
            first_error: Mutex::new(None),
        }
    }
}
