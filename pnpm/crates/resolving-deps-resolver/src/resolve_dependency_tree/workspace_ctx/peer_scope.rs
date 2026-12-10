use super::{
    Arc,
    DirectDep,
    HashSet,
    WorkspaceTreeCtx,
    lock_recoverable,
};
use crate::resolved_tree::ChildEdge;
use std::collections::BTreeSet;

impl WorkspaceTreeCtx {
    /// Peer ranges which bind to the importer's provider.
    pub(crate) fn importer_provider_ranges(
        &self,
        direct: &[DirectDep],
        provider: &str,
    ) -> BTreeSet<String> {
        let roots = direct
            .iter()
            .filter(|dep| dep.alias != provider)
            .map(|dep| Arc::clone(&dep.id));
        self.importer_scope_peer_takers(roots, provider)
            .into_iter()
            .map(|(_, range)| range)
            .collect()
    }

    /// The packages reachable from `roots` whose `provider` peer binds to the
    /// importer's provider, each with the range it takes. A dependency that
    /// provides the same alias for its children starts a separate peer scope.
    pub(crate) fn importer_scope_peer_takers(
        &self,
        roots: impl IntoIterator<Item = Arc<str>>,
        provider: &str,
    ) -> Vec<(Arc<str>, String)> {
        let scope = self.reachable_pkg_ids(roots, |edges| {
            edges
                .iter()
                .any(|child| child.alias == provider)
        });
        let packages = lock_recoverable(&self.tree.packages);
        scope
            .into_iter()
            .filter_map(|id| {
                let range = packages
                    .get(&id)?
                    .peer_set
                    .taken()
                    .get(provider)?
                    .version
                    .clone();
                Some((id, range))
            })
            .collect()
    }

    /// Every peer name that a package reachable from `root` takes.
    pub(crate) fn peers_taken_under(&self, root: &Arc<str>) -> BTreeSet<String> {
        let reachable = self.reachable_pkg_ids([Arc::clone(root)], |_| false);
        let packages = lock_recoverable(&self.tree.packages);
        reachable
            .iter()
            .filter_map(|id| packages.get(id))
            .flat_map(|package| package.peer_set.taken().keys().cloned())
            .collect()
    }

    /// The packages reachable from `roots`, without descending below a
    /// package whose children `is_boundary` accepts.
    fn reachable_pkg_ids(
        &self,
        roots: impl IntoIterator<Item = Arc<str>>,
        is_boundary: impl Fn(&[ChildEdge]) -> bool,
    ) -> HashSet<Arc<str>> {
        let mut pending: Vec<_> = roots.into_iter().collect();
        let mut seen = HashSet::default();
        let children = lock_recoverable(&self.children.by_id);
        while let Some(id) = pending.pop() {
            if !seen.insert(Arc::clone(&id)) {
                continue;
            }
            let Some(recorded) = children.get(&*id) else { continue };
            if !is_boundary(&recorded.edges) {
                pending.extend(recorded.edges.iter().map(|child| Arc::clone(&child.pkg_id)));
            }
        }
        seen
    }
}
