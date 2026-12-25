//! Which cut targets the projects of a workspace see different peers for.

use super::{
    ImporterProviders,
    Provider,
    varying_peers::PeerFlow,
};
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::sync::Arc;

impl<'a> PeerFlow<'a> {
    /// The targets of the cut edges in every cycle that takes a peer from
    /// above which the importers see different providers for. The importers
    /// can share one occurrence of each of the others.
    pub(super) fn targets_of_differing_importers(&mut self) -> Vec<&'a Arc<str>> {
        let differing_directly = self.names_provided_differently();
        let mut targets_by_scc: HashMap<usize, Vec<&'a Arc<str>>> = HashMap::default();
        for target in self.graph.cut_targets() {
            targets_by_scc
                .entry(self.graph.scc_ids[target])
                .or_default()
                .push(target);
        }
        let mut found = Vec::new();
        for targets in targets_by_scc.into_values() {
            if self.is_cancelled() {
                break;
            }
            let reaching = self.importers_reaching(targets[0]);
            let is_seen_differently = targets
                .iter()
                .any(|target| self.is_seen_differently(target, &reaching, &differing_directly));
            if is_seen_differently {
                found.extend(targets);
            }
        }
        found
    }

    fn names_provided_differently(&self) -> Vec<&'a str> {
        let Some((first, others)) = self.importers.split_first() else { return Vec::new() };
        self.declaring
            .keys()
            .copied()
            .filter(|name| {
                others
                    .iter()
                    .any(|other| {
                        other.by_peer_name.get(*name) != first.by_peer_name.get(*name)
                    })
            })
            .collect()
    }

    fn importers_reaching(&self, target: &'a Arc<str>) -> Vec<&'a ImporterProviders> {
        let mut dependents = HashSet::default();
        let mut pending = vec![target];
        while let Some(pkg_id) = pending.pop() {
            if dependents.insert(pkg_id) {
                pending.extend(
                    self.dependents
                        .get(pkg_id)
                        .into_iter()
                        .flatten(),
                );
            }
        }
        self.importers
            .iter()
            .filter(|importer| {
                importer.direct_pkg_ids
                    .iter()
                    .any(|pkg_id| dependents.contains(pkg_id))
            })
            .collect()
    }

    /// Whether `importers` see different packages for a peer `target` takes
    /// from above, or the same package with a peer of its own that differs.
    fn is_seen_differently(
        &mut self,
        target: &Arc<str>,
        importers: &[&'a ImporterProviders],
        differing_directly: &[&'a str],
    ) -> bool {
        let Some((first, others)) = importers.split_first() else { return false };
        let mut differing = names_differing_on_the_way(target, importers, differing_directly);
        if differing.is_empty() {
            return false;
        }
        let names: Vec<&str> = self.declaring.keys().copied().collect();
        let taken: Vec<&str> = names
            .iter()
            .copied()
            .filter(|name| self.demanding(name).contains(target))
            .collect();
        if taken
            .iter()
            .any(|name| {
                others
                    .iter()
                    .any(|other| other.provider_at(target, name) != first.provider_at(target, name))
            })
        {
            return true;
        }
        let mut shared = names;
        shared.retain(|name| !differing.contains(name));
        let mut next = 0;
        while let Some(&name) = differing.get(next) {
            let demanding = self.demanding(name);
            let takes_it = |provider: &Provider| {
                provider
                    .pkg_id()
                    .is_some_and(|pkg_id| demanding.contains(pkg_id))
            };
            if taken
                .iter()
                .filter_map(|name| first.provider_at(target, name))
                .any(takes_it)
            {
                return true;
            }
            differing.extend(shared.extract_if(.., |shared_name| {
                first
                    .providers_down_to(target, shared_name)
                    .into_iter()
                    .any(takes_it)
            }));
            next += 1;
        }
        false
    }
}

/// The peers `importers` see different packages for at `target`, or on the way
/// to it. A provider from above can take one that a package below it hides.
fn names_differing_on_the_way<'a>(
    target: &str,
    importers: &[&'a ImporterProviders],
    differing_directly: &[&'a str],
) -> Vec<&'a str> {
    let Some((first, others)) = importers.split_first() else { return Vec::new() };
    let on_routes = importers
        .iter()
        .filter_map(|importer| importer.providers_on_route.get(target))
        .map(HashMap::keys)
        .flat_map(|names| names.map(String::as_str));
    let mut names: HashSet<&str> = differing_directly
        .iter()
        .copied()
        .chain(on_routes)
        .collect();
    names.retain(|name| {
        let of_first = first.providers_down_to(target, name);
        others
            .iter()
            .any(|other| other.providers_down_to(target, name) != of_first)
    });
    names.into_iter().collect()
}
