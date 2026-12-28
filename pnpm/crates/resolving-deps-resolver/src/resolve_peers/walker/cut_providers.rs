//! Which providers the target of a cut edge sees. The walk drops the edges
//! [`Walker::cuts_cycle_edge`] cuts and resolves their targets apart, so
//! targets that see different providers for their peers need an occurrence
//! each.

use super::{
    CycleTable,
    NodeWalkContext,
    Walker,
    walk_context::NodeEntry,
};
use crate::{
    PeerWalkAbort,
    node_id::NodeId,
    resolve_peers::context::{
        ParentPkgInfo,
        ParentRef,
        ParentRefs,
        SharedChain,
        version_gte,
    },
    resolved_tree::{
        ChildEdge,
        DirectDep,
        ResolvedPackage,
    },
};
use package_graph::PackageGraph;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    collections::{
        BTreeMap,
        VecDeque,
    },
    sync::Arc,
};
use varying_peers::VaryingPeers;

mod package_graph;
mod peer_arrivals;
mod project_providers;
mod provider_peers;
mod varying_peers;

/// The providers one occurrence of a cut target was resolved with. Empty when
/// every cut edge to the target sees the same ones.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(in super::super) struct CutProviders {
    pub(super) by_peer_name: BTreeMap<String, Option<Provider>>,
    /// What the providers themselves take from above, in breadth-first order.
    nested: Vec<(String, Option<Provider>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Provider {
    id: ProviderId,
    /// See [`Walker::restricted_version`].
    is_restricted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ProviderId {
    Package(Arc<str>),
    /// A provider outside the tree, such as a remapped link.
    Node(NodeId),
    Version(Arc<str>),
}

impl Provider {
    fn package(pkg_id: &Arc<str>) -> Self {
        Provider { id: ProviderId::Package(Arc::clone(pkg_id)), is_restricted: false }
    }

    fn pkg_id(&self) -> Option<&Arc<str>> {
        match &self.id {
            ProviderId::Package(pkg_id) => Some(pkg_id),
            ProviderId::Node(_) | ProviderId::Version(_) => None,
        }
    }

    fn of_parent(parent: &ParentPkgInfo) -> Option<Self> {
        let id = match (&parent.pkg_id, &parent.version) {
            (Some(pkg_id), _) => ProviderId::Package(Arc::clone(pkg_id)),
            (None, Some(version)) => ProviderId::Version(Arc::clone(version)),
            (None, None) => return None,
        };
        Some(Provider { id, is_restricted: false })
    }
}

/// The packages a provider sees for the peers of the workspace.
type SeenPackages = HashMap<String, ParentPkgInfo>;

/// The providers an importer seeds the walk of its dependencies with.
#[derive(Debug, Default)]
pub(in super::super) struct ImporterProviders {
    direct_pkg_ids: Vec<Arc<str>>,
    by_peer_name: HashMap<String, Provider>,
    /// What the packages on the way to each of its
    /// [`Walker::cut_only_targets`] provide, the nearest to the target last.
    providers_on_route: HashMap<Arc<str>, HashMap<String, Vec<Provider>>>,
}

impl ImporterProviders {
    /// What the importer's occurrence of `target` sees for `peer_name`. One
    /// that is not a cut-only target sees what the importer provides.
    fn provider_at(&self, target: &str, peer_name: &str) -> Option<&Provider> {
        self.providers_on_route
            .get(target)
            .and_then(|providers| providers.get(peer_name)?.last())
            .or_else(|| self.by_peer_name.get(peer_name))
    }

    /// Every provider of `peer_name` that a package between the importer and
    /// `target` can see, without the repeated ones.
    fn providers_down_to(&self, target: &str, peer_name: &str) -> Vec<&Provider> {
        let on_route = self.providers_on_route
            .get(target)
            .and_then(|providers| providers.get(peer_name));
        let mut providers: Vec<_> = self.by_peer_name
            .get(peer_name)
            .into_iter()
            .chain(on_route.into_iter().flatten())
            .collect();
        providers.dedup();
        providers
    }
}

/// The [`VaryingPeers`] of the importers a final walk goes through.
#[derive(Debug, Default)]
pub(super) struct PlannedCutProviders {
    pub(super) varying: VaryingPeers,
    importers: Vec<ImporterProviders>,
    current_importer: usize,
}

impl PlannedCutProviders {
    pub(super) fn enter_importer(&mut self, importer_index: usize) {
        self.current_importer = importer_index;
    }

    /// What `target` sees for `peer_name` in the importer being walked.
    pub(super) fn provider_at(&self, target: &str, peer_name: &str) -> Option<&Provider> {
        self.importers.get(self.current_importer)?.provider_at(target, peer_name)
    }
}

impl Walker<'_> {
    /// Whether a cut edge can lead to a peer at all.
    pub(in super::super) fn has_peer_cycles(&self) -> bool {
        self.cycle_table().has_peer_cycles()
    }

    /// Find the peers that cut edges see different providers for, in a walk
    /// of `importers`.
    pub(in super::super) fn plan_cut_providers(&mut self, importers: Vec<ImporterProviders>) {
        let table: Arc<CycleTable> = self.cycle_table();
        let graph = PackageGraph { tree: self.tree, scc_ids: &table.scc_ids };
        let cancel = &self.traversal.snapshot_budget.cancel;
        let Some(varying) = VaryingPeers::of(graph, &importers, cancel) else {
            self.traversal.snapshot_budget.abort = Some(PeerWalkAbort::Cancelled);
            return;
        };
        self.traversal.cut_targets.providers =
            PlannedCutProviders { varying, importers, current_importer: 0 };
    }

    pub(in super::super) fn enter_importer(&mut self, importer_index: usize) {
        self.traversal.cut_targets.providers.enter_importer(importer_index);
    }

    pub(in super::super) fn importer_providers(
        &self,
        direct: &[DirectDep],
        parent_refs: &ParentRefs,
    ) -> ImporterProviders {
        let by_peer_name = parent_refs
            .iter()
            .map(|(name, parent)| (name.clone(), self.provider_of(name, parent)))
            .collect();
        let direct_pkg_ids = direct
            .iter()
            .map(|dep| Arc::clone(&dep.id))
            .collect();
        let found = self.cut_only_targets(direct);
        let providers_on_route = found.targets
            .iter()
            .map(|target| {
                (Arc::clone(target), self.providers_on(&found.ancestors_of(target), target))
            })
            .collect();
        ImporterProviders { direct_pkg_ids, by_peer_name, providers_on_route }
    }

    /// The providers of every peer that the packages of `route` provide on the
    /// way to `target`, the nearest to it last. A provider behind a cut edge is
    /// seen through the other cut edges only.
    fn providers_on(
        &self,
        route: &[&Arc<str>],
        target: &Arc<str>,
    ) -> HashMap<String, Vec<Provider>> {
        let scc_ids = self.canonical_scc();
        let mut providers: HashMap<String, Vec<Provider>> = HashMap::default();
        let next_on_route = route
            .iter()
            .skip(1)
            .copied()
            .chain([target]);
        for (pkg_id, next) in route.iter().zip(next_on_route) {
            let (cut, kept): (Vec<_>, Vec<_>) = self.tree.children_by_id[*pkg_id]
                .iter()
                .partition(|edge| Self::cuts_cycle_edge(&scc_ids, pkg_id, &edge.pkg_id));
            let mut seen = self.provided_pkg_ids(kept);
            if Self::cuts_cycle_edge(&scc_ids, pkg_id, next) {
                seen.extend(self.provided_pkg_ids(cut));
            }
            for (name, pkg_id) in seen {
                providers
                    .entry(name)
                    .or_default()
                    .push(Provider::package(&pkg_id));
            }
        }
        providers
    }

    /// The packages that sibling `edges` provide peers with. Each has the names
    /// `insert_parent_ref` gives it, and the same one wins a shared name.
    pub(super) fn provided_pkg_ids<'e>(
        &self,
        edges: impl IntoIterator<Item = &'e ChildEdge>,
    ) -> BTreeMap<String, Arc<str>> {
        let provided: Vec<_> = edges
            .into_iter()
            .filter_map(|edge| Some((edge, self.tree.packages.get(&edge.pkg_id)?)))
            .filter(|(edge, pkg)| self.is_peer_relevant(&edge.alias, pkg))
            .collect();
        let mut by_real_name = BTreeMap::new();
        for (_, pkg) in &provided {
            by_real_name
                .entry(pkg.name().to_string())
                .and_modify(|current: &mut &ResolvedPackage| {
                    if !version_gte(current.version(), pkg.version()) {
                        *current = pkg;
                    }
                })
                .or_insert(pkg);
        }
        by_real_name
            .into_iter()
            .map(|(name, pkg)| (name, Arc::clone(&pkg.id)))
            .chain(
                provided
                    .iter()
                    .map(|(edge, _)| (edge.alias.clone(), Arc::clone(&edge.pkg_id))),
            )
            .collect()
    }

    fn provider_of(&self, name: &str, parent: &ParentRef) -> Provider {
        let id = match &parent.node_id {
            None => ProviderId::Version(Arc::clone(&parent.version)),
            Some(node_id) => match self.tree.dependencies_tree.get(node_id) {
                Some(node) => ProviderId::Package(Arc::clone(&node.resolved_package_id)),
                None => ProviderId::Node(node_id.clone()),
            },
        };
        Provider { id, is_restricted: self.restricted_version(name, parent).is_some() }
    }

    /// The providers `target` sees behind a cut edge of the package of
    /// `entry`, whose children are walked in `child_walk`.
    pub(super) fn cut_providers<'a>(
        &'a self,
        target: &str,
        entry: &NodeEntry,
        child_walk: &NodeWalkContext<'a>,
    ) -> CutProviders {
        let varying = &self.traversal.cut_targets.providers.varying;
        let Some(peers) = varying.peers_of_target(target) else { return CutProviders::default() };
        let mut by_peer_name = BTreeMap::new();
        let mut pending = VecDeque::new();
        let next_to_edge = self.cut_provider_pkg_ids(entry);
        for name in peers.keys() {
            let inherited = child_walk.parent_refs.get(name);
            let (provider, siblings) = match next_to_edge.get(name) {
                Some(pkg_id) => {
                    (Some(Provider::package(pkg_id)), Some(child_walk.parent_dep_paths))
                }
                None => (
                    inherited.map(|parent| self.provider_of(name, parent)),
                    inherited
                        .and_then(|parent| parent.node_id.as_ref())
                        .and_then(|node_id| self.caches.parent_pkgs_of_node.get(node_id)),
                ),
            };
            if let (Some(pkg_id), Some(siblings)) =
                (provider.as_ref().and_then(Provider::pkg_id), siblings)
            {
                pending.push_back((SharedChain::default().pushed(Arc::clone(pkg_id)), &**siblings));
            }
            by_peer_name.insert(name.clone(), provider);
        }
        CutProviders { by_peer_name, nested: self.nested_providers(pending) }
    }

    /// The varying peers of the `pending` providers, and of their providers.
    /// Each comes with the packages it sees, which differ between occurrences
    /// of one package.
    ///
    /// A chain of providers ends at a package it already contains. Providers
    /// that are peers of each other could otherwise nest one level deeper on
    /// every pass around a cycle, and no two passes would see the same ones.
    fn nested_providers<'a>(
        &'a self,
        mut pending: VecDeque<(SharedChain<Arc<str>>, &'a SeenPackages)>,
    ) -> Vec<(String, Option<Provider>)> {
        let varying = &self.traversal.cut_targets.providers.varying;
        let mut visited = HashSet::default();
        let mut nested = Vec::new();
        while let Some((chain, siblings)) = pending.pop_front() {
            let Some(pkg_id) = chain.iter().next() else { continue };
            if !visited.insert((Arc::clone(pkg_id), std::ptr::from_ref(siblings))) {
                continue;
            }
            for name in varying.peers_of_provider(pkg_id) {
                let parent = siblings.get(name);
                let provider = parent.and_then(Provider::of_parent);
                if let Some(pkg_id) = provider.as_ref().and_then(Provider::pkg_id)
                    && !chain.contains_str(pkg_id)
                {
                    let siblings = self.packages_seen_by(parent).unwrap_or(siblings);
                    pending.push_back((chain.pushed(Arc::clone(pkg_id)), siblings));
                }
                nested.push((name.clone(), provider));
            }
        }
        nested
    }

    fn packages_seen_by(&self, provider: Option<&ParentPkgInfo>) -> Option<&SeenPackages> {
        let node_id = provider?.node_id.as_ref()?;
        self.caches.parent_pkgs_of_node.get(node_id).map(|seen| &**seen)
    }
}
