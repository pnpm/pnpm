//! Which providers the target of a cut edge sees. The walk drops the edges
//! [`Walker::cuts_cycle_edge`] cuts and resolves their targets apart, so
//! targets that see different providers for their peers need an occurrence
//! each.

use super::{
    CycleTable,
    MissingPeerInfo,
    NodeWalkContext,
    Walker,
    walk_context::NodeEntry,
};
use crate::{
    node_id::NodeId,
    resolve_peers::context::{
        ParentPkgInfo,
        ParentRef,
        ParentRefs,
    },
    resolved_tree::DirectDep,
};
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

mod peer_arrivals;
mod project_providers;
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

/// The providers an importer seeds the walk of its dependencies with.
#[derive(Debug, Default)]
pub(in super::super) struct ImporterProviders {
    direct_pkg_ids: Vec<Arc<str>>,
    by_peer_name: HashMap<String, Provider>,
    /// What the packages on the way to each of its
    /// [`Walker::cut_only_targets`] provide.
    providers_on_route: HashMap<Arc<str>, HashMap<String, Provider>>,
}

impl ImporterProviders {
    /// What the importer's occurrence of `target` sees for `peer_name`. One
    /// that is not a cut-only target sees what the importer provides.
    fn provider_at(&self, target: &str, peer_name: &str) -> Option<&Provider> {
        self.providers_on_route
            .get(target)
            .and_then(|providers| providers.get(peer_name))
            .or_else(|| self.by_peer_name.get(peer_name))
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
        self.traversal.cut_targets.providers = PlannedCutProviders {
            varying: VaryingPeers::of(self.tree, &table.scc_ids, &importers),
            importers,
            current_importer: 0,
        };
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

    /// The nearest provider of every peer that the packages of `route` provide
    /// on the way to `target`. A provider behind a cut edge is seen through the
    /// other cut edges only.
    fn providers_on(&self, route: &[&Arc<str>], target: &Arc<str>) -> HashMap<String, Provider> {
        let scc_ids = self.canonical_scc();
        let mut providers = HashMap::default();
        let next_on_route = route
            .iter()
            .skip(1)
            .copied()
            .chain([target]);
        for (pkg_id, next) in route.iter().zip(next_on_route) {
            let leaves_through_cut = Self::cuts_cycle_edge(&scc_ids, pkg_id, next);
            for edge in self.tree.children_by_id[*pkg_id].iter() {
                let Some(pkg) = self.tree.packages.get(&edge.pkg_id) else { continue };
                let is_seen =
                    leaves_through_cut || !Self::cuts_cycle_edge(&scc_ids, pkg_id, &edge.pkg_id);
                if is_seen && self.is_peer_relevant(&edge.alias, pkg) {
                    let provider = Provider::package(&edge.pkg_id);
                    providers.insert(pkg.name().to_string(), provider.clone());
                    providers.insert(edge.alias.clone(), provider);
                }
            }
        }
        providers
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
    pub(super) fn cut_providers(
        &self,
        target: &str,
        entry: &NodeEntry,
        child_walk: &NodeWalkContext<'_>,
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
                pending.push_back((Arc::clone(pkg_id), &**siblings));
            }
            by_peer_name.insert(name.clone(), provider);
        }
        CutProviders { by_peer_name, nested: self.nested_providers(pending) }
    }

    /// The varying peers of the `pending` providers, and of their providers.
    /// Each comes with the packages it sees.
    fn nested_providers(
        &self,
        mut pending: VecDeque<(Arc<str>, &HashMap<String, ParentPkgInfo>)>,
    ) -> Vec<(String, Option<Provider>)> {
        let varying = &self.traversal.cut_targets.providers.varying;
        let mut visited = HashSet::default();
        let mut nested = Vec::new();
        while let Some((pkg_id, siblings)) = pending.pop_front() {
            if !visited.insert(Arc::clone(&pkg_id)) {
                continue;
            }
            for name in varying.peers_of_provider(&pkg_id) {
                let provider = siblings.get(name).and_then(Provider::of_parent);
                if let Some(pkg_id) = provider.as_ref().and_then(Provider::pkg_id) {
                    pending.push_back((Arc::clone(pkg_id), siblings));
                }
                nested.push((name.clone(), provider));
            }
        }
        nested
    }
}
