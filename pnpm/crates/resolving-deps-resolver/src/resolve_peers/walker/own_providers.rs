//! Which provider the descendants of a package bind a peer to when the package
//! and one of its ancestors both provide it.

use super::Walker;
use crate::{
    node_id::NodeId,
    resolve_peers::context::{
        ParentPkgInfo,
        ParentRef,
        ParentRefs,
    },
};
use rustc_hash::FxHashSet as HashSet;
use std::{
    collections::BTreeSet,
    sync::Arc,
};

impl Walker<'_> {
    /// Overlay a node's own providers onto the inherited parent context.
    ///
    /// The inherited provider is kept when the node's own one is another copy
    /// of it: the same package, whose peers resolve to the same providers.
    /// Sharing one node lets the walk reuse the subtrees below, which would
    /// otherwise be walked once per copy. A provider that is kept is no longer
    /// only a hoisted one.
    ///
    /// Providers can be peers of each other, so all of them start out as copies
    /// and the ones that are not are sorted out until nothing changes.
    pub(super) fn apply_own_parent_refs(
        &self,
        refs: &mut ParentRefs,
        new_parent_refs: &ParentRefs,
    ) {
        let (mut copies, others): (Vec<_>, Vec<_>) = new_parent_refs
            .iter()
            .partition(|(name, own)| {
                refs.get(*name)
                    .is_some_and(|inherited| self.parent_refs_match(inherited, own))
            });
        refs.extend(cloned(others));
        loop {
            let differing: Vec<_> = copies
                .extract_if(.., |(name, own)| self.binds_other_peers(refs, &refs[*name], own))
                .collect();
            if differing.is_empty() {
                break;
            }
            refs.extend(cloned(differing));
        }
        for (name, _) in copies {
            if let Some(inherited) = refs.get_mut(name) {
                inherited.hoisted_provider = false;
            }
        }
    }

    fn parent_refs_match(&self, current: &ParentRef, new: &ParentRef) -> bool {
        if current.version != new.version || current.alias != new.alias {
            return false;
        }
        let (Some(current_node_id), Some(new_node_id)) =
            (current.node_id.as_ref(), new.node_id.as_ref())
        else {
            return current.node_id == new.node_id;
        };
        current_node_id == new_node_id
            || self
                .pkg_id_of(current_node_id)
                .is_some_and(|pkg_id| self.pkg_id_of(new_node_id) == Some(pkg_id))
    }

    /// Whether a peer that the subtree of `own` takes from above resolves to
    /// another provider in `refs` than where `inherited` is.
    fn binds_other_peers(&self, refs: &ParentRefs, inherited: &ParentRef, own: &ParentRef) -> bool {
        let (Some(inherited_node_id), Some(own_node_id)) =
            (inherited.node_id.as_ref(), own.node_id.as_ref())
        else {
            return false;
        };
        if inherited_node_id == own_node_id {
            return false;
        }
        let Some(inherited_context) = self.caches.parent_pkgs_of_node.get(inherited_node_id) else {
            return false;
        };
        let Some(own_pkg_id) = self.pkg_id_of(own_node_id) else { return false };
        self.peers_of_subtree(own_pkg_id)
            .iter()
            .any(|name| match (refs.get(name), inherited_context.get(name)) {
                (Some(current), Some(inherited)) => !self.is_same_provider(current, inherited),
                (None, None) => false,
                (Some(_), None) | (None, Some(_)) => true,
            })
    }

    fn is_same_provider(&self, current: &ParentRef, inherited: &ParentPkgInfo) -> bool {
        let Some(pkg_id) = &inherited.pkg_id else {
            return inherited.version.as_ref() == Some(&current.version);
        };
        if current.node_id == inherited.node_id {
            return true;
        }
        current.node_id
            .as_ref()
            .and_then(|node_id| self.pkg_id_of(node_id))
            .is_some_and(|current_pkg_id| {
                current_pkg_id == pkg_id && self.peers_of_subtree(pkg_id).is_empty()
            })
    }

    fn pkg_id_of(&self, node_id: &NodeId) -> Option<&Arc<str>> {
        self.tree.dependencies_tree.get(node_id).map(|node| &node.resolved_package_id)
    }

    /// The peers declared by a package and by the packages below it. The ones
    /// a package below resolves inside the subtree are included too.
    fn peers_of_subtree(&self, pkg_id: &Arc<str>) -> Arc<BTreeSet<String>> {
        if let Some(names) = self.caches.peer_providers.peers_of_subtree.borrow().get(pkg_id) {
            return Arc::clone(names);
        }
        let mut names = BTreeSet::new();
        let mut visited = HashSet::default();
        let mut pending = vec![pkg_id];
        while let Some(pkg_id) = pending.pop() {
            if !visited.insert(pkg_id) {
                continue;
            }
            if let Some(pkg) = self.tree.packages.get(pkg_id) {
                names.extend(pkg.peer_set.taken().keys().cloned());
            }
            if let Some(edges) = self.tree.children_by_id.get(pkg_id) {
                pending.extend(edges.iter().map(|edge| &edge.pkg_id));
            }
        }
        let names = Arc::new(names);
        self.caches.peer_providers.peers_of_subtree
            .borrow_mut()
            .insert(Arc::clone(pkg_id), Arc::clone(&names));
        names
    }
}

fn cloned(providers: Vec<(&String, &ParentRef)>) -> impl Iterator<Item = (String, ParentRef)> {
    providers
        .into_iter()
        .map(|(name, provider)| (name.clone(), provider.clone()))
}
