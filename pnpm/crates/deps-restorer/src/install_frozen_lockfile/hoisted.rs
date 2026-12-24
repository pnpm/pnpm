//! The hoisted node-linker: a flat `node_modules` instead of a virtual store.

pub use hoist_plan::{
    HoistPlan,
    HoistedWorkspacePackages,
    collect_public_hoist_targets,
    compute_hoist_plan,
    find_own_runtime_node_major,
    find_runtime_node_major,
    parse_major_from_version,
    workspace_packages_for_hoist,
};

mod direct_links;
mod hoist_plan;
mod linker_options;
mod package_root_links;
mod replaced_locations;
mod stale_links;
mod workspace_links;

use direct_links::link_selected_hoisted_direct_dependencies;
use linker_options::{
    hoisted_dir_clone_cache,
    hoisted_walker_options,
    previous_package_dirs,
};
use replaced_locations::forget_replaced_hoisted_locations;
use stale_links::{
    unlink_prior_workspace_hoists,
    unlink_stale_direct_links,
};
use workspace_links::{
    link_hoisted_workspace_dependencies,
    prune_importer_hoisted_bins,
};

use crate::{
    HoistedDepGraphError,
    LinkHoistedModulesError,
    LinkHoistedModulesOpts,
    SkippedSnapshots,
    SymlinkDirectDependenciesError,
    SymlinkPackageError,
    lockfile_to_hoisted_dep_graph,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config::{
    Config,
    NodeLinker,
};
use pnpm_lockfile::{
    Lockfile,
    PackageKey,
};
use pnpm_matcher::create_matcher;
use pnpm_package_manifest::DependencyGroup;
use pnpm_reporter::Reporter;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
        HashSet,
    },
    path::PathBuf,
    sync::atomic::AtomicU8,
};

/// Internal handoff between the hoisted-linker walker/linker pass
/// and the downstream `BuildModules` + `.modules.yaml` writes. Bundled
/// as a struct so the hoisted branch in [`crate::install_frozen_lockfile::InstallFrozenLockfile::run`]
/// can return both fields in one binding without tripping
/// `clippy::type_complexity`. Always [`Default`]-empty for the
/// isolated linker.
#[derive(Debug, Default)]
pub struct HoistedLinkerOutput {
    /// `LockfileToDepGraphResult::hoisted_locations` from the slice
    /// 4 walker. Persisted into `.modules.yaml.hoisted_locations`
    /// when non-empty.
    pub hoisted_locations: BTreeMap<String, Vec<String>>,
    /// Per-snapshot `pkgRoot` override for the build phase, snapshot
    /// key → every directory the hoisted graph placed it in, in walker
    /// order. `None` for the isolated linker (the layout-based lookup in
    /// `BuildModules` is used instead). See
    /// [`crate::BuildLayout::pkg_roots_by_key`] for how the list is
    /// consumed.
    pub hoisted_pkg_roots_by_key: Option<HashMap<PackageKey, Vec<std::path::PathBuf>>>,
    /// The snapshots the build phase should consider: those the linker
    /// imported this install, plus every present one when
    /// [`crate::PriorHoistedState::present_builds`] says so. Replaces
    /// `CreateVirtualStore`'s materialized list for the hoisted linker,
    /// whose snapshots all survive its skip filter.
    pub hoisted_build_snapshots: Option<Vec<PackageKey>>,
    /// The directories of patched packages the linker left in place. `None`
    /// for the isolated linker.
    pub hoisted_kept_patched_dirs: Option<HashSet<std::path::PathBuf>>,
    /// See [`crate::link_hoisted_modules()`]'s return value.
    pub held_back_bins_dirs: Vec<crate::HeldBackBinsDir>,
    pub hoisted_bin_sources: crate::HoistedBinSources,
    /// The workspace projects `hoist-workspace-packages` linked into the
    /// root `node_modules`, for `.modules.yaml.hoistedDependencies`.
    pub hoisted_dependencies: crate::HoistedDependencies,
}

/// Inputs to [`run_hoisted_linker`]. Bundled so the two install
/// paths ([`crate::install_frozen_lockfile::InstallFrozenLockfile`] and `InstallWithFreshLockfile`)
/// can feed the shared hoisted-linker materialization without a
/// long positional argument list. The frozen path passes the
/// loaded `pnpm-lock.yaml`; the fresh path passes the freshly-built
/// lockfile and `current_lockfile: None`.
pub struct HoistedLinkerInputs<'a> {
    pub graph: crate::HoistedLinkGraph<'a>,
    pub prior: crate::PriorHoistedState<'a>,
    pub projects: crate::HoistedProjects<'a>,
    pub config: &'a Config,
    pub allow_build_policy: &'a crate::AllowBuildPolicy,
    /// The Node.js version and whether it is real, from the installability host
    /// probe. `None` when no installability check ran (the fresh
    /// path, and constraint-free frozen lockfiles).
    pub host_node: Option<&'a crate::materialization_plan::HostNode>,
    pub supported_architectures: Option<&'a pnpm_package_is_installable::SupportedArchitectures>,
    pub materialization: HoistedMaterialization<'a>,
}

/// What the linker materializes a package directory with: the
/// install-scoped import state every import reports through, and the
/// reuse inputs that let a directory be cloned from its canonical slot
/// instead of imported file by file.
pub struct HoistedMaterialization<'a> {
    pub logged_methods: &'a AtomicU8,
    pub swap_lock: Option<&'a crate::ModulesSwapLock>,
    pub requester: &'a str,
    /// Prefetched build flags gate reuse of canonical package directories.
    pub requires_build_by_snapshot: Option<&'a crate::RequiresBuildBySnapshot>,
    pub dir_clone_cache: Option<&'a crate::DirCloneCache<'a>>,
}

/// Error type of [`run_hoisted_linker`]. Each install path maps these
/// back onto its own error enum's matching variant so the user-facing
/// error code is identical regardless of which path drove the hoist.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum HoistedLinkerError {
    #[diagnostic(transparent)]
    HoistedDepGraph(#[error(source)] HoistedDepGraphError),
    #[diagnostic(transparent)]
    LinkHoistedModules(#[error(source)] LinkHoistedModulesError),
    #[diagnostic(transparent)]
    SymlinkDirectDependencies(#[error(source)] SymlinkDirectDependenciesError),
    #[diagnostic(transparent)]
    PruneStaleLinks(#[error(source)] crate::PruneDirectDepsError),
    #[diagnostic(transparent)]
    HoistSymlink(#[error(source)] SymlinkPackageError),
    #[diagnostic(transparent)]
    HoistLinkBins(#[error(source)] pnpm_cmd_shim::LinkBinsError),
    #[diagnostic(transparent)]
    ReadModules(#[error(source)] pnpm_modules_yaml::ReadModulesError),
    #[diagnostic(transparent)]
    WriteModules(#[error(source)] pnpm_modules_yaml::WriteModulesError),
    #[display("failed to write package map: {_0}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_WRITE_PACKAGE_MAP))]
    WritePackageMap(#[error(source)] crate::WritePackageMapError),
}

/// Materialize the `nodeLinker: hoisted` on-disk tree from a lockfile.
///
/// Runs the [`crate::lockfile_to_hoisted_dep_graph`] walker over the
/// lockfile's snapshots, materializes the resulting graph with
/// [`crate::link_hoisted_modules()`] (real directories under each
/// importer's tree, fed from `cas_paths_by_pkg_id`), then layers
/// [`crate::SymlinkDirectDependencies`] with `link_only: true` to wire
/// `workspace:` / `link:` deps the hoist walker skips. Folds the
/// walker's newly-discovered installability skips into `skipped`.
///
/// Shared by both install paths so the hoisted layout, skip-set
/// accounting, and package-root derivation stay identical.
pub fn run_hoisted_linker<Reporter: self::Reporter>(
    inputs: &HoistedLinkerInputs<'_>,
    skipped: &mut SkippedSnapshots,
) -> Result<HoistedLinkerOutput, HoistedLinkerError> {
    let lockfile = inputs.graph.lockfile;
    let build_present = inputs.prior.present_builds.reach_the_build_phase();
    let unbuilt = inputs.prior.unbuilt_builds;
    let walked = walk_hoisted_graph(inputs, lockfile, skipped)?;
    forget_replaced_hoisted_locations(inputs, &walked)?;
    unlink_prior_workspace_hoists(inputs)?;
    unlink_stale_direct_links::<Reporter>(inputs, skipped)?;
    let (mut bins, hoisted_dependencies) =
        link_hoisted::<Reporter>(inputs, lockfile, &walked, skipped)?;
    let changed_dirs = package_root_links::link_hoisted_package_root_links(
        lockfile,
        walked.graph.values(),
        inputs.projects.dependency_groups.contains(&DependencyGroup::Optional),
    )?;
    for directory in changed_dirs {
        bins.sources.remove(&directory);
    }
    // A present package leaves the build set unless everything is being
    // rebuilt or the previous install left it unbuilt (ignored or
    // pending): that one is judged by the build policy again, as it
    // would be on an install that imported it.
    let pkg_roots = pkg_roots_by_key(
        walked.graph
            .values()
            .filter(|node| {
                build_present
                    || !node.present
                    || crate::build_scope::records_unbuilt(unbuilt, node.package.dep_path.as_str())
            }),
    );
    // Several nodes can share one snapshot (a package nested under more
    // than one consumer); the roots map has already collapsed them, so
    // the build set is its keys. Sorted because a `HashMap` hands them
    // over in no particular order and `pendingBuilds` is written from
    // this list.
    let mut build_snapshots: Vec<PackageKey> = pkg_roots.keys().cloned().collect();
    build_snapshots.sort_by_cached_key(ToString::to_string);
    Ok(HoistedLinkerOutput {
        hoisted_pkg_roots_by_key: Some(pkg_roots),
        hoisted_kept_patched_dirs: Some(kept_patched_dirs(&walked.graph)),
        hoisted_build_snapshots: Some(build_snapshots),
        hoisted_locations: walked.hoisted_locations,
        held_back_bins_dirs: bins.held_back_bins_dirs,
        hoisted_bin_sources: bins.sources,
        hoisted_dependencies,
    })
}

/// Walker installability inputs come straight from the optional
/// `host_node` the caller built for the `compute_skipped_snapshots`
/// pass. When `host_node` is `None` no per-snapshot constraint exists,
/// so the host triple values pass through as defaults the walker won't
/// actually consult.
///
/// Augments the live skip set with the walker's *new* skips only,
/// entries already in the input `SkippedSnapshots` each live in their
/// proper subset (installability / fetch-failed / optional-excluded).
/// Re-inserting them as installability would promote transient
/// `fetch_failed` / `optional_excluded` entries into the
/// persisted-on-disk `.modules.yaml.skipped` set, which would survive
/// into the next install, exactly the contract those subsets exist to
/// prevent. Diffing against the input set keeps the persistence
/// boundary intact: only walker-discovered installability skips
/// (optional + unsupported platform) flow into
/// [`SkippedSnapshots::insert_installability`].
fn walk_hoisted_graph(
    inputs: &HoistedLinkerInputs<'_>,
    lockfile: &Lockfile,
    skipped: &mut SkippedSnapshots,
) -> Result<crate::hoisted_dep_graph::LockfileToDepGraphResult, HoistedLinkerError> {
    let walker_skipped: BTreeSet<String> = skipped
        .iter()
        .map(std::string::ToString::to_string)
        .collect();
    let walker_opts = hoisted_walker_options(inputs, lockfile, walker_skipped.clone());
    let mut walked =
        lockfile_to_hoisted_dep_graph(lockfile, inputs.prior.current_lockfile, &walker_opts)
            .map_err(HoistedLinkerError::HoistedDepGraph)?;
    mark_refreshed_copies_absent(inputs, &mut walked);
    for skipped_dep_path in walked.skipped.difference(&walker_skipped) {
        if let Ok(key) = skipped_dep_path.parse::<PackageKey>() {
            skipped.insert_installability(key);
        }
    }
    Ok(walked)
}

/// Marks a present package absent when its source is mutable, so the
/// linker imports it again. A selected rebuild refreshes only the
/// packages it selects and leaves the build output of the others alone.
/// A package with no fetched files keeps its installed copy, as a rebuild
/// of a directory dependency whose source is gone does.
fn mark_refreshed_copies_absent(
    inputs: &HoistedLinkerInputs<'_>,
    walked: &mut crate::hoisted_dep_graph::LockfileToDepGraphResult,
) {
    let Some(files_by_pkg_id) = &inputs.graph.cas_paths_by_pkg_id else {
        return;
    };
    for node in walked.graph.values_mut() {
        let Some(files) = files_by_pkg_id.get(&node.package.pkg_id_with_patch_hash) else {
            continue;
        };
        let selected = inputs.prior.rebuild.is_none_or(|rebuild| {
            rebuild.settles_dependency(node.package.dep_path.as_str())
        });
        if selected && (files.refreshes_installed_copy() || built_for_another_target(inputs, node))
        {
            node.present = false;
        }
    }
}

/// Whether the present copy of `node` holds a build made under another
/// `sideEffectsCache.key`. See [`crate::PresentBuilds::Replaced`].
fn built_for_another_target(
    inputs: &HoistedLinkerInputs<'_>,
    node: &crate::hoisted_dep_graph::DependenciesGraphNode,
) -> bool {
    inputs.prior.present_builds == crate::PresentBuilds::Replaced
        && inputs.allow_build_policy.check(node.package.dep_path.as_str()).unwrap_or(false)
}

fn link_hoisted<Reporter: self::Reporter>(
    inputs: &HoistedLinkerInputs<'_>,
    lockfile: &Lockfile,
    walked: &crate::hoisted_dep_graph::LockfileToDepGraphResult,
    skipped: &SkippedSnapshots,
) -> Result<
    (crate::link_hoisted_modules::HoistedBinLinkOutput, crate::HoistedDependencies),
    HoistedLinkerError,
> {
    let config = inputs.config;
    // Empty CAS index → linker would refuse every non-optional node.
    // Only happens when the install has no snapshots, in which case
    // the linker is a no-op.
    let cas_index = inputs.graph.cas_paths_by_pkg_id
        .as_ref()
        .expect("hoisted CreateVirtualStore populates cas_paths");
    let link_options = crate::shim_link_options(config, NodeLinker::Hoisted);
    let dir_clone_cache = hoisted_dir_clone_cache(inputs, lockfile);
    let mut bins = crate::link_hoisted_modules::link_hoisted_modules_with_sources::<Reporter>(
        &LinkHoistedModulesOpts {
            import: crate::PackageImportOptions::from_config(
                config,
                inputs.materialization.logged_methods,
                inputs.materialization.requester,
                inputs.materialization.swap_lock,
            ),
            graph: &walked.graph,
            previous_dirs: &previous_package_dirs(inputs, walked),
            hierarchy: &walked.hierarchy,
            modules_dirs: &crate::ImporterModulesDirs::from_config(
                config,
                inputs.projects.walker_lockfile_dir,
            )
            .with_importers(lockfile.importers.keys().map(String::as_str)),
            cas_paths_by_pkg_id: cas_index,
            link_options: &link_options,
            dir_clone_cache: dir_clone_cache.as_ref(),
        },
    )
    .map_err(HoistedLinkerError::LinkHoistedModules)?;
    let hoisted_dependencies = link_post_hierarchy::<Reporter>(
        inputs,
        lockfile,
        walked,
        skipped,
        &link_options,
        &mut bins,
    )?;
    Ok((bins, hoisted_dependencies))
}

fn link_post_hierarchy<Reporter: self::Reporter>(
    inputs: &HoistedLinkerInputs<'_>,
    lockfile: &Lockfile,
    walked: &crate::hoisted_dep_graph::LockfileToDepGraphResult,
    skipped: &SkippedSnapshots,
    link_options: &pnpm_cmd_shim::LinkBinsOptions,
    bins: &mut crate::link_hoisted_modules::HoistedBinLinkOutput,
) -> Result<crate::HoistedDependencies, HoistedLinkerError> {
    let changed_dirs = link_selected_hoisted_direct_dependencies(
        inputs.config,
        inputs.projects.walker_lockfile_dir,
        inputs.projects.manifests,
        &walked.direct_dependencies_by_importer_id,
        &bins.sources,
        &mut bins.claimed_commands,
    )?;
    for directory in changed_dirs {
        bins.sources.remove(&directory);
    }
    update_hoisted_package_map(inputs, lockfile, walked)?;
    let (hoisted_dependencies, workspace_hoists_added) =
        link_hoisted_workspace_packages(inputs, walked, link_options, &mut bins.claimed_commands)?;
    if workspace_hoists_added {
        bins.sources.remove(&inputs.config.modules_dir);
    }
    for directory in link_hoisted_workspace_dependencies::<Reporter>(
        inputs,
        lockfile,
        skipped,
        link_options,
        &mut bins.claimed_commands,
    )? {
        bins.sources.remove(&directory);
    }
    prune_importer_hoisted_bins(inputs, &bins.claimed_commands)?;
    // The pass above links `link:` siblings only, so it reports only
    // those. The rest are real directories this linker wrote.
    crate::report_direct_dependency_changes::report_direct_dependency_changes::<Reporter>(
        inputs, lockfile, skipped,
    );
    Ok(hoisted_dependencies)
}

/// `hoist-workspace-packages` under this linker: every package lives in
/// the root `node_modules`, so a project either hoist pattern selects is
/// linked there.
fn link_hoisted_workspace_packages(
    inputs: &HoistedLinkerInputs<'_>,
    walked: &crate::hoisted_dep_graph::LockfileToDepGraphResult,
    link_options: &pnpm_cmd_shim::LinkBinsOptions,
    claimed_commands: &mut crate::ClaimedCommands,
) -> Result<(crate::HoistedDependencies, bool), HoistedLinkerError> {
    let config = inputs.config;
    if !config.hoist_workspace_packages {
        return Ok((crate::HoistedDependencies::new(), false));
    }
    let workspace_packages = workspace_packages_for_hoist(
        inputs.projects.walker_lockfile_dir,
        inputs.projects.package_map_manifests,
    );
    let root_links = root_dependency_aliases(inputs);
    let hoists = crate::hoist_workspace_packages_to_root(
        &workspace_packages,
        walked.direct_dependencies_by_importer_id
            .get(".")
            .into_iter()
            .map(BTreeMap::keys)
            .flat_map(|keys| keys.map(String::as_str))
            .chain(root_links.iter().map(String::as_str)),
        &create_matcher(
            config.hoist_pattern
                .as_deref()
                .unwrap_or(&[]),
        ),
        &create_matcher(
            config.public_hoist_pattern
                .as_deref()
                .unwrap_or(&[]),
        ),
    );
    let linked_any = !hoists.aliases.is_empty();
    link_workspace_hoists(inputs, hoists.aliases, link_options, claimed_commands)?;
    Ok((hoists.hoisted_dependencies, linked_any))
}

/// The aliases of the root project's dependencies. Its `link:`
/// dependencies are not in the root hierarchy and take their names after
/// the workspace pass, so they must be reserved before it.
fn root_dependency_aliases(inputs: &HoistedLinkerInputs<'_>) -> Vec<String> {
    inputs.projects.importers
        .get(Lockfile::ROOT_IMPORTER_KEY)
        .into_iter()
        .flat_map(|root| {
            root.dependencies_by_groups([
                DependencyGroup::Prod,
                DependencyGroup::Dev,
                DependencyGroup::Optional,
            ])
        })
        .map(|(alias, _)| alias.to_string())
        .collect()
}

/// Symlink each placed project into the root `node_modules` and shim the
/// bins no hoisted package already provides into the root `.bin`.
fn link_workspace_hoists(
    inputs: &HoistedLinkerInputs<'_>,
    aliases: Vec<(String, pnpm_modules_yaml::HoistKind, PathBuf)>,
    link_options: &pnpm_cmd_shim::LinkBinsOptions,
    claimed_commands: &mut crate::ClaimedCommands,
) -> Result<(), HoistedLinkerError> {
    let modules_dir = &inputs.config.modules_dir;
    crate::symlink_hoisted_dependencies(
        &HashMap::new(),
        &aliases,
        &HashMap::new(),
        inputs.graph.layout,
        modules_dir,
        modules_dir,
        &std::collections::HashSet::new(),
    )
    .map_err(HoistedLinkerError::HoistSymlink)?;
    let project_dirs: Vec<PathBuf> = aliases
        .into_iter()
        .map(|(_, _, project_dir)| project_dir)
        .collect();
    let root_claimed = claimed_commands.commands_mut(modules_dir);
    let linked = crate::link_bins_dir(
        modules_dir,
        crate::BinCandidates::Locations(&project_dirs),
        crate::BinsDirPass::new(link_options)
            .skipping(crate::SkippedCommands::Listed(root_claimed)),
    )
    .map_err(HoistedLinkerError::HoistLinkBins)?;
    root_claimed.extend(linked.linked_commands);
    Ok(())
}

fn update_hoisted_package_map(
    inputs: &HoistedLinkerInputs<'_>,
    lockfile: &Lockfile,
    walked: &crate::hoisted_dep_graph::LockfileToDepGraphResult,
) -> Result<(), HoistedLinkerError> {
    let config = inputs.config;
    if crate::should_write_hoisted_package_map(config) {
        crate::package_map::write_hoisted_package_map(
            lockfile,
            walked,
            &crate::package_map::HoistedPackageMapOptions {
                lockfile_dir: inputs.projects.walker_lockfile_dir,
                modules_dir: &config.modules_dir,
                package_map_type: config.node_package_map_type,
                project_manifests: inputs.projects.package_map_manifests,
            },
        )
        .map_err(HoistedLinkerError::WritePackageMap)?;
    } else {
        crate::package_map::remove_package_map(&config.modules_dir);
    }
    Ok(())
}

fn kept_patched_dirs(graph: &crate::DependenciesGraph) -> HashSet<PathBuf> {
    graph
        .values()
        .filter(|node| node.present)
        .filter(|node| crate::dep_path_has_patch(node.package.dep_path.as_str()))
        .map(|node| node.dir.clone())
        .collect()
}

/// Map snapshot key → every recorded directory, in walker order. The
/// walker emits multiple [`crate::DependenciesGraphNode`]s with the
/// same `dep_path` when the package nests under a sibling (version
/// conflict). Postinstall scripts and the side-effects-cache key both
/// depend only on the package contents (identical across locations),
/// so `BuildModules` runs those once at the head of the list; patch
/// application and cache-overlay re-imports walk the whole list.
fn pkg_roots_by_key<'n>(
    nodes: impl Iterator<Item = &'n crate::DependenciesGraphNode>,
) -> HashMap<PackageKey, Vec<std::path::PathBuf>> {
    let mut roots: HashMap<PackageKey, Vec<std::path::PathBuf>> = HashMap::new();
    for node in nodes {
        if let Ok(key) = node.package.dep_path.as_str().parse::<PackageKey>() {
            roots
                .entry(key)
                .or_default()
                .push(node.dir.clone());
        }
    }
    roots
}
