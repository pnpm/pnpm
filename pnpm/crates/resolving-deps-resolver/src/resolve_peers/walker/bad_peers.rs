use crate::{
    dependencies_graph::{
        ParentChain,
        PeerDependencyIssue,
        PeerDependencyIssues,
    },
    node_id::NodeId,
    resolve_peers::context::SharedChain,
};
use rustc_hash::FxHashSet as HashSet;
use std::sync::Arc;

/// Only paths to mismatches are retained. The parent chain above a cached
/// subtree belongs to the importer that reaches it.
#[derive(Debug)]
pub(in super::super) struct BadPeerSummary {
    owner: NodeId,
    name: Arc<str>,
    own: Vec<(String, PeerDependencyIssue)>,
    children: Vec<Arc<Self>>,
}

impl BadPeerSummary {
    pub(super) fn for_node(
        owner: &NodeId,
        name: &Arc<str>,
        own: Vec<(String, PeerDependencyIssue)>,
        children: Vec<Arc<Self>>,
    ) -> Option<Arc<Self>> {
        if own.is_empty() && children.is_empty() {
            return None;
        }
        Some(Arc::new(Self { owner: owner.clone(), name: Arc::clone(name), own, children }))
    }

    pub(super) fn report(
        &self,
        ancestors: &SharedChain<Arc<str>>,
        issues: &mut PeerDependencyIssues,
        seen: &mut HashSet<NodeId>,
        include: &mut impl FnMut(&NodeId, &str) -> bool,
    ) {
        // Shared subtrees can have exponentially many paths through a project.
        if !seen.insert(self.owner.clone()) {
            return;
        }
        let chain = ancestors.pushed(Arc::clone(&self.name));
        for child in &self.children {
            child.report(&chain, issues, seen, include);
        }
        for (name, issue) in &self.own {
            if !include(&self.owner, name) {
                continue;
            }
            issues.bad
                .entry(name.clone())
                .or_default()
                .push(PeerDependencyIssue { parents: ParentChain(chain.clone()), ..issue.clone() });
        }
    }
}
