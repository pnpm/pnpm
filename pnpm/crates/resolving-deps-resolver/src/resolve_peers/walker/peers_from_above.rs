//! The peers the subtree of a package takes from above the package.

use super::Walker;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::sync::Arc;

pub(in super::super) type PeerNames = Arc<HashSet<String>>;

/// The packages whose peers are still to be found.
#[derive(Default)]
struct Unknown<'a> {
    pkg_ids: HashSet<&'a Arc<str>>,
    dependents: HashMap<&'a Arc<str>, Vec<&'a Arc<str>>>,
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
        let names = found
            .get(pkg_id)
            .cloned()
            .unwrap_or_default();
        known.borrow_mut().extend(found);
        names
    }

    /// Pass every peer from the packages that take it up to their dependents.
    /// Each package passes a peer on once, so a cycle costs no more than its
    /// edges for each peer.
    fn find_peers_from_above(
        &self,
        root: &Arc<str>,
        known: &HashMap<Arc<str>, PeerNames>,
    ) -> HashMap<Arc<str>, PeerNames> {
        let unknown = self.unknown_below(root, known);
        let provided: HashMap<_, _> = unknown.pkg_ids
            .iter()
            .map(|&pkg_id| (pkg_id, self.provided_to_children(pkg_id)))
            .collect();
        let mut found: HashMap<_, HashSet<&str>> = unknown.pkg_ids
            .iter()
            .map(|&pkg_id| (pkg_id, HashSet::default()))
            .collect();
        let mut pending = self.peers_to_pass_up(&unknown, known);
        while let Some((pkg_id, name)) = pending.pop() {
            if self.traversal.snapshot_budget.cancel.poll_probe_amortized() {
                break;
            }
            let is_new = !provided[pkg_id].contains(name)
                && found
                    .get_mut(pkg_id)
                    .is_some_and(|names| names.insert(name));
            if is_new && let Some(dependents) = unknown.dependents.get(pkg_id) {
                pending.extend(
                    dependents
                        .iter()
                        .map(|&dependent| (dependent, name)),
                );
            }
        }
        found
            .into_iter()
            .map(|(pkg_id, names)| {
                (
                    Arc::clone(pkg_id),
                    Arc::new(
                        names
                            .into_iter()
                            .map(String::from)
                            .collect(),
                    ),
                )
            })
            .collect()
    }

    /// `root` and the packages below it that are not in `known`.
    fn unknown_below<'a>(
        &'a self,
        root: &'a Arc<str>,
        known: &HashMap<Arc<str>, PeerNames>,
    ) -> Unknown<'a> {
        let mut unknown = Unknown::default();
        let mut pending = vec![root];
        while let Some(pkg_id) = pending.pop() {
            if known.contains_key(pkg_id) || !unknown.pkg_ids.insert(pkg_id) {
                continue;
            }
            let Some(edges) = self.tree.children_by_id.get(pkg_id) else { continue };
            for edge in edges.iter() {
                unknown.dependents
                    .entry(&edge.pkg_id)
                    .or_default()
                    .push(pkg_id);
                pending.push(&edge.pkg_id);
            }
        }
        unknown
    }

    /// The peers that the `unknown` packages declare, and the ones that their
    /// `known` children pass up to them.
    fn peers_to_pass_up<'a>(
        &'a self,
        unknown: &Unknown<'a>,
        known: &'a HashMap<Arc<str>, PeerNames>,
    ) -> Vec<(&'a Arc<str>, &'a str)> {
        let declared = unknown.pkg_ids
            .iter()
            .filter_map(|&pkg_id| Some((pkg_id, self.tree.packages.get(pkg_id)?)))
            .flat_map(|(pkg_id, pkg)| {
                pkg.peer_set
                    .taken()
                    .keys()
                    .map(move |name| (pkg_id, name.as_str()))
            });
        let passed_up = unknown.dependents
            .iter()
            .filter_map(|(child, dependents)| Some((dependents, known.get(*child)?)))
            .flat_map(|(dependents, names)| {
                dependents
                    .iter()
                    .flat_map(|&dependent| {
                        names
                            .iter()
                            .map(move |name| (dependent, name.as_str()))
                    })
            });
        declared.chain(passed_up).collect()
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
