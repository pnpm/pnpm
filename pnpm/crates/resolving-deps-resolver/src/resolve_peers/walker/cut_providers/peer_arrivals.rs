//! Following one peer from what provides it down to the packages that take it
//! from above.

use super::{
    Provider,
    varying_peers::{
        PeerFlow,
        provides,
    },
};
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    rc::Rc,
    sync::Arc,
};

/// What reaches a package for one peer.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) enum Arrival {
    #[default]
    Unreached,
    /// `None` when nothing provides the peer.
    One(Option<Provider>),
    Many,
}

impl Arrival {
    /// Whether `self` changed.
    fn join(&mut self, other: &Arrival) -> bool {
        let joined = match (&*self, other) {
            (_, Arrival::Unreached) => return false,
            (Arrival::Unreached, other) => other.clone(),
            (current, other) if current == other => return false,
            (Arrival::Many, _) => return false,
            _ => Arrival::Many,
        };
        *self = joined;
        true
    }
}

/// What reaches the packages that take one peer from above.
#[derive(Default)]
pub(super) struct PeerArrivals<'a> {
    pub(super) demanding: Rc<HashSet<&'a Arc<str>>>,
    anywhere: HashMap<&'a Arc<str>, Arrival>,
    pub(super) through_cut_edges: HashMap<&'a Arc<str>, Arrival>,
}

impl PeerArrivals<'_> {
    pub(super) fn at(&self, pkg_id: &Arc<str>) -> Arrival {
        self.anywhere
            .get(pkg_id)
            .cloned()
            .unwrap_or_default()
    }
}

impl<'a> PeerFlow<'a> {
    pub(super) fn arrivals(&mut self, peer_name: &str) -> Rc<PeerArrivals<'a>> {
        if let Some(arrivals) = self.arrivals_by_peer_name.get(peer_name) {
            return Rc::clone(arrivals);
        }
        let mut arrivals =
            PeerArrivals { demanding: self.demanding(peer_name), ..PeerArrivals::default() };
        let mut pending: Vec<&'a Arc<str>> = self.providing
            .get(peer_name)
            .into_iter()
            .flatten()
            .copied()
            .collect();
        for importer in self.importers {
            let arrival = Arrival::One(importer.by_peer_name.get(peer_name).cloned());
            for pkg_id in &importer.direct_pkg_ids {
                if arrivals.demanding.contains(pkg_id)
                    && arrivals.anywhere
                        .entry(pkg_id)
                        .or_default()
                        .join(&arrival)
                {
                    pending.push(pkg_id);
                }
            }
        }
        while let Some(pkg_id) = pending.pop() {
            self.pass_to_children(peer_name, pkg_id, &mut arrivals, &mut pending);
        }
        let arrivals = Rc::new(arrivals);
        self.arrivals_by_peer_name.insert(peer_name.to_string(), Rc::clone(&arrivals));
        arrivals
    }

    /// Pass what `pkg_id` provides or inherits on to its children. A provider
    /// behind a cut edge is seen through the other cut edges only.
    fn pass_to_children(
        &self,
        peer_name: &str,
        pkg_id: &'a Arc<str>,
        arrivals: &mut PeerArrivals<'a>,
        pending: &mut Vec<&'a Arc<str>>,
    ) {
        let Some(edges) = self.tree.children_by_id.get(pkg_id) else { return };
        let inherited = arrivals.at(pkg_id);
        let mut kept = Arrival::Unreached;
        let mut cut = Arrival::Unreached;
        for edge in edges.iter().filter(|edge| provides(self.tree, edge, peer_name)) {
            let own = Arrival::One(Some(Provider::package(&edge.pkg_id)));
            cut.join(&own);
            if !self.is_cut(pkg_id, edge) {
                kept.join(&own);
            }
        }
        for edge in edges
            .iter()
            .filter(|edge| arrivals.demanding.contains(&edge.pkg_id))
        {
            let is_cut = self.is_cut(pkg_id, edge);
            let own = if is_cut { &cut } else { &kept };
            let arrival = if *own == Arrival::Unreached { &inherited } else { own };
            if is_cut && edge.pkg_id != *pkg_id {
                arrivals.through_cut_edges
                    .entry(&edge.pkg_id)
                    .or_default()
                    .join(arrival);
            }
            if arrivals.anywhere
                .entry(&edge.pkg_id)
                .or_default()
                .join(arrival)
            {
                pending.push(&edge.pkg_id);
            }
        }
    }

    /// The packages whose subtree takes `peer_name` from above them.
    pub(super) fn demanding(&mut self, peer_name: &str) -> Rc<HashSet<&'a Arc<str>>> {
        if let Some(demanding) = self.demanding_by_peer_name.get(peer_name) {
            return Rc::clone(demanding);
        }
        let demanding = Rc::new(self.find_demanding(peer_name));
        self.demanding_by_peer_name.insert(peer_name.to_string(), Rc::clone(&demanding));
        demanding
    }

    fn find_demanding(&self, peer_name: &str) -> HashSet<&'a Arc<str>> {
        let provides_to_all = |pkg_id: &Arc<str>| {
            self.tree.children_by_id
                .get(pkg_id)
                .is_some_and(|edges| {
                    edges
                        .iter()
                        .any(|edge| {
                            provides(self.tree, edge, peer_name) && !self.is_cut(pkg_id, edge)
                        })
                })
        };
        let mut demanding = HashSet::default();
        let mut pending = self.declaring
            .get(peer_name)
            .cloned()
            .unwrap_or_default();
        while let Some(pkg_id) = pending.pop() {
            if demanding.contains(pkg_id) || provides_to_all(pkg_id) {
                continue;
            }
            demanding.insert(pkg_id);
            pending.extend(
                self.dependents
                    .get(pkg_id)
                    .into_iter()
                    .flatten(),
            );
        }
        demanding
    }
}
