//! The install link phase, shared by both paths: reconcile what the previous install
//! left behind, materialize the importer-visible tree (either the
//! hoisted `node_modules` hierarchy or the isolated symlink layout with
//! its hoist and bin passes) and write the module-resolution sidecars.
//!
//! Runs once the virtual store is populated and before the build phase,
//! which needs both the linked tree and the hoisted package roots this
//! reports.

use crate::{
    LinkVirtualStoreBins,
    SkippedSnapshots,
    SymlinkDirectDependencies,
    install_frozen_lockfile::{
        HoistPlan,
        HoistedLinkerError,
        HoistedLinkerInputs,
        run_hoisted_linker,
    },
    link_root_component_members,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config::NodeLinker;
use pnpm_lockfile::PackageKey;
use pnpm_reporter::Reporter;
use std::{
    collections::{
        BTreeMap,
        HashMap,
        HashSet,
    },
    path::PathBuf,
};

/// Error type of [`run_link_phase`].
///
/// The wrapping variants are `#[diagnostic(transparent)]`, so the
/// surfaced `ERR_PNPM_*` code is the inner error's and a link failure
/// reports identically whichever install path ran it. The two sidecar
/// writes are the exception: they own
/// `ERR_PNPM_PACKAGE_MANAGER_WRITE_PACKAGE_MAP` and
/// `ERR_PNPM_PACKAGE_MANAGER_WRITE_PNP_FILE` because the underlying I/O
/// error carries no pnpm code of its own.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum LinkPhaseError {
    #[diagnostic(transparent)]
    PruneStaleModules(#[error(source)] crate::PruneDirectDepsError),
    #[diagnostic(transparent)]
    SymlinkDirectDependencies(#[error(source)] Box<crate::SymlinkDirectDependenciesError>),
    #[diagnostic(transparent)]
    LinkRootComponentMembers(#[error(source)] Box<crate::LinkRootComponentMembersError>),
    #[diagnostic(transparent)]
    LinkVirtualStoreBins(#[error(source)] crate::LinkVirtualStoreBinsError),
    #[diagnostic(transparent)]
    HoistSymlink(#[error(source)] crate::SymlinkPackageError),
    #[diagnostic(transparent)]
    HoistLinkBins(#[error(source)] pnpm_cmd_shim::LinkBinsError),
    #[diagnostic(transparent)]
    LinkBins(#[error(source)] pnpm_cmd_shim::LinkBinsError),
    #[diagnostic(transparent)]
    HoistedDepGraph(#[error(source)] crate::HoistedDepGraphError),
    #[diagnostic(transparent)]
    LinkHoistedModules(#[error(source)] crate::LinkHoistedModulesError),
    #[diagnostic(transparent)]
    ReadModules(#[error(source)] pnpm_modules_yaml::ReadModulesError),
    #[diagnostic(transparent)]
    WriteModules(#[error(source)] pnpm_modules_yaml::WriteModulesError),
    #[display("failed to write package map: {_0}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_WRITE_PACKAGE_MAP))]
    WritePackageMap(#[error(source)] crate::WritePackageMapError),
    #[display("failed to write PnP loader: {_0}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_WRITE_PNP_FILE))]
    WritePnpFile(#[error(source)] crate::WritePnpFileError),
    #[display("Failed to write CAS installation: {_0}")]
    #[diagnostic(code(ERR_PNPM_CAS_INSTALL))]
    Cas(#[error(source)] std::io::Error),
}

impl From<HoistedLinkerError> for LinkPhaseError {
    fn from(error: HoistedLinkerError) -> Self {
        match error {
            HoistedLinkerError::HoistedDepGraph(error) => LinkPhaseError::HoistedDepGraph(error),
            HoistedLinkerError::LinkHoistedModules(error) => {
                LinkPhaseError::LinkHoistedModules(error)
            }
            HoistedLinkerError::SymlinkDirectDependencies(error) => {
                LinkPhaseError::SymlinkDirectDependencies(Box::new(error))
            }
            HoistedLinkerError::ReadModules(error) => LinkPhaseError::ReadModules(error),
            HoistedLinkerError::WriteModules(error) => LinkPhaseError::WriteModules(error),
            HoistedLinkerError::WritePackageMap(error) => LinkPhaseError::WritePackageMap(error),
            HoistedLinkerError::PruneStaleLinks(error) => LinkPhaseError::PruneStaleModules(error),
            HoistedLinkerError::HoistSymlink(error) => LinkPhaseError::HoistSymlink(error),
            HoistedLinkerError::HoistLinkBins(error) => LinkPhaseError::HoistLinkBins(error),
        }
    }
}

/// Everything the link phase reads.
///
/// Both install paths supply this. What differs between them is carried
/// as a field value rather than a branch inside the phase; each such
/// field documents its per-path value.
pub struct LinkPhaseInputs<'a> {
    pub graph: crate::LinkLockfiles<'a>,
    pub packages: crate::LinkPackageData<'a>,
    pub prior: crate::PriorLinkState<'a>,
    pub projects: crate::LinkProjects<'a>,
    pub ctx: &'a crate::InstallContext<'a>,
    pub host_node: Option<&'a crate::materialization_plan::HostNode>,
    pub supported_architectures: Option<&'a pnpm_package_is_installable::SupportedArchitectures>,
}

impl LinkPhaseInputs<'_> {
    fn importer_graph<'b>(
        &'b self,
        skipped: &'b SkippedSnapshots,
    ) -> crate::ImporterDependencyGraph<'b> {
        crate::ImporterDependencyGraph {
            importers: &self.graph.lockfile.importers,
            packages: self.graph.lockfile.packages.as_ref(),
            skipped,
            latest_versions: self.packages.latest_versions,
        }
    }

    fn scheduled_builds(&self) -> Option<crate::build_modules::ScheduledBuilds<'_>> {
        crate::build_modules::ScheduledBuilds::new(crate::build_modules::ScheduledBuildsInputs {
            materialized_snapshots: self.graph.materialized_snapshots,
            packages: self.graph.lockfile.packages.as_ref(),
            allow_build_policy: self.ctx.allow_build_policy,
            ignore_scripts: self.ctx.config.ignore_scripts,
        })
    }
}

/// Bin state handed from [`run_link_phase`] to [`crate::run_build_phase`] so
/// held-back hoisted bins, cached hoisted bin manifests, and isolated importer
/// `.bin` pruning settle after dependency builds complete.
#[derive(Default)]
pub struct PendingBinLinks {
    /// See [`crate::HoistedLinkerOutput::held_back_bins_dirs`].
    pub held_back_bins_dirs: Vec<crate::HeldBackBinsDir>,
    pub hoisted_bin_sources: crate::HoistedBinSources,
    /// Command names linked into each isolated importer's `<modules_dir>/.bin`
    /// during the link phase.
    pub claimed_importer_bins: crate::ClaimedCommands,
    /// Privately-hoisted `(alias, snapshot key)` pairs with bins under
    /// `<install_state_dir>/node_modules`.
    pub privately_hoisted_bins: Vec<(String, PackageKey)>,
}

/// What the link phase hands to the build phase and the caller's
/// `.modules.yaml` writer.
pub struct LinkPhaseOutput {
    pub hoisted_dependencies: crate::HoistedDependencies,
    pub hoisted_locations: BTreeMap<String, Vec<String>>,
    pub hoisted_pkg_roots_by_key: Option<HashMap<PackageKey, Vec<PathBuf>>>,
    /// See [`crate::HoistedLinkerOutput::hoisted_build_snapshots`].
    pub hoisted_build_snapshots: Option<Vec<PackageKey>>,
    /// See [`crate::HoistedLinkerOutput::hoisted_kept_patched_dirs`].
    pub hoisted_kept_patched_dirs: Option<HashSet<PathBuf>>,
    /// See [`crate::BuildScope::snapshots`]. Set for the isolated linker
    /// only.
    pub buildable_snapshots: Option<HashSet<PackageKey>>,
    /// Publicly-hoisted aliases carrying bins. Public hoist promotes a
    /// transitive dep to `<root>/node_modules/<alias>`, whose bin then
    /// competes for the same `<root>/node_modules/.bin` slot as a root
    /// direct dep's; per pnpm/pacquet#342 the direct dep must win. The
    /// post-`BuildModules` top-level bin link takes both candidate lists
    /// so `pick_winner`'s [`BinOrigin`] tier settles it in one call.
    ///
    /// [`BinOrigin`]: pnpm_cmd_shim::BinOrigin
    pub publicly_hoisted_for_post_build: Vec<String>,
    pub pending_bins: PendingBinLinks,
}

impl LinkPhaseOutput {
    /// Hoisted builds honor the linker's presence and build-policy decisions; other linkers
    /// use the virtual store's materialized snapshots.
    #[must_use]
    pub fn build_snapshots<'a>(&'a self, materialized: &'a [PackageKey]) -> &'a [PackageKey] {
        self.hoisted_build_snapshots.as_deref().unwrap_or(materialized)
    }

    /// The scope of the build phase, given the snapshots
    /// `CreateVirtualStore` materialized.
    #[must_use]
    pub fn build_scope<'a>(&'a self, materialized: &'a [PackageKey]) -> crate::BuildScope<'a> {
        crate::BuildScope {
            snapshots: self.buildable_snapshots.as_ref(),
            kept_copies: match &self.hoisted_kept_patched_dirs {
                Some(dirs) => crate::KeptCopies::PatchedDirs(dirs),
                None => crate::KeptCopies::AllExcept(materialized),
            },
        }
    }

    /// The result of a run that materialized nothing.
    pub(crate) fn empty() -> Self {
        LinkPhaseOutput {
            hoisted_dependencies: crate::HoistedDependencies::new(),
            hoisted_locations: BTreeMap::new(),
            hoisted_pkg_roots_by_key: None,
            hoisted_build_snapshots: None,
            hoisted_kept_patched_dirs: None,
            buildable_snapshots: None,
            publicly_hoisted_for_post_build: Vec::new(),
            pending_bins: PendingBinLinks::default(),
        }
    }
}

/// Reconcile what the previous install left behind, then materialize
/// the importer-visible tree and the module-resolution sidecars.
///
/// **Precondition:** the virtual store is already populated. This
/// creates links into it and never fetches, so a snapshot missing from
/// the store yields a dangling link rather than an error.
///
/// `skipped` is taken by `&mut` because the hoisted linker adds to it:
/// a package the walker cannot place is recorded so the build phase and
/// `.modules.yaml` observe the same skip set this phase acted on.
///
/// Returns what the build phase and the caller's `.modules.yaml` writer
/// need; see [`LinkPhaseOutput`]. Under `virtual_store_only` only the
/// per-slot bin pass runs and every output is empty: that mode
/// populates the virtual store without touching the project.
pub fn run_link_phase<Reporter: self::Reporter>(
    inputs: LinkPhaseInputs<'_>,
    skipped: &mut SkippedSnapshots,
) -> Result<LinkPhaseOutput, LinkPhaseError> {
    if inputs.ctx.linker.kind == NodeLinker::Loaded {
        return crate::cas::link_phase(&inputs, skipped);
    }
    let hoist = plan_hoist(&inputs, skipped);

    // `nodeLinker: hoisted` writes no virtual store (`CreateVirtualStore`
    // skipped the slots) so there is nothing to link into or out of.
    let has_virtual_store = !inputs.ctx.is_hoisted();
    let claimed_importer_bins = if has_virtual_store && !inputs.ctx.config.virtual_store_only {
        relink_importer_tree::<Reporter>(&inputs, skipped, &hoist)?
    } else {
        if !inputs.ctx.config.virtual_store_only {
            prune::prune_extraneous_entries::<Reporter>(&inputs, &hoist)?;
        }
        crate::ClaimedCommands::default()
    };
    if has_virtual_store {
        link_virtual_store_bins(&inputs, skipped)?;
    }

    // Everything below writes into the project that `virtual_store_only`
    // exists to leave alone. Under the hoisted linker there is no virtual
    // store either, so an empty root map and build list keep downstream
    // phases from mistaking the run for an isolated one.
    if inputs.ctx.config.virtual_store_only {
        return Ok(LinkPhaseOutput {
            hoisted_pkg_roots_by_key: (!has_virtual_store).then(HashMap::new),
            hoisted_build_snapshots: (!has_virtual_store).then(Vec::new),
            ..LinkPhaseOutput::empty()
        });
    }
    write_project_links::<Reporter>(inputs, skipped, hoist.plan, claimed_importer_bins)
}

/// Reconcile first, so stale direct-dep and orphaned hoist links vacate
/// the slots the relink + rehoist claim. This `removed` pairs with the
/// `added` that `CreateVirtualStore` emits, keeping it one pair per
/// install. The hoisted linker reconciles and emits its own pair
/// instead (see [`crate::link_hoisted_modules()`]).
fn relink_importer_tree<Reporter: self::Reporter>(
    inputs: &LinkPhaseInputs<'_>,
    skipped: &SkippedSnapshots,
    hoist: &PlannedHoist,
) -> Result<crate::ClaimedCommands, LinkPhaseError> {
    let config = inputs.ctx.config;
    prune_importer_tree::<Reporter>(inputs, skipped, hoist)?;

    let scheduled_builds = inputs.scheduled_builds();
    let phase_start = std::time::Instant::now();
    let claimed_bins = SymlinkDirectDependencies {
        context: crate::ImporterLinkContext {
            config,
            layout: inputs.ctx.linker.layout,
            workspace_root: inputs.ctx.workspace_root,
            link_options: inputs.ctx.linker.bin_options,
        },
        graph: inputs.importer_graph(skipped),
        policy: crate::DirectLinkPolicy {
            public_hoist_targets: hoist.public_targets.as_ref(),
            trusted_importer_ids: Some(inputs.projects.trusted_importer_ids),
            link_only: false,
        },

        dependency_groups: inputs.projects.dependency_groups.iter().copied(),

        package_manifests: Some(inputs.packages.package_manifests),
        package_bins: inputs.packages.package_bins,
        requires_build_by_snapshot: inputs.packages.requires_build_by_snapshot,
        scheduled_builds: scheduled_builds.as_ref(),
    }
    .run_claiming_bins::<Reporter>()
    .map_err(Box::new)
    .map_err(LinkPhaseError::SymlinkDirectDependencies)?;
    tracing::info!(target: "pnpm::install::phase", phase = "link.symlink_direct_deps", elapsed_ms = u64::try_from(phase_start.elapsed().as_millis()).unwrap_or(u64::MAX), "phase complete");

    // Bit "root components", a no-op unless an importer declared
    // `installConfig.hoistingLimits: "workspaces"`.
    link_root_component_members(
        inputs.ctx.linker.layout,
        &inputs.graph.lockfile.importers,
        inputs.graph.lockfile.snapshots.as_ref(),
        inputs.projects.root_component_importers,
        inputs.projects.dependency_groups,
        skipped,
    )
    .map_err(Box::new)
    .map_err(LinkPhaseError::LinkRootComponentMembers)?;
    Ok(claimed_bins)
}

/// Unlike every other link pass this one also runs under
/// `virtual_store_only`: the links it writes live inside the virtual
/// store, and the build phase (which `pnpm fetch` still runs) resolves
/// a dependency's sibling bin through them.
fn link_virtual_store_bins(
    inputs: &LinkPhaseInputs<'_>,
    skipped: &SkippedSnapshots,
) -> Result<(), LinkPhaseError> {
    let phase_start = std::time::Instant::now();
    LinkVirtualStoreBins {
        layout: inputs.ctx.linker.layout,
        snapshots: inputs.graph.lockfile.snapshots.as_ref(),
        selected_snapshots: inputs.graph.materialized_snapshots,
        packages: inputs.graph.lockfile.packages.as_ref(),
        package_manifests: inputs.packages.package_manifests,
        package_bins: inputs.packages.package_bins,
        skipped,
        link_options: inputs.ctx.linker.bin_options,
    }
    .run()
    .map_err(LinkPhaseError::LinkVirtualStoreBins)?;
    tracing::info!(target: "pnpm::install::phase", phase = "link.virtual_store_bins", elapsed_ms = u64::try_from(phase_start.elapsed().as_millis()).unwrap_or(u64::MAX), "phase complete");
    Ok(())
}

fn write_project_links<Reporter: self::Reporter>(
    mut inputs: LinkPhaseInputs<'_>,
    skipped: &mut SkippedSnapshots,
    pre_hoist: Option<HoistPlan>,
    mut claimed_importer_bins: crate::ClaimedCommands,
) -> Result<LinkPhaseOutput, LinkPhaseError> {
    let config = inputs.ctx.config;
    let buildable_snapshots = crate::build_scope::isolated_build_scope(&inputs);
    let hoisted = link_hoisted_projects::<Reporter>(&mut inputs, skipped)?;

    let bin_deps = public_workspace_bin_deps(pre_hoist.as_ref());
    let phase_start = std::time::Instant::now();
    let links = pre_hoist
        .map(|plan| {
            write_hoist_links(plan, config, inputs.ctx.linker.layout, inputs.ctx.linker.bin_options)
        })
        .transpose()?
        .unwrap_or_else(HoistLinks::none);
    tracing::info!(target: "pnpm::install::phase", phase = "link.write_hoist_links", elapsed_ms = u64::try_from(phase_start.elapsed().as_millis()).unwrap_or(u64::MAX), "phase complete");

    write_project_sidecars(&inputs)?;
    finish_project_bins(&inputs, &bin_deps, &mut claimed_importer_bins)?;

    let mut hoisted_dependencies = links.hoisted_dependencies;
    hoisted_dependencies.extend(hoisted.hoisted_dependencies);
    let mut hoisted_bin_sources = hoisted.hoisted_bin_sources;
    if !links.privately_hoisted_with_bins.is_empty() {
        hoisted_bin_sources.insert(
            config.install_state_dir.join("node_modules"),
            links.private_bin_sources,
        );
    }
    Ok(LinkPhaseOutput {
        hoisted_dependencies,
        hoisted_locations: hoisted.hoisted_locations,
        hoisted_pkg_roots_by_key: hoisted.hoisted_pkg_roots_by_key,
        hoisted_build_snapshots: hoisted.hoisted_build_snapshots,
        hoisted_kept_patched_dirs: hoisted.hoisted_kept_patched_dirs,
        buildable_snapshots,
        publicly_hoisted_for_post_build: links.publicly_hoisted_with_bins,
        pending_bins: PendingBinLinks {
            held_back_bins_dirs: hoisted.held_back_bins_dirs,
            hoisted_bin_sources,
            claimed_importer_bins,
            privately_hoisted_bins: links.privately_hoisted_with_bins,
        },
    })
}

fn finish_project_bins(
    inputs: &LinkPhaseInputs<'_>,
    bin_deps: &[(String, PathBuf)],
    claimed_importer_bins: &mut crate::ClaimedCommands,
) -> Result<(), LinkPhaseError> {
    let config = inputs.ctx.config;
    if !bin_deps.is_empty() {
        let empty = HashSet::new();
        let excluded = claimed_importer_bins.get(&config.modules_dir).unwrap_or(&empty);
        let workspace_hoist_bins = crate::link_bins_dir(
            &config.modules_dir,
            crate::BinCandidates::Resolved(bin_deps),
            crate::BinsDirPass::new(inputs.ctx.linker.bin_options)
                .skipping(crate::SkippedCommands::Listed(excluded)),
        )
        .map_err(LinkPhaseError::LinkBins)?;
        claimed_importer_bins.claim_recorded(
            &config.modules_dir,
            workspace_hoist_bins.linked_commands,
        );
    }
    Ok(())
}

fn write_project_sidecars(inputs: &LinkPhaseInputs<'_>) -> Result<(), LinkPhaseError> {
    let config = inputs.ctx.config;
    let phase_start = std::time::Instant::now();
    if crate::should_write_package_map(config, inputs.ctx.linker.kind) {
        crate::package_map::write_package_map(
            inputs.graph.sidecar_lockfile,
            &crate::package_map::PackageMapOptions {
                lockfile_dir: inputs.ctx.workspace_root,
                modules_dir: &config.modules_dir,
                package_map_type: config.node_package_map_type,
                layout: inputs.ctx.linker.layout,
                project_manifests: inputs.projects.manifests,
            },
        )
        .map_err(LinkPhaseError::WritePackageMap)?;
    } else if inputs.ctx.linker.kind != NodeLinker::Hoisted {
        // A hoisted install writes its map from its own linker, which
        // runs after this one; see `should_write_hoisted_package_map`.
        // Only the linkers whose map this gate speaks for may take one
        // away.
        crate::package_map::remove_package_map(&config.modules_dir);
    }
    tracing::info!(
        target: "pnpm::install::phase",
        phase = "link.package_map",
        elapsed_ms = u64::try_from(phase_start.elapsed().as_millis()).unwrap_or(u64::MAX),
        "phase complete",
    );
    if matches!(inputs.ctx.linker.kind, NodeLinker::Pnp) {
        crate::write_pnp_file(
            inputs.graph.sidecar_lockfile,
            inputs.ctx.workspace_root,
            config,
            inputs.ctx.linker.layout,
            inputs.projects.manifests,
        )
        .map_err(LinkPhaseError::WritePnpFile)?;
    }
    Ok(())
}

fn link_hoisted_projects<Reporter: self::Reporter>(
    inputs: &mut LinkPhaseInputs<'_>,
    skipped: &mut SkippedSnapshots,
) -> Result<crate::HoistedLinkerOutput, LinkPhaseError> {
    inputs.ctx
        .is_hoisted()
        .then(|| {
            run_hoisted_linker::<Reporter>(
                &HoistedLinkerInputs {
                    graph: crate::HoistedLinkGraph {
                        lockfile: inputs.graph.lockfile,
                        layout: inputs.ctx.linker.layout,
                        cas_paths_by_pkg_id: inputs.packages.cas_paths_by_pkg_id.take(),
                        latest_versions: inputs.packages.latest_versions,
                    },
                    prior: inputs.prior.hoisted_state(inputs.graph.current_lockfile),
                    projects: crate::HoistedProjects {
                        importers: &inputs.graph.lockfile.importers,
                        dependency_groups: inputs.projects.dependency_groups,
                        manifests: inputs.projects.manifests,
                        package_map_manifests: inputs.projects.package_map_manifests,
                        walker_lockfile_dir: inputs.ctx.workspace_root,
                    },
                    config: inputs.ctx.config,
                    allow_build_policy: inputs.ctx.allow_build_policy,
                    host_node: inputs.host_node,
                    supported_architectures: inputs.supported_architectures,
                    materialization: crate::HoistedMaterialization {
                        logged_methods: inputs.ctx.caches.logged_methods,
                        swap_lock: inputs.ctx.caches.swap_lock,
                        requester: inputs.ctx.requester,
                        requires_build_by_snapshot: inputs.packages.requires_build_by_snapshot,
                        dir_clone_cache: inputs.ctx.caches.dir_clone_cache,
                    },
                },
                skipped,
            )
            .map_err(LinkPhaseError::from)
        })
        .transpose()
        .map(Option::unwrap_or_default)
}

mod hoist_links;
mod prune;
use hoist_links::{
    HoistLinks,
    PlannedHoist,
    plan_hoist,
    public_workspace_bin_deps,
    write_hoist_links,
};
use prune::prune_importer_tree;
