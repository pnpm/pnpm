//! The multi-pass loop that hoists missing peers into the importer's
//! direct deps until no required peer is missing and no optional peer
//! is satisfiable from the in-flight preferred-versions map.
//!
//! Two nested fixed-point loops:
//!
//! 1. **Inner / required pass.** Run a peer-hoist discovery pass (a
//!    graph-free peer walk through the shared
//!    [`crate::resolve_peers::PeerHoistDiscovery`] engine) over the
//!    growing tree, collect peers that are required (not optional) and
//!    not already direct deps, pick a specifier per peer via
//!    [`fn@crate::hoist_peers`], and extend the tree with those picks.
//!    Repeat until the picker proposes nothing new.
//! 2. **Outer / optional pass.** Aggregate the optional missing peers
//!    seen across the inner-loop iterations, ask
//!    [`fn@crate::get_hoistable_optional_peers`] which of them have a
//!    preferred version already in scope, and extend the tree with
//!    those. Re-enter the inner loop if any landed.
//!
//! Per-importer slice. The workspace-wide orchestrator
//! [`fn@crate::resolve_workspace`] loops this function for every
//! importer, then runs a single multi-importer
//! [`fn@crate::resolve_peers_workspace`] pass that shares the peer
//! walker's caches across importers and applies `dedupeInjectedDeps`.

pub(crate) use missing_peers::intersect_ranges;
pub(crate) use optional_peer_candidates::OptionalPeerCandidates;
pub use options::{
    ImporterPeerOptions,
    ImporterResolutionInputs,
    ManifestTransformHooks,
    PeerLinkOptions,
    ResolveImporterError,
    ResolveImporterOptions,
    ResolveImporterResult,
};

mod direct_peer_upgrades;
mod direct_seeds;
mod hoist_rounds;
mod hoist_state;
mod local_targets;
mod locked_peers;
mod missing_peers;
mod optional_peer_candidates;
mod options;

use direct_seeds::DirectSeeds;
use hoist_state::{
    ImporterHoistDependencies,
    ImporterHoistPolicy,
    ImporterHoistProgress,
    ImporterHoistSelection,
};
use local_targets::build_workspace_root_deps;
use locked_peers::LockedPeers;
use missing_peers::partition_missing_peers;
use options::HoistSettings;

use crate::{
    DirectDep,
    dependencies_graph::MissingPeer,
    parent_pkg_aliases::ParentPkgAliases,
    peer_provider::{
        DependencyOverrider,
        HoistPeersOptions,
        MissingPeerInfo,
        WorkspaceRootDep,
        get_hoistable_optional_peers_with_preferred_versions,
        hoist_peers,
    },
    resolve_dependency_tree::{
        DependencySpec,
        TreeCtx,
        WorkspaceTreeCtx,
        extend_tree_with_hoisted_peers,
        record_changed_direct_deps,
        resolve_direct_dependency_detached,
        walk_direct_dependencies,
    },
    resolve_peers::{
        CandidatePeer,
        CandidatePeers,
        HoistMissingScope,
        PeerDiscoveryResult,
        PeerHoistDiscovery,
        ResolvePeersOptions,
        accepts_optional_peer_candidate,
        apply_hoist_missing_scope,
        index_missing_names,
        resolve_peers,
        resolved_name_and_version,
    },
    resolved_tree::ResolvedTree,
    unwrap_package_name::unwrap_package_name,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
    safe_read_project_manifest_from_dir,
};
use pnpm_resolving_resolver_base::{
    PreferredVersions,
    Resolver,
};
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    io,
    path::Path,
    sync::Arc,
};

/// Resolve an importer's full dependency graph with auto-install-peers
/// hoisting. See the module-level doc for the algorithm.
pub async fn resolve_importer<DependencyGroupList, Chain>(
    resolver: &Chain,
    manifest: &PackageManifest,
    dependency_groups: DependencyGroupList,
    opts: ResolveImporterOptions,
) -> Result<ResolveImporterResult, ResolveImporterError>
where
    DependencyGroupList: IntoIterator<Item = DependencyGroup>,
    Chain: Resolver + ?Sized,
{
    // Both `manifest_hook` and `pnpmfile_hook` live on the workspace ctx
    // (they're workspace-wide, not per-importer). Apply them before
    // sharing the `Arc`, `resolve_importer_with_workspace` reads through
    // the shared ctx and can't mutate it after the fact.
    let workspace = Arc::new(
        WorkspaceTreeCtx::default()
            .with_hooks(crate::WorkspaceResolveHooks {
                manifests: opts.hooks.clone(),
                ..Default::default()
            })
            .with_auto_install_peers(opts.peers.auto_install_peers),
    );
    resolve_importer_with_workspace(
        resolver,
        pnpm_lockfile::Lockfile::ROOT_IMPORTER_KEY,
        0,
        manifest,
        dependency_groups,
        opts,
        workspace,
    )
    .await
}

/// Same as [`fn@resolve_importer`] but reuses a shared
/// [`WorkspaceTreeCtx`] so the resolver's per-`pkgIdWithPatchHash`
/// dedup carries across importers in a workspace install.
pub async fn resolve_importer_with_workspace<DependencyGroupList, Chain>(
    resolver: &Chain,
    importer_id: &str,
    importer_order: usize,
    manifest: &PackageManifest,
    dependency_groups: DependencyGroupList,
    opts: ResolveImporterOptions,
    workspace: Arc<WorkspaceTreeCtx>,
) -> Result<ResolveImporterResult, ResolveImporterError>
where
    DependencyGroupList: IntoIterator<Item = DependencyGroup>,
    Chain: Resolver + ?Sized,
{
    let mut state = ImporterHoistState::init(
        resolver,
        importer_id,
        importer_order,
        manifest,
        dependency_groups,
        opts,
        workspace,
    )
    .await?;
    // Single importer, so it *is* the workspace root.
    let root_deps = Arc::new(state.hoistable_root_deps()?);
    let root_dep_versions = Arc::new(state.direct_dep_versions());
    state.set_workspace_root_deps(root_deps, root_dep_versions);
    let mut peer_discovery = PeerHoistDiscovery::new();
    loop {
        state.run_required_round(resolver, &mut peer_discovery).await?;
        if !state.hoist_optional_round(resolver, OptionalPeerCandidates::Resolved).await?
            && !state.hoist_optional_round(resolver, OptionalPeerCandidates::Preferred).await?
        {
            break;
        }
    }
    Ok(state.into_result())
}

/// One importer's resolution state across the workspace's hoist
/// rounds. The multi-importer orchestrator
/// [`fn@crate::resolve_workspace`] initializes every importer before
/// running any hoist round, forming a barrier: every importer's
/// initial wave completes first, then per-round required-peer loops
/// and one optional-peer hoist per round repeat across all importers
/// until no importer hoists, so an optional-peer pick sees every
/// importer's resolved versions, not just the importers processed so
/// far.
pub(crate) struct ImporterHoistState {
    importer_id: String,
    ctx: TreeCtx,
    project_dir: std::path::PathBuf,
    policy: ImporterHoistPolicy,
    links: crate::PeerLinkOptions,
    progress: ImporterHoistProgress,
    dependencies: ImporterHoistDependencies,
    selection: ImporterHoistSelection,
}

/// An importer's share of the workspace peer pass.
pub(crate) struct ImporterDirect {
    pub(crate) declared_direct_dependencies: HashSet<String>,
    pub(crate) explicitly_requested_direct_dependencies: HashSet<String>,
    pub(crate) direct: Vec<DirectDep>,
    pub(crate) hoisted_peer_provider_node_ids: HashSet<crate::NodeId>,
    /// See [`crate::ImporterPeerInput::rejected_optional_peers`].
    pub(crate) rejected_optional_peers: HashSet<String>,
}

pub(crate) struct RequiredRound {
    /// Peer providers that existed before this pass began. Retaining only
    /// this compact lookup lets the importer-scoped tree be dropped after
    /// the peer walk instead of keeping one full tree per workspace importer.
    provider_pkg_ids: HashMap<crate::NodeId, Arc<str>>,
    discovery: PeerDiscoveryResult,
    /// Whether the round walked the whole direct forest (as opposed to
    /// only the direct deps added since the previous walk). A full walk
    /// resets [`hoist_state::ImporterHoistProgress::merged_missing`] before merging.
    walk_was_full: bool,
}

pub(crate) struct SeededImporter {
    importer_id: String,
    ctx: TreeCtx,
    seeds: DirectSeeds,
    retained: HashSet<pnpm_lockfile::PkgName>,
    settings: HoistSettings,
}

impl SeededImporter {
    pub(crate) fn prepare<DependencyGroupList>(
        importer_id: &str,
        importer_order: usize,
        manifest: &PackageManifest,
        dependency_groups: DependencyGroupList,
        opts: ResolveImporterOptions,
        workspace: Arc<WorkspaceTreeCtx>,
    ) -> Result<Self, ResolveImporterError>
    where
        DependencyGroupList: IntoIterator<Item = DependencyGroup>,
    {
        let mut seeds = DirectSeeds::of(manifest, dependency_groups, &opts)?;
        let (ctx, settings) = opts.into_tree_ctx(importer_id.to_owned(), importer_order, workspace);
        let ctx = ctx.with_catalog_references(std::mem::take(&mut seeds.catalog_references));
        let retained = ctx
            .workspace()
            .wanted_lockfile()
            .map(|lockfile| {
                locked_peers::retained_dependency_names(
                    lockfile,
                    importer_id,
                    &seeds.initial_wanted,
                )
            })
            .unwrap_or_default();
        record_changed_direct_deps(&ctx, importer_id, &seeds.initial_wanted);
        Ok(Self { importer_id: importer_id.to_string(), ctx, seeds, retained, settings })
    }

    pub(crate) async fn seed_changed_direct<Chain>(
        &self,
        resolver: &Chain,
    ) -> Result<(), ResolveImporterError>
    where
        Chain: Resolver + ?Sized,
    {
        if self.ctx
            .workspace()
            .wanted_lockfile()
            .is_none()
        {
            return Ok(());
        }
        crate::resolve_dependency_tree::preseed_changed_direct_versions(
            &self.ctx,
            resolver,
            &self.seeds.initial_wanted,
            &self.importer_id,
            &ParentPkgAliases::root(self.seeds.parent_pkg_aliases.clone()),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn init<Chain>(
        mut self,
        resolver: &Chain,
    ) -> Result<ImporterHoistState, ResolveImporterError>
    where
        Chain: Resolver + ?Sized,
    {
        let mut direct = walk_direct_dependencies(
            &self.ctx,
            resolver,
            self.seeds.initial_wanted.clone(),
            Some(&self.importer_id),
            &ParentPkgAliases::root(self.seeds.parent_pkg_aliases.clone()),
        )
        .await?;
        Box::pin(self.upgrade_direct_peers(resolver, &mut direct)).await?;
        self.ctx.publish_direct_dependencies(&direct);
        self.seeds.parent_pkg_aliases.extend(direct.iter().map(|dep| dep.alias.clone()));
        self.ctx.resolve_new_direct_deps_as_subdeps();
        let retained = direct
            .iter()
            .filter_map(|dep| {
                let alias = dep.alias.parse().ok()?;
                self.retained
                    .contains(&alias)
                    .then(|| (alias, Arc::clone(&dep.id)))
            })
            .collect();
        let locked = LockedPeers::for_importer(&self.ctx, &self.importer_id, retained);
        Ok(ImporterHoistState::assemble(
            self.importer_id,
            self.ctx,
            direct,
            self.seeds,
            locked,
            self.settings,
        ))
    }
}

impl ImporterHoistState {
    /// Resolve the importer's initial direct-dependency wave and set
    /// up the hoist-round state.
    pub(crate) async fn init<DependencyGroupList, Chain>(
        resolver: &Chain,
        importer_id: &str,
        importer_order: usize,
        manifest: &PackageManifest,
        dependency_groups: DependencyGroupList,
        opts: ResolveImporterOptions,
        workspace: Arc<WorkspaceTreeCtx>,
    ) -> Result<Self, ResolveImporterError>
    where
        DependencyGroupList: IntoIterator<Item = DependencyGroup>,
        Chain: Resolver + ?Sized,
    {
        SeededImporter::prepare(
            importer_id,
            importer_order,
            manifest,
            dependency_groups,
            opts,
            workspace,
        )?
        .init(resolver)
        .await
    }

    pub(crate) fn importer_id(&self) -> &str {
        &self.importer_id
    }

    pub(crate) fn hoistable_root_deps(
        &self,
    ) -> Result<Vec<WorkspaceRootDep>, ResolveImporterError> {
        build_workspace_root_deps(
            &self.dependencies.direct,
            &self.ctx.snapshot_reachable_from(self.dependencies.direct.clone()),
            &self.dependencies.wanted_specifier_by_alias,
            &self.project_dir,
        )
        .map_err(ResolveImporterError::from)
    }

    pub(crate) fn set_workspace_root_deps(
        &mut self,
        deps: Arc<Vec<WorkspaceRootDep>>,
        dep_versions: Arc<HashMap<String, String>>,
    ) {
        self.dependencies.workspace_root_deps = deps;
        self.dependencies.workspace_root_dep_versions = dep_versions;
    }

    pub(crate) fn set_workspace_root_dep_versions(
        &mut self,
        dep_versions: Arc<HashMap<String, String>>,
    ) {
        self.dependencies.workspace_root_dep_versions = dep_versions;
    }

    /// `alias → version` of the importer's direct dependencies, including
    /// the real package name as fallback when aliased.
    pub(crate) fn direct_dep_versions(&self) -> HashMap<String, String> {
        let mut versions = HashMap::default();
        let resolved: Vec<_> = self.dependencies.direct
            .iter()
            .filter_map(|dep| {
                let (real_name, version) =
                    self.ctx.workspace().inspect_package(&dep.id, resolved_name_and_version)?;
                Some((&dep.alias, real_name, version))
            })
            .collect();
        for (alias, _, version) in &resolved {
            versions.entry((*alias).clone()).or_insert_with(|| (*version).clone());
        }
        for (alias, real_name, version) in resolved {
            if *alias != real_name {
                versions.entry(real_name).or_insert(version);
            }
        }
        versions
    }

    fn peers_opts(&self) -> ResolvePeersOptions {
        ResolvePeersOptions {
            #[cfg(test)]
            cache_mode: crate::resolve_peers::test_support::PeerCacheMode::Enabled,
            peers_suffix_max_length: self.policy.peers_suffix_max_length,
            dedupe_peers: self.policy.peers.dedupe_peers,
            project_dir: Some(self.project_dir.clone()),
            links: crate::PeerLinkOptions {
                exclude_links_from_lockfile: self.links.exclude_links_from_lockfile,
                lockfile_dir: self.links.lockfile_dir.clone(),
                modules_dir: self.links.modules_dir.clone(),
            },
            scope: crate::PeerResolutionScope {
                hoist_missing_scope: None,
                declared_direct_dependencies: self.dependencies
                    .wanted_specifier_by_alias
                    .keys()
                    .cloned()
                    .collect(),
                explicitly_requested_direct_dependencies: self.requested_direct_dependencies(),
                hoisted_peer_provider_node_ids: self.dependencies
                    .hoisted_peer_provider_node_ids
                    .clone(),
                ..Default::default()
            },
        }
    }

    /// The importer's direct-dep envelopes for the workspace-wide peer
    /// pass (which recomputes peers across importers; the per-importer
    /// pass would be discarded), together with the `NodeIds` of the peer
    /// providers among them (see
    /// [`crate::PeerResolutionScope::hoisted_peer_provider_node_ids`]).
    pub(crate) fn into_direct(self) -> ImporterDirect {
        ImporterDirect {
            declared_direct_dependencies: self.dependencies
                .wanted_specifier_by_alias
                .keys()
                .cloned()
                .collect(),
            explicitly_requested_direct_dependencies: self.requested_direct_dependencies(),
            direct: self.dependencies.direct,
            hoisted_peer_provider_node_ids: self.dependencies.hoisted_peer_provider_node_ids,
            rejected_optional_peers: self.dependencies.rejected_optional_peers,
        }
    }

    /// Run the final per-importer peer pass and emit the result. Used
    /// by the single-importer entry points.
    fn into_result(self) -> ResolveImporterResult {
        let mut peers_opts = self.peers_opts();
        let lockfile = self.ctx
            .workspace()
            .wanted_lockfile()
            .cloned();
        let mut resolved_tree = self.ctx.into_resolved_tree(self.dependencies.direct);
        let has_locked = crate::resolve_peers::locked::has_contexts(&resolved_tree);
        peers_opts.scope.collect_paths_by_node_id = has_locked;
        let mut peers_result = resolve_peers(&mut resolved_tree, peers_opts.clone());
        if has_locked
            && crate::resolve_peers::locked::has_pinnable_context(
                &resolved_tree,
                &peers_result.paths_by_node_id,
            )
        {
            crate::resolve_peers::locked::mark_changed_children(
                &mut resolved_tree,
                lockfile.as_deref(),
            );
            peers_opts.scope.resolved_peer_provider_paths = Some(peers_result.paths_by_node_id);
            peers_result = resolve_peers(&mut resolved_tree, peers_opts);
        }
        ResolveImporterResult { resolved_tree, peers_result }
    }
}

#[cfg(test)]
mod tests;
