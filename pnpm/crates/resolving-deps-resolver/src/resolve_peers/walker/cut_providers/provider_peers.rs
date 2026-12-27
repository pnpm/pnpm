//! Which packages that provide a peer take varying peers themselves.

use super::{
    Provider,
    peer_arrivals::Arrival,
    varying_peers::PeerFlow,
};
use rustc_hash::FxHashMap as HashMap;
use std::{
    collections::BTreeSet,
    sync::Arc,
};

/// The providers one search goes through.
#[derive(Default)]
struct ProviderSearch {
    varying: HashMap<Arc<str>, BTreeSet<String>>,
    /// The packages that take a peer from each provider, with its name.
    takers: HashMap<Arc<str>, Vec<(Arc<str>, String)>>,
}

impl ProviderSearch {
    /// A peer varies when the peers of its provider do. Providers can be peers
    /// of each other, so this follows the varying ones up to their takers.
    fn spread(mut self) -> HashMap<Arc<str>, Vec<String>> {
        let mut pending: Vec<Arc<str>> = self.varying
            .iter()
            .filter(|(_, names)| !names.is_empty())
            .map(|(pkg_id, _)| Arc::clone(pkg_id))
            .collect();
        while let Some(pkg_id) = pending.pop() {
            for (taker, name) in self.takers.remove(&pkg_id).unwrap_or_default() {
                self.varying
                    .entry(Arc::clone(&taker))
                    .or_default()
                    .insert(name);
                pending.push(taker);
            }
        }
        self.varying
            .into_iter()
            .map(|(pkg_id, names)| (pkg_id, names.into_iter().collect()))
            .collect()
    }
}

impl PeerFlow<'_> {
    pub(super) fn has_varying_peers(&mut self, pkg_id: &Arc<str>) -> bool {
        if !self.varying_by_provider.contains_key(pkg_id) {
            let found = self.search_providers(pkg_id).spread();
            self.varying_by_provider.extend(found);
        }
        !self.varying_by_provider[pkg_id].is_empty()
    }

    /// Go through `pkg_id`, the providers of its peers, and theirs, up to the
    /// ones an earlier search has settled.
    fn search_providers(&mut self, pkg_id: &Arc<str>) -> ProviderSearch {
        let peer_names = self.declared_peer_names();
        let mut search = ProviderSearch::default();
        let mut pending = vec![Arc::clone(pkg_id)];
        while let Some(pkg_id) = pending.pop() {
            if search.varying.contains_key(&pkg_id) {
                continue;
            }
            let mut varying = BTreeSet::new();
            for name in &peer_names {
                let arrival = self.arrivals(name).at(&pkg_id);
                if self.is_known_to_vary(&arrival) {
                    varying.insert(name.clone());
                } else if let Some(provider) = arrival.provider().and_then(Provider::pkg_id) {
                    search.takers
                        .entry(Arc::clone(provider))
                        .or_default()
                        .push((Arc::clone(&pkg_id), name.clone()));
                    pending.push(Arc::clone(provider));
                }
            }
            search.varying.insert(pkg_id, varying);
        }
        search
    }

    fn is_known_to_vary(&self, arrival: &Arrival) -> bool {
        *arrival == Arrival::Many
            || arrival
                .provider()
                .and_then(Provider::pkg_id)
                .and_then(|pkg_id| self.varying_by_provider.get(pkg_id))
                .is_some_and(|names| !names.is_empty())
    }
}
