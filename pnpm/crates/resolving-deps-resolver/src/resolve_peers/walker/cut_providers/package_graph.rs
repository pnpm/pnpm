//! The packages of a workspace, the edges between them, and which of those the
//! walk cuts.

use super::{
    Provider,
    peer_arrivals::Arrival,
};
use crate::{
    resolve_peers::walker::Walker,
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
    sync::Arc,
};

#[derive(Clone, Copy)]
pub(super) struct PackageGraph<'a> {
    pub(super) tree: &'a ResolvedTree,
    pub(super) scc_ids: &'a HashMap<Arc<str>, usize>,
}

/// What the children of a package provide for one peer.
#[derive(Default)]
pub(super) struct ChildProviders {
    /// Seen by all children.
    pub(super) kept: Arrival,
    /// Seen through the cut edges. A provider behind a cut edge is seen through
    /// the other cut edges only.
    pub(super) cut: Arrival,
}

impl<'a> PackageGraph<'a> {
    pub(super) fn children_of(self, pkg_id: &Arc<str>) -> &'a [ChildEdge] {
        self.tree.children_by_id
            .get(pkg_id)
            .map(|edges| &edges[..])
            .unwrap_or_default()
    }

    /// The edges between different packages.
    pub(super) fn edges(self) -> impl Iterator<Item = (&'a Arc<str>, &'a ChildEdge)> {
        self.tree.children_by_id
            .iter()
            .flat_map(|(pkg_id, edges)| {
                edges
                    .iter()
                    .map(move |edge| (pkg_id, edge))
            })
            .filter(|(pkg_id, edge)| **pkg_id != edge.pkg_id)
    }

    pub(super) fn cut_targets(self) -> Vec<&'a Arc<str>> {
        let targets: HashSet<_> = self
            .edges()
            .filter(|(pkg_id, edge)| self.is_cut(pkg_id, edge))
            .map(|(_, edge)| &edge.pkg_id)
            .collect();
        targets.into_iter().collect()
    }

    pub(super) fn is_cut(self, pkg_id: &Arc<str>, edge: &ChildEdge) -> bool {
        Walker::cuts_cycle_edge(self.scc_ids, pkg_id, &edge.pkg_id)
    }

    /// The packages that declare each peer.
    pub(super) fn declaring_packages(self) -> BTreeMap<&'a str, Vec<&'a Arc<str>>> {
        let mut declaring: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for pkg in self.tree.packages.values() {
            for peer_name in pkg.peer_set.taken().keys() {
                declaring
                    .entry(peer_name.as_str())
                    .or_default()
                    .push(&pkg.id);
            }
        }
        declaring
    }

    /// The peer names a child stands in for: its alias and its real name.
    pub(super) fn provided_names(self, edge: &'a ChildEdge) -> [&'a str; 2] {
        let alias = edge.alias.as_str();
        [
            alias,
            self.tree.packages
                .get(&edge.pkg_id)
                .map_or(alias, |pkg| &**pkg.name()),
        ]
    }

    pub(super) fn provides(self, edge: &'a ChildEdge, peer_name: &str) -> bool {
        self.provided_names(edge).contains(&peer_name)
    }

    pub(super) fn child_providers(self, pkg_id: &Arc<str>, peer_name: &str) -> ChildProviders {
        let mut providers = ChildProviders::default();
        for edge in self.children_of(pkg_id) {
            if !self.provides(edge, peer_name) {
                continue;
            }
            let provider = Arrival::One(Some(Provider::package(&edge.pkg_id)));
            providers.cut.join(&provider);
            if !self.is_cut(pkg_id, edge) {
                providers.kept.join(&provider);
            }
        }
        providers
    }
}
