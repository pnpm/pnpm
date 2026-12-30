//! Resolves peer dependencies for a resolved dependency tree.
//!
//! Walks the per-occurrence [`crate::ResolvedTree::dependencies_tree`]
//! depth-first, propagating a [`ParentRefs`] map of available parents
//! down the chain, and matches each visited package's
//! [`crate::ResolvedPackage::peer_set`] against that map.
//! Produces a [`DependenciesGraph`] keyed by depPath plus the
//! `direct → DepPath` map the install layer consumes.
//!
//! Beyond the correctness surface (peer matching, depPath construction
//! with per-occurrence variation, missing / bad peer issue collection,
//! transitive-peer propagation, and the basic cycle break) the walk
//! carries two performance caches:
//!
//! - **`peersCache`**, caches resolved peer combinations keyed by
//!   `pkgIdWithPatchHash` so a repeat visit short-circuits the walk
//!   when the current parent peer context matches one the cache has
//!   already seen. Stored on [`crate::resolve_peers::discovery::PeerDiscoveryCaches::peers_cache`] and matched via
//!   [`Walker::find_hit`] + [`Walker::provider_identity_match`].
//! - **`purePkgs` fast path**, a pure package (no resolved / missing
//!   peers across its entire subtree) gets its `depPath` equal to its
//!   `pkgIdWithPatchHash` without recursing. Stored on
//!   [`crate::resolve_peers::discovery::PeerDiscoveryCaches::pure_pkgs`] and consulted at the top of
//!   [`Walker::resolve_node`].
//!   The cache is populated bottom-up: a node lands in `purePkgs` only
//!   when both its own walked subtree and (transitively) every cached
//!   subtree it relies on report no resolved or missing peers.
//!
//! Cycle handling is synchronous: a post-order traversal with an
//! `in_progress` set, where a re-entry on the same `NodeId` falls back
//! to `name@version` as the peer-id.

pub(crate) mod locked;

#[cfg(test)]
pub(crate) mod test_support;

pub(crate) use context::{
    SharedChain,
    satisfies_with_prereleases,
    split_peer_suffix_segments,
};
pub(crate) use discovery::{
    PeerDiscoveryResult,
    PeerHoistDiscovery,
    apply_hoist_missing_scope,
};
pub(crate) use finalize::merge_additional_edges;
pub(crate) use provider_peers::{
    CandidatePeer,
    CandidatePeers,
    accepts_optional_peer_candidate,
    resolved_name_and_version,
};
pub(crate) use walker::{
    MissingNames,
    index_missing_names,
};

mod cache;
mod context;
mod discovery;
mod finalize;
mod optional_peer_ranges;
mod provider_peers;
mod walker;
mod workspace_graph;

use crate::{
    dependencies_graph::{
        DependenciesGraph,
        PeerDependencyIssues,
    },
    node_id::NodeId,
    resolved_tree::{
        DirectDep,
        ResolvedTree,
    },
};
use context::{
    ChainSuffixMemo,
    CurrentProviderSource,
    ParentRefs,
};
use discovery::PeerDiscoveryCaches;
use locked::build_node_ids_by_previous_dep_path;
use pnpm_deps_path::DepPath;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    collections::BTreeMap,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};
use walker::{
    NodeWalkContext,
    PeerWalkMode,
    Walker,
};
use workspace_graph::finish_workspace_graph;

/// Options threaded into [`fn@resolve_peers`].
#[derive(Debug, Clone)]
pub struct ResolvePeersOptions {
    /// Cap on the rendered peer-suffix length before pacquet swaps the
    /// suffix for its short hash (default 1000).
    pub peers_suffix_max_length: usize,
    /// When `true`, every resolved-peer slot in the depPath suffix
    /// renders as `name@version` instead of the peer's own depPath,
    /// collapsing recursive peer suffixes like
    /// `(foo@1.0.0(bar@2.0.0))` into `(foo@1.0.0)`.
    pub dedupe_peers: bool,
    /// Absolute root of the importer whose direct dependency map is
    /// being rendered. Snapshot graph edges remain lockfile-root-relative.
    /// Also the base a `link:` dependency's importer-relative target is
    /// resolved against before the `excludeLinksFromLockfile` remap
    /// tests it for containment in [`lockfile_dir`](crate::PeerLinkOptions::lockfile_dir).
    pub project_dir: Option<std::path::PathBuf>,
    pub links: crate::PeerLinkOptions,
    pub scope: PeerResolutionScope,
    #[cfg(test)]
    pub(super) cache_mode: test_support::PeerCacheMode,
}

#[derive(Debug, Default, Clone)]
pub struct PeerResolutionScope {
    /// When `Some`, missing-peer issues declared inside a subtree
    /// whose root package's shared children context is owned by a
    /// *different* importer are not emitted. The peer-hoist loop sets
    /// this so a non-owner package occurrence keeps the missing-peer
    /// report computed under the owner occurrence's alias chain,
    /// only the package's *own* peers are re-evaluated per occurrence.
    /// The final workspace-wide pass leaves this `None` so warnings
    /// still cover every importer. Held by `Arc`: the maps inside are
    /// per-importer snapshots shared across every hoist-loop
    /// iteration.
    pub hoist_missing_scope: Option<std::sync::Arc<HoistMissingScope>>,
    /// `NodeIds` of the peer providers the auto-install-peers loop
    /// attached to importers' direct dependencies for reuse by other
    /// subtrees. Each such node keeps its original position inside
    /// the dependency tree, so the walk resolves its peers there;
    /// walking it a second time as a root child would bind its peers
    /// against the importer's own dependencies instead of the
    /// providers next to it in the tree, and the root-context result
    /// would overwrite the in-place one in `node_dep_paths`. The walk
    /// therefore skips these direct entries unless the tree position
    /// was pruned (an ancestor hit the peers cache) and nothing else
    /// resolved them.
    pub hoisted_peer_provider_node_ids: HashSet<NodeId>,
    /// Final `NodeId → DepPath` map produced by a previous
    /// peer-resolution pass over the same tree
    /// ([`ResolvePeersResult::paths_by_node_id`]). `Some` activates
    /// locked-peer-provider reuse: a node whose
    /// [`locked_peer_context`](crate::DependenciesTreeNode::locked_peer_context)
    /// names a provider is re-pinned to it when the provider is still
    /// reachable, resolved to the same path, and inside the current
    /// peer range. The upstream `resolvedPeerProviderPaths` option.
    pub resolved_peer_provider_paths: Option<HashMap<NodeId, DepPath>>,
    /// Populate [`ResolvePeersResult::paths_by_node_id`]. Off by
    /// default: the map is only consumed by a follow-up
    /// locked-peer-provider pass, and building it costs an extra pass
    /// over every walked node inside the hoist loop's hot path.
    pub collect_paths_by_node_id: bool,
    /// Direct-dependency aliases the importer's manifest declares.
    /// Input to the must-win guard: a declared current provider that
    /// has no wanted-lockfile resolution beats a locked one.
    pub declared_direct_dependencies: HashSet<String>,
    /// Direct-dependency aliases the user explicitly requested on the
    /// command line (`pnpm add foo`). Input to the must-win guard: an
    /// explicitly requested current provider always beats a locked one.
    pub explicitly_requested_direct_dependencies: HashSet<String>,
}

impl Default for ResolvePeersOptions {
    fn default() -> Self {
        ResolvePeersOptions {
            #[cfg(test)]
            cache_mode: test_support::PeerCacheMode::Enabled,
            peers_suffix_max_length: 1000,
            dedupe_peers: false,
            project_dir: None,
            links: crate::PeerLinkOptions {
                exclude_links_from_lockfile: false,
                lockfile_dir: None,
                modules_dir: None,
            },
            scope: crate::PeerResolutionScope {
                hoist_missing_scope: None,
                hoisted_peer_provider_node_ids: HashSet::default(),
                resolved_peer_provider_paths: None,
                collect_paths_by_node_id: false,
                declared_direct_dependencies: HashSet::default(),
                explicitly_requested_direct_dependencies: HashSet::default(),
            },
        }
    }
}

/// The workspace-wide settings [`fn@resolve_peers_workspace`] takes as one
/// parameter.
#[derive(Debug, Default, Clone)]
pub struct WorkspacePeerSettings {
    /// `true` enables the cross-importer dedupe pass:
    /// `dependenciesMeta[<alias>].injected: true` workspace edges collapse
    /// back to `link:` when the injected snapshot's children are a subset
    /// of the target project's own direct deps.
    pub dedupe_injected_deps: bool,
    /// The peer-dependent dedupe pass: peer-suffixed variants of one
    /// package that are a subset of a larger compatible variant collapse
    /// into it. Maps to `dedupePeerDependents` and
    /// `projectScopedOptionalPeers`.
    pub dedupe_peer_dependents: crate::PeerDependentsDedupe,
    /// When true, non-root importers can resolve peers from the workspace
    /// root's direct dependencies. Maps to the
    /// `resolvePeersFromWorkspaceRoot` setting.
    pub resolve_peers_from_workspace_root: bool,
    /// Optional cap on distinct peer-resolved snapshots in the workspace graph.
    pub max_snapshots: Option<usize>,
    /// Optional cooperative cancellation probe polled during the peer walk.
    pub cancel: crate::ResolutionCancel,
}

/// See [`crate::PeerResolutionScope::hoist_missing_scope`].
#[derive(Debug, Clone)]
pub struct HoistMissingScope {
    /// The importer whose hoist input is being computed.
    pub importer_id: String,
    /// `pkg id → children-owner importer id`, from
    /// [`crate::WorkspaceTreeCtx::first_importer_by_pkg`]. Held by
    /// `Arc` (like the map below) so the workspace barrier snapshots
    /// the context once and shares it across every importer's scope.
    pub first_importer_by_pkg: Arc<HashMap<String, String>>,
    /// Per package: the missing-peer names reported under the current
    /// children-owner context, from
    /// the workspace's recorded first-walk misses. A
    /// missing peer inside a foreign-claimed subtree is suppressed
    /// only when the owner's walk did *not* report it missing,
    /// i.e. that context satisfied it, so the shared children report
    /// filtered it out at walk time. Misses the owner walk could not
    /// satisfy stay visible to every importer (and each hoists its
    /// own copy).
    pub first_walk_missing_by_pkg: Arc<HashMap<String, HashSet<String>>>,
}

impl HoistMissingScope {
    /// `true` when a miss of `peer_name` declared under the given
    /// ancestor chain is covered by another importer's shared walk.
    fn suppresses_chain(
        &self,
        ancestor_pkg_ids: &SharedChain<Arc<str>>,
        peer_name: &str,
        memo: &mut ChainSuffixMemo<Arc<str>>,
    ) -> bool {
        ancestor_pkg_ids.any_memoized(memo, |pkg_id| self.covers(pkg_id, peer_name))
    }

    /// The unmemoized form, for callers that cannot keep every queried
    /// chain alive (see [`SharedChain::any_memoized`]).
    fn suppresses_iter<'a>(
        &self,
        ancestor_pkg_ids: impl Iterator<Item = &'a Arc<str>>,
        peer_name: &str,
    ) -> bool {
        ancestor_pkg_ids
            .into_iter()
            .any(|pkg_id| self.covers(pkg_id, peer_name))
    }

    /// Whether another importer's shared walk of `pkg_id` already
    /// reported on `peer_name`, and found it satisfied.
    fn covers(&self, pkg_id: &str, peer_name: &str) -> bool {
        self.first_importer_by_pkg
            .get(pkg_id)
            .is_some_and(|owner| {
                *owner != self.importer_id
                    && self.first_walk_missing_by_pkg
                        .get(pkg_id)
                        .is_some_and(|missing| !missing.contains(peer_name))
            })
    }
}

/// Output bag of [`fn@resolve_peers`].
#[derive(Debug, Default)]
pub struct ResolvePeersResult {
    pub graph: DependenciesGraph,
    pub direct_dependencies_by_alias: BTreeMap<String, DepPath>,
    /// Real peer providers that were resolved from inside the walked
    /// dependency tree. The auto-install-peers loop appends these to
    /// the importer's hidden direct-dep set.
    pub resolved_peer_providers_by_alias: BTreeMap<String, NodeId>,
    pub peer_dependency_issues: PeerDependencyIssues,
    /// Per resolved package: the union of missing-peer names its
    /// occurrences' children reported in this walk. The hoist loop
    /// persists the owner-context map per package so non-owner importers
    /// can tell which descendant misses the owner resolver's context
    /// already satisfied. See [`HoistMissingScope`].
    pub missing_names_by_pkg: HashMap<String, HashSet<String>>,
    /// Final `DepPath` of every walked node, the upstream
    /// `pathsByNodeId`. Feed it back through
    /// [`crate::PeerResolutionScope::resolved_peer_provider_paths`] to run a
    /// locked-peer-provider reuse pass.
    pub paths_by_node_id: HashMap<NodeId, DepPath>,
}

/// One importer's input to the multi-importer [`fn@resolve_peers_workspace`],
/// the lockfile importer id, the importer's `directNodeIdsByAlias`
/// slice, the absolute project root, and the per-importer
/// `modules_dir` used by the `excludeLinksFromLockfile` link-remap.
#[derive(Debug, Clone)]
pub struct ImporterPeerInput {
    pub declared_direct_dependencies: HashSet<String>,
    pub explicitly_requested_direct_dependencies: HashSet<String>,
    pub id: String,
    pub direct: Vec<DirectDep>,
    /// Absolute root of this importer. Threaded into
    /// [`ResolvePeersOptions::project_dir`] while this importer is being
    /// walked, and used to render its direct `link:` deps relative to
    /// itself.
    pub root_dir: PathBuf,
    /// Absolute path of this importer's `node_modules` directory.
    /// Threaded into [`crate::PeerLinkOptions::modules_dir`] while this
    /// importer is being walked so the `excludeLinksFromLockfile` link
    /// remap uses the correct per-importer target. `None` disables
    /// the remap for this importer.
    pub modules_dir: Option<PathBuf>,
    /// Missing optional peers with rejected providers in the current graph.
    /// A variant of this importer's closure that leaves one of
    /// them unbound never collapses into a variant that resolves it.
    pub rejected_optional_peers: HashSet<String>,
    /// This importer's share of
    /// [`PeerResolutionScope::hoisted_peer_provider_node_ids`]. A leaf's
    /// [`NodeId`] is the same in every importer, so another importer's hoist
    /// does not make this importer's own dependency a hoisted provider.
    pub hoisted_peer_provider_node_ids: HashSet<NodeId>,
}

/// Reason a workspace or discovery peer walk stopped early.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerWalkAbort {
    /// Distinct peer-resolved snapshots exceeded [`WorkspacePeerSettings::max_snapshots`].
    SnapshotLimitExceeded,
    /// Cooperative cancellation was signalled via [`WorkspacePeerSettings::cancel`].
    Cancelled,
}

/// Output of [`fn@resolve_peers_workspace`], the cross-importer
/// dedupe map plus per-importer `direct_dependencies_by_alias` slices.
#[derive(Debug, Default)]
pub struct WorkspaceResolvePeersResult {
    pub graph: DependenciesGraph,
    pub direct_dependencies_by_importer: BTreeMap<String, BTreeMap<String, DepPath>>,
    pub peer_dependency_issues_by_importer: BTreeMap<String, PeerDependencyIssues>,
    /// Final `DepPath` of every walked node, the upstream
    /// `pathsByNodeId`. See [`ResolvePeersResult::paths_by_node_id`].
    pub paths_by_node_id: HashMap<NodeId, DepPath>,
    /// Early-stop outcome when the peer walk hit a snapshot limit or cancellation.
    pub abort: Option<PeerWalkAbort>,
}

/// Resolve peer dependencies for `tree` and emit a depPath-keyed graph.
///
/// Takes `tree` by `&mut` because lazy [`crate::TreeChildren`] entries are
/// realised in-place during the walk; every revisit's `(alias →
/// NodeId)` children map is allocated on first descent and the
/// parent's `TreeChildren::Lazy` flips to `Realized` so a second
/// visitor reuses the map without redoing the work. Pure subtrees
/// that the resolver short-circuits via its `purePkgs` cache never get
/// realised.
pub fn resolve_peers(tree: &mut ResolvedTree, opts: ResolvePeersOptions) -> ResolvePeersResult {
    let node_ids_by_previous_dep_path = build_node_ids_by_previous_dep_path(tree, &opts);
    let current_provider_sources = vec![CurrentProviderSource {
        direct_node_ids_by_alias: tree.direct
            .iter()
            .map(|dep| (dep.alias.clone(), dep.node_id.clone()))
            .collect(),
        declared_direct_dependencies: opts.scope.declared_direct_dependencies.clone(),
        explicitly_requested_direct_dependencies: opts.scope
            .explicitly_requested_direct_dependencies
            .clone(),
    }];
    let walker = Walker::new(
        tree,
        opts,
        node_ids_by_previous_dep_path,
        current_provider_sources,
        PeerDiscoveryCaches::default(),
        PeerWalkMode::Final,
    );
    walker.walk()
}

/// Resolve peer dependencies for every importer in `importers` against
/// the shared `tree`, then rewrite injected workspace deps that
/// dedupe back to `link:` symlinks.
///
/// One Walker walks every importer's direct deps in sequence so
/// `peersCache` + `purePkgs` are shared across importers, then the
/// in-crate `dedupe_injected_deps` pass runs once with all importers'
/// direct deps in scope.
///
/// Peer-dependent dedupe runs first. An injected copy can resolve an
/// optional peer from its consumer that the target project's own deps
/// lack, and collapsing those variants first lets the injected copy's
/// children match the project's deps (pnpm/pnpm#16354).
pub fn resolve_peers_workspace(
    tree: &mut ResolvedTree,
    importers: &[ImporterPeerInput],
    lockfile_dir: &Path,
    settings: WorkspacePeerSettings,
    opts: ResolvePeersOptions,
) -> WorkspaceResolvePeersResult {
    let node_ids_by_previous_dep_path = build_node_ids_by_previous_dep_path(tree, &opts);
    let mut walker = Walker::new(
        tree,
        opts,
        node_ids_by_previous_dep_path,
        Vec::new(),
        PeerDiscoveryCaches::default(),
        PeerWalkMode::Final,
    );
    walker.traversal.snapshot_budget.max_snapshots = settings.max_snapshots;
    walker.traversal.snapshot_budget.cancel.set_probe(settings.cancel);
    let importers = sorted_importer_inputs(importers);
    let peer_dependency_issues_by_importer =
        walk_importers(&mut walker, &importers, settings.resolve_peers_from_workspace_root);
    let _ = walker.traversal.snapshot_budget.poll_cancelled();
    if let Some(abort) = walker.traversal.snapshot_budget.abort {
        return WorkspaceResolvePeersResult { abort: Some(abort), ..Default::default() };
    }
    finish_resolved_workspace_peers(
        walker,
        &importers,
        lockfile_dir,
        FinishDedupeSettings {
            peer_dependents: settings.dedupe_peer_dependents,
            injected_deps: settings.dedupe_injected_deps,
        },
        peer_dependency_issues_by_importer,
    )
}

#[derive(Clone, Copy)]
struct FinishDedupeSettings {
    peer_dependents: crate::PeerDependentsDedupe,
    injected_deps: bool,
}

fn finish_resolved_workspace_peers(
    mut walker: Walker<'_>,
    importers: &[&ImporterPeerInput],
    lockfile_dir: &Path,
    dedupe: FinishDedupeSettings,
    peer_dependency_issues_by_importer: BTreeMap<String, PeerDependencyIssues>,
) -> WorkspaceResolvePeersResult {
    walker.patch_pending_peer_edges();
    let mut finished =
        finish_workspace_graph(&mut walker, importers, lockfile_dir, dedupe.peer_dependents);
    if walker.traversal.snapshot_budget.poll_cancelled() {
        return WorkspaceResolvePeersResult {
            abort: Some(PeerWalkAbort::Cancelled),
            ..Default::default()
        };
    }
    if walker.traversal.snapshot_budget.max_snapshots.is_some_and(|max| {
        finished.graph.len() > max
    }) {
        return WorkspaceResolvePeersResult {
            abort: Some(PeerWalkAbort::SnapshotLimitExceeded),
            ..Default::default()
        };
    }
    finished.dedupe_peer_dependents(
        walker.opts.peers_suffix_max_length,
        dedupe.peer_dependents,
        importers,
    );
    if walker.traversal.snapshot_budget.poll_cancelled() {
        return WorkspaceResolvePeersResult {
            abort: Some(PeerWalkAbort::Cancelled),
            ..Default::default()
        };
    }
    if dedupe.injected_deps {
        finished.dedupe_injected_deps(importers);
    }
    let abort =
        walker.traversal.snapshot_budget.poll_cancelled().then_some(PeerWalkAbort::Cancelled);
    WorkspaceResolvePeersResult {
        graph: finished.graph,
        direct_dependencies_by_importer: finished.direct_dependencies_by_importer,
        peer_dependency_issues_by_importer,
        paths_by_node_id: finished.paths_by_node_id,
        abort,
    }
}

/// Importers in id order. Occurrence realization and the shared verdict
/// caches are first-writer-wins, so a stable walk order makes the graph
/// a function of the importer set rather than of the caller's listing
/// order (pnpm/pnpm#13846).
fn sorted_importer_inputs(importers: &[ImporterPeerInput]) -> Vec<&ImporterPeerInput> {
    let mut sorted: Vec<&ImporterPeerInput> = importers.iter().collect();
    sorted.sort_by(|left, right| left.id.cmp(&right.id));
    sorted
}

/// Walk every importer, with the root importer's direct deps as the
/// fallback parents when peers resolve from the workspace root, and
/// collect the importers whose peers came out bad or missing.
fn walk_importers(
    walker: &mut Walker<'_>,
    importers: &[&ImporterPeerInput],
    resolve_peers_from_workspace_root: bool,
) -> BTreeMap<String, PeerDependencyIssues> {
    let root_importer = resolve_peers_from_workspace_root
        .then(|| {
            importers
                .iter()
                .copied()
                .find(|importer| importer.id == ".")
        })
        .flatten();
    let root_parents = root_importer.map(|importer| {
        let previous_dirs =
            (walker.opts.project_dir.clone(), walker.opts.links.modules_dir.clone());
        enter_importer_dirs(walker, importer);
        let parents = importer_own_parent_refs(walker, importer);
        (walker.opts.project_dir, walker.opts.links.modules_dir) = previous_dirs;
        parents
    });
    if importers.len() > 1 && walker.has_peer_cycles() {
        plan_cut_providers(walker, importers, root_importer, root_parents.as_ref());
    }
    let mut issues_by_importer = BTreeMap::new();
    for (importer_index, importer) in importers.iter().enumerate() {
        if walker.traversal.snapshot_budget.poll_cancelled()
            || walker.traversal.snapshot_budget.is_stopped()
        {
            break;
        }
        walker.enter_importer(importer_index);
        let issues = walk_importer(walker, importer, root_importer, root_parents.as_ref());
        if !issues.bad.is_empty() || !issues.missing.is_empty() {
            issues_by_importer.insert(importer.id.clone(), issues);
        }
    }
    issues_by_importer
}

/// Plan the occurrences the cut edges need, from the providers each importer
/// seeds the walk with.
fn plan_cut_providers(
    walker: &mut Walker<'_>,
    importers: &[&ImporterPeerInput],
    root_importer: Option<&ImporterPeerInput>,
    root_parents: Option<&ParentRefs>,
) {
    let mut providers = Vec::with_capacity(importers.len());
    for importer in importers {
        if walker.traversal.snapshot_budget.poll_cancelled() {
            return;
        }
        enter_importer_dirs(walker, importer);
        let parent_refs = importer_parent_refs(walker, importer, root_importer, root_parents);
        providers.push(walker.importer_providers(&importer.direct, &parent_refs));
    }
    walker.plan_cut_providers(providers);
}

/// Swap in the per-importer `project_dir` / `modules_dir`, so that the
/// `excludeLinksFromLockfile` link-remap resolves link targets against
/// `importer` and encodes the importer-scoped target.
fn enter_importer_dirs(walker: &mut Walker<'_>, importer: &ImporterPeerInput) {
    walker.opts.project_dir = Some(importer.root_dir.clone());
    walker.opts.links.modules_dir.clone_from(&importer.modules_dir);
}

/// Walk one importer's direct dependencies, returning the peer-dependency
/// issues its subtree reported.
fn walk_importer(
    walker: &mut Walker<'_>,
    importer: &ImporterPeerInput,
    root_importer: Option<&ImporterPeerInput>,
    root_parents: Option<&ParentRefs>,
) -> PeerDependencyIssues {
    enter_importer_dirs(walker, importer);
    walker.output.reported_bad_peers.clear();
    walker.providers.current_provider_sources = importer_provider_sources(importer, root_importer);
    let importer_parents =
        Arc::new(importer_parent_refs(walker, importer, root_importer, root_parents));
    let parent_chain_names = SharedChain::default();
    let parent_node_ids = SharedChain::default();
    let parent_pkg_ids_chain = SharedChain::default();
    let importer_parent_dep_paths = walker.parent_dep_paths_from_refs(&importer_parents);
    let walk = NodeWalkContext {
        parent_refs: &importer_parents,
        parent_dep_paths: &importer_parent_dep_paths,
        chain_names: &parent_chain_names,
        parent_node_ids: &parent_node_ids,
        parent_pkg_ids: &parent_pkg_ids_chain,
    };
    walker.plan_cut_only_targets(&importer.direct);
    let (own_direct, provider_direct): (Vec<&DirectDep>, Vec<&DirectDep>) = importer
        .direct
        .iter()
        .partition(|dep| !walker.opts.scope.hoisted_peer_provider_node_ids.contains(&dep.node_id));
    for dep in &own_direct {
        walker.remember_parent_context_if_peer_provider(
            &dep.alias,
            &dep.node_id,
            &importer_parent_dep_paths,
        );
    }
    for dep in &own_direct {
        if walker.traversal.snapshot_budget.poll_cancelled()
            || walker.traversal.snapshot_budget.is_stopped()
        {
            return std::mem::take(&mut walker.output.issues);
        }
        walker.resolve_importer_dep(dep, &walk);
    }
    walker.resolve_pruned_peer_providers(&provider_direct, &walk);
    walker.drain_pending_canonical_nodes(&importer_parents, &importer_parent_dep_paths);
    walker.publish_cut_only_issues();
    std::mem::take(&mut walker.output.issues)
}

/// The seed parent context one importer's direct deps resolve against. Every
/// non-root importer additionally inherits the workspace root's, when peers
/// resolve from there.
fn importer_parent_refs(
    walker: &Walker<'_>,
    importer: &ImporterPeerInput,
    root_importer: Option<&ImporterPeerInput>,
    root_parents: Option<&ParentRefs>,
) -> ParentRefs {
    if root_importer.is_some_and(|root| root.id != importer.id) {
        let mut refs = root_parents.cloned().unwrap_or_default();
        refs.extend(importer_own_parent_refs(walker, importer));
        return refs;
    }
    importer_own_parent_refs(walker, importer)
}

fn importer_own_parent_refs(walker: &Walker<'_>, importer: &ImporterPeerInput) -> ParentRefs {
    walker.build_importer_parents_from(&importer.direct, &importer.hoisted_peer_provider_node_ids)
}

/// The current-provider sources visible while walking `importer`: its
/// own direct dependencies, plus the workspace root importer's when
/// that is a different project.
fn importer_provider_sources(
    importer: &ImporterPeerInput,
    root_importer: Option<&ImporterPeerInput>,
) -> Vec<CurrentProviderSource> {
    let source_of = |importer: &ImporterPeerInput| CurrentProviderSource {
        direct_node_ids_by_alias: importer.direct
            .iter()
            .map(|dep| (dep.alias.clone(), dep.node_id.clone()))
            .collect(),
        declared_direct_dependencies: importer.declared_direct_dependencies.clone(),
        explicitly_requested_direct_dependencies: importer
            .explicitly_requested_direct_dependencies
            .clone(),
    };
    let mut sources = vec![source_of(importer)];
    if let Some(root) = root_importer
        && root.id != importer.id
    {
        sources.push(source_of(root));
    }
    sources
}

#[cfg(test)]
mod tests;
