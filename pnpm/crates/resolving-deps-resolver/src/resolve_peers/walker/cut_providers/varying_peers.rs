//! Which peers the cut edges of a workspace see different providers for.
//!
//! Follows every peer from the packages and importers that provide it down to
//! the packages that take it from above. Nothing here depends on the order of
//! the walk, so neither do the instances it asks for.

use super::{
    ImporterProviders,
    MissingPeerInfo,
    peer_arrivals::{
        Arrival,
        PeerArrivals,
    },
};
use crate::{
    resolve_peers::walker::{
        Walker,
        walk_context::merge_missing_peer_info,
    },
    resolved_tree::{
        ChildEdge,
        ResolvedTree,
    },
};
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    collections::BTreeMap,
    rc::Rc,
    sync::Arc,
};

#[derive(Debug, Default)]
pub(in super::super) struct VaryingPeers {
    placed_targets: HashSet<Arc<str>>,
    by_target: HashMap<Arc<str>, BTreeMap<String, MissingPeerInfo>>,
    by_provider: HashMap<Arc<str>, Vec<String>>,
}

impl VaryingPeers {
    pub(super) fn of(
        tree: &ResolvedTree,
        scc_ids: &HashMap<Arc<str>, usize>,
        importers: &[ImporterProviders],
    ) -> Self {
        let mut flow = PeerFlow::of(tree, scc_ids, importers);
        let targets = flow.targets_of_differing_importers();
        if targets.is_empty() {
            return Self::default();
        }
        let mut by_target: HashMap<Arc<str>, BTreeMap<_, _>> = HashMap::default();
        for name in flow.declared_peer_names() {
            for &target in &targets {
                if let Some(requirement) = flow.varying_requirement(&name, target) {
                    by_target
                        .entry(Arc::clone(target))
                        .or_default()
                        .insert(name.clone(), requirement);
                }
            }
        }
        let names = by_target
            .values()
            .flat_map(BTreeMap::keys)
            .cloned()
            .collect();
        VaryingPeers {
            placed_targets: targets.into_iter().cloned().collect(),
            by_provider: flow.varying_peers_of_providers(names),
            by_target,
        }
    }

    /// Whether the occurrences of a cut target are resolved where the cut
    /// edges to it are, rather than at importer level.
    pub(in super::super) fn is_placed_at_edge(&self, pkg_id: &str) -> bool {
        self.placed_targets.contains(pkg_id)
    }

    /// The varying peers a cut target takes from above, with what its subtree
    /// requires of them.
    pub(in super::super) fn peers_of_target(
        &self,
        pkg_id: &str,
    ) -> Option<&BTreeMap<String, MissingPeerInfo>> {
        self.by_target.get(pkg_id)
    }

    /// The varying peers a provider takes from above.
    pub(super) fn peers_of_provider(&self, pkg_id: &str) -> &[String] {
        self.by_provider
            .get(pkg_id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
}

pub(super) struct PeerFlow<'a> {
    pub(super) tree: &'a ResolvedTree,
    pub(super) scc_ids: &'a HashMap<Arc<str>, usize>,
    pub(super) importers: &'a [ImporterProviders],
    pub(super) dependents: HashMap<&'a Arc<str>, Vec<&'a Arc<str>>>,
    /// The packages with a child that provides a declared peer, by the name of
    /// the peer.
    pub(super) providing: HashMap<&'a str, HashSet<&'a Arc<str>>>,
    pub(super) declaring: BTreeMap<&'a str, Vec<&'a Arc<str>>>,
    pub(super) demanding_by_peer_name: HashMap<String, Rc<HashSet<&'a Arc<str>>>>,
    pub(super) arrivals_by_peer_name: HashMap<String, Rc<PeerArrivals<'a>>>,
    varying_by_provider: HashMap<Arc<str>, Vec<String>>,
}

impl<'a> PeerFlow<'a> {
    fn of(
        tree: &'a ResolvedTree,
        scc_ids: &'a HashMap<Arc<str>, usize>,
        importers: &'a [ImporterProviders],
    ) -> Self {
        let declaring = declaring_packages(tree);
        let mut dependents: HashMap<_, Vec<_>> = HashMap::default();
        let mut providing: HashMap<_, HashSet<_>> = HashMap::default();
        for (pkg_id, edge) in edges_of(tree) {
            dependents
                .entry(&edge.pkg_id)
                .or_default()
                .push(pkg_id);
            for name in provided_names(tree, edge) {
                if declaring.contains_key(name) {
                    providing
                        .entry(name)
                        .or_default()
                        .insert(pkg_id);
                }
            }
        }
        PeerFlow {
            tree,
            scc_ids,
            importers,
            dependents,
            providing,
            declaring,
            demanding_by_peer_name: HashMap::default(),
            arrivals_by_peer_name: HashMap::default(),
            varying_by_provider: HashMap::default(),
        }
    }

    fn declared_peer_names(&self) -> Vec<String> {
        self.declaring
            .keys()
            .map(ToString::to_string)
            .collect()
    }

    pub(super) fn cut_targets(&self) -> Vec<&'a Arc<str>> {
        let targets: HashSet<_> = edges_of(self.tree)
            .filter(|(pkg_id, edge)| self.is_cut(pkg_id, edge))
            .map(|(_, edge)| &edge.pkg_id)
            .collect();
        targets.into_iter().collect()
    }

    pub(super) fn is_cut(&self, pkg_id: &Arc<str>, edge: &ChildEdge) -> bool {
        Walker::cuts_cycle_edge(self.scc_ids, pkg_id, &edge.pkg_id)
    }

    /// What `target` requires of a peer that its cut edges see different
    /// providers for.
    fn varying_requirement(
        &mut self,
        peer_name: &str,
        target: &'a Arc<str>,
    ) -> Option<MissingPeerInfo> {
        let arrivals = self.arrivals(peer_name);
        let arrival = arrivals.through_cut_edges.get(target)?;
        if self.varies(arrival) { self.requirement(peer_name, target, &arrivals) } else { None }
    }

    /// Whether `arrival` is more than one provider, or a provider whose own
    /// peers vary.
    fn varies(&mut self, arrival: &Arrival) -> bool {
        match arrival {
            Arrival::Many => true,
            Arrival::One(Some(provider)) => provider
                .pkg_id()
                .is_some_and(|pkg_id| self.has_varying_peers(pkg_id)),
            Arrival::One(None) | Arrival::Unreached => false,
        }
    }

    /// Whether the peers of a provider vary. Providers that are peers of each
    /// other end the search at the one it started from.
    fn has_varying_peers(&mut self, pkg_id: &Arc<str>) -> bool {
        if let Some(names) = self.varying_by_provider.get(pkg_id) {
            return !names.is_empty();
        }
        self.varying_by_provider.insert(Arc::clone(pkg_id), Vec::new());
        let mut names = self.declared_peer_names();
        names.retain(|name| {
            let arrival = self.arrivals(name).at(pkg_id);
            self.varies(&arrival)
        });
        let has_varying_peers = !names.is_empty();
        self.varying_by_provider.insert(Arc::clone(pkg_id), names);
        has_varying_peers
    }

    /// The varying peers of every package that provides one of `names`, or a
    /// varying peer of such a package.
    fn varying_peers_of_providers(mut self, names: Vec<String>) -> HashMap<Arc<str>, Vec<String>> {
        let mut pending = names;
        let mut visited = HashSet::default();
        while let Some(name) = pending.pop() {
            if !visited.insert(name.clone()) {
                continue;
            }
            for pkg_id in self.providers_of(&name) {
                if self.has_varying_peers(&pkg_id) {
                    pending.extend(self.varying_by_provider[&pkg_id].iter().cloned());
                }
            }
        }
        self.varying_by_provider.retain(|_, names| !names.is_empty());
        self.varying_by_provider
    }

    fn providers_of(&self, peer_name: &str) -> HashSet<Arc<str>> {
        let importers = self.importers
            .iter()
            .filter_map(|importer| importer.by_peer_name.get(peer_name)?.pkg_id());
        let children = self.providing
            .get(peer_name)
            .into_iter()
            .flatten()
            .flat_map(|pkg_id| self.tree.children_by_id[*pkg_id].iter())
            .filter(|edge| provides(self.tree, edge, peer_name))
            .map(|edge| &edge.pkg_id);
        importers
            .chain(children)
            .cloned()
            .collect()
    }

    /// What the subtree of `target` requires of `peer_name` together.
    fn requirement(
        &self,
        peer_name: &str,
        target: &'a Arc<str>,
        arrivals: &PeerArrivals<'_>,
    ) -> Option<MissingPeerInfo> {
        let mut reached: HashSet<&Arc<str>> = HashSet::default();
        let mut pending = vec![target];
        while let Some(pkg_id) = pending.pop() {
            if !arrivals.demanding.contains(pkg_id) || !reached.insert(pkg_id) {
                continue;
            }
            let edges = self.tree.children_by_id.get(pkg_id);
            pending.extend(
                edges
                    .into_iter()
                    .flat_map(|edges| edges.iter())
                    .map(|edge| &edge.pkg_id),
            );
        }
        let mut reached: Vec<_> = reached.into_iter().collect();
        reached.sort_unstable();
        let mut requirement = HashMap::default();
        for pkg_id in reached {
            let Some(pkg) = self.tree.packages.get(pkg_id) else { continue };
            let Some(peer_dep) = pkg.peer_set.taken().get(peer_name) else { continue };
            let info = MissingPeerInfo {
                range: peer_dep.version.clone(),
                declaring_pkg_id: Arc::clone(pkg_id),
                optional: peer_dep.optional,
                is_behind_cut_edge: true,
            };
            merge_missing_peer_info(&mut requirement, peer_name, &info);
        }
        requirement.remove(peer_name)
    }
}

fn edges_of(tree: &ResolvedTree) -> impl Iterator<Item = (&Arc<str>, &ChildEdge)> {
    tree.children_by_id
        .iter()
        .flat_map(|(pkg_id, edges)| {
            edges
                .iter()
                .map(move |edge| (pkg_id, edge))
        })
        .filter(|(pkg_id, edge)| **pkg_id != edge.pkg_id)
}

/// The peer names a child stands in for: its alias and its real name.
fn provided_names<'a>(tree: &'a ResolvedTree, edge: &'a ChildEdge) -> [&'a str; 2] {
    let alias = edge.alias.as_str();
    [
        alias,
        tree.packages
            .get(&edge.pkg_id)
            .map_or(alias, |pkg| &**pkg.name()),
    ]
}

pub(super) fn provides(tree: &ResolvedTree, edge: &ChildEdge, peer_name: &str) -> bool {
    provided_names(tree, edge).contains(&peer_name)
}

/// The packages that declare each peer.
fn declaring_packages(tree: &ResolvedTree) -> BTreeMap<&str, Vec<&Arc<str>>> {
    let mut declaring: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for pkg in tree.packages.values() {
        for peer_name in pkg.peer_set.taken().keys() {
            declaring
                .entry(peer_name.as_str())
                .or_default()
                .push(&pkg.id);
        }
    }
    declaring
}
