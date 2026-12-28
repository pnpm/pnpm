//! The peers the subtree of a package takes from above the package.

use super::Walker;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    collections::BTreeSet,
    sync::Arc,
};

pub(in super::super) type PeerNames = Arc<BTreeSet<String>>;

enum Visit<'a> {
    Enter(&'a Arc<str>),
    Leave(&'a Arc<str>),
}

impl Walker<'_> {
    /// The peers of a package and of the packages below it that no package on
    /// the way provides.
    ///
    /// The first request for a package answers for everything below it too, so
    /// the requests of one walk visit each package once.
    pub(super) fn peers_from_above(&self, pkg_id: &Arc<str>) -> PeerNames {
        let known = &self.caches.peer_providers.peers_from_above;
        if let Some(names) = known.borrow().get(pkg_id) {
            return Arc::clone(names);
        }
        let found = self.find_peers_from_above(pkg_id, &known.borrow());
        let names = Arc::clone(&found[pkg_id]);
        known.borrow_mut().extend(found);
        names
    }

    fn find_peers_from_above(
        &self,
        root: &Arc<str>,
        known: &HashMap<Arc<str>, PeerNames>,
    ) -> HashMap<Arc<str>, PeerNames> {
        let pkg_ids = self.unknown_below(root, known);
        let mut found: HashMap<Arc<str>, PeerNames> = pkg_ids
            .iter()
            .map(|pkg_id| (Arc::clone(pkg_id), PeerNames::default()))
            .collect();
        // Children come first, so only a cycle needs more than one round.
        while self.add_names_of_children(&pkg_ids, known, &mut found) {}
        found
    }

    /// Whether a package in `pkg_ids` takes more peers than `found` has for it.
    fn add_names_of_children(
        &self,
        pkg_ids: &[&Arc<str>],
        known: &HashMap<Arc<str>, PeerNames>,
        found: &mut HashMap<Arc<str>, PeerNames>,
    ) -> bool {
        let mut has_grown = false;
        for pkg_id in pkg_ids {
            let names = self.collect_peers_from_above(pkg_id, |child| {
                found
                    .get(child)
                    .or_else(|| known.get(child))
            });
            if names.len() != found[*pkg_id].len() {
                found.insert(Arc::clone(pkg_id), Arc::new(names));
                has_grown = true;
            }
        }
        has_grown
    }

    /// `root` and the packages below it that are not in `known`, each after its
    /// children.
    fn unknown_below<'a>(
        &'a self,
        root: &'a Arc<str>,
        known: &HashMap<Arc<str>, PeerNames>,
    ) -> Vec<&'a Arc<str>> {
        let mut ordered = Vec::new();
        let mut entered = HashSet::default();
        let mut pending = vec![Visit::Enter(root)];
        while let Some(visit) = pending.pop() {
            let pkg_id = match visit {
                Visit::Leave(pkg_id) => {
                    ordered.push(pkg_id);
                    continue;
                }
                Visit::Enter(pkg_id) => pkg_id,
            };
            if known.contains_key(pkg_id) || !entered.insert(pkg_id) {
                continue;
            }
            pending.push(Visit::Leave(pkg_id));
            if let Some(edges) = self.tree.children_by_id.get(pkg_id) {
                pending.extend(edges.iter().map(|edge| Visit::Enter(&edge.pkg_id)));
            }
        }
        ordered
    }

    fn collect_peers_from_above<'a>(
        &'a self,
        pkg_id: &Arc<str>,
        of_child: impl Fn(&Arc<str>) -> Option<&'a PeerNames>,
    ) -> BTreeSet<String> {
        let own = self.tree.packages
            .get(pkg_id)
            .into_iter()
            .flat_map(|pkg| pkg.peer_set.taken().keys());
        let of_children = self.tree.children_by_id
            .get(pkg_id)
            .into_iter()
            .flat_map(|edges| edges.iter())
            .filter_map(|edge| of_child(&edge.pkg_id))
            .flat_map(|names| names.iter());
        let provided = self.provided_to_children(pkg_id);
        own.chain(of_children)
            .filter(|name| !provided.contains(name.as_str()))
            .cloned()
            .collect()
    }

    /// The peers that a child of `pkg_id` provides to all of them. A child
    /// behind a cut edge does not.
    fn provided_to_children(&self, pkg_id: &Arc<str>) -> HashSet<&str> {
        let Some(edges) = self.tree.children_by_id.get(pkg_id) else { return HashSet::default() };
        let Some(providers) = self.caches.peer_providers.children_by_pkg_id.get(pkg_id) else {
            return HashSet::default();
        };
        let scc_ids = self.canonical_scc();
        let is_kept =
            |index: &usize| !Self::cuts_cycle_edge(&scc_ids, pkg_id, &edges[*index].pkg_id);
        providers.edge_indices_by_name
            .iter()
            .filter(|(_, indices)| indices.iter().any(is_kept))
            .map(|(name, _)| name.as_str())
            .collect()
    }
}
