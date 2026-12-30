//! The peer issues of the occurrences behind cut edges, and which importers
//! have them.

use super::{
    BadPeerSummary,
    NodeOutput,
    NodeWalkContext,
    Walker,
};
use crate::{
    dependencies_graph::{
        MissingPeer,
        ParentChain,
        PeerDependencyIssues,
    },
    node_id::NodeId,
    resolve_peers::context::SharedChain,
};
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::sync::Arc;

pub(super) struct CutTargetIssues {
    missing: HashMap<String, Vec<MissingPeer>>,
    bad: Option<Arc<BadPeerSummary>>,
    /// How many packages above the target the parent chains start with.
    ancestor_count: usize,
}

impl CutTargetIssues {
    /// The issues of the included peers, as an importer sees them that reaches
    /// the target below `ancestors`.
    fn below(
        &self,
        ancestors: &SharedChain<Arc<str>>,
        is_included: impl Fn(&str) -> bool,
        mut unreported: impl FnMut(&NodeId, &str) -> bool,
    ) -> PeerDependencyIssues {
        let mut issues = PeerDependencyIssues::default();
        for (name, missing) in &self.missing {
            if !is_included(name) {
                continue;
            }
            let mut missing = missing.clone();
            for issue in &mut missing {
                let ParentChain(chain) = &mut issue.parents;
                *chain = chain
                    .to_root_vec()
                    .into_iter()
                    .skip(self.ancestor_count)
                    .fold(ancestors.clone(), |rebased, name| rebased.pushed(name));
            }
            issues.missing.insert(name.clone(), missing);
        }
        if let Some(bad) = &self.bad {
            bad.report(ancestors, &mut issues, &mut HashSet::default(), &mut |owner, name| {
                is_included(name) && unreported(owner, name)
            });
        }
        issues
    }
}

impl Walker<'_> {
    /// Resolve an occurrence of a back-edge target. Its issues are kept
    /// apart: only the importers without another position for the target
    /// report them, see [`Self::publish_cut_only_issues`].
    pub(super) fn resolve_canonical_node(
        &mut self,
        node_id: &NodeId,
        walk: &NodeWalkContext<'_>,
    ) -> NodeOutput {
        let importer_missing = std::mem::take(&mut self.output.issues.missing);
        let output = self.resolve_node(node_id, walk);
        let missing = std::mem::replace(&mut self.output.issues.missing, importer_missing);
        let bad = output.bad_peers.clone();
        if !missing.is_empty() || bad.is_some() {
            let ancestor_count = walk.chain_names.iter().count();
            self.traversal.cut_targets.issues.insert(
                node_id.clone(),
                CutTargetIssues { missing, bad, ancestor_count },
            );
        }
        output
    }

    /// Report the issues of the planned targets for the importer being
    /// walked, whichever importer's walk resolved them.
    pub(in super::super) fn publish_cut_only_issues(&mut self) {
        let planned = std::mem::take(&mut self.traversal.cut_targets.planned);
        // The provider filter can include different peers of one node at different targets.
        let mut reported = HashSet::default();
        for target in &planned.targets {
            let ancestors = planned.ancestors_of(target);
            let PeerDependencyIssues { missing, bad } =
                self.cut_only_issues(target, &ancestors, |owner, name| {
                    !self.output.reported_bad_peers.contains(owner)
                        && reported.insert((owner.clone(), name.to_string()))
                });
            for (peer_name, missing) in missing {
                self.output.issues.missing
                    .entry(peer_name)
                    .or_default()
                    .extend(missing);
            }
            for (peer_name, bad) in bad {
                self.output.issues.bad
                    .entry(peer_name)
                    .or_default()
                    .extend(bad);
            }
        }
    }

    /// The issues of `target` below `ancestors` from occurrences that share the peer's provider.
    fn cut_only_issues(
        &self,
        target: &Arc<str>,
        ancestors: &[&Arc<str>],
        mut unreported: impl FnMut(&NodeId, &str) -> bool,
    ) -> PeerDependencyIssues {
        let chain = ancestors
            .iter()
            .fold(SharedChain::default(), |chain, pkg_id| {
                chain.pushed(Arc::clone(self.tree.packages[*pkg_id].name()))
            });
        let state = &self.traversal.cut_targets;
        let mut found = PeerDependencyIssues::default();
        for (providers, node_id) in self.backedge_nodes_of(target) {
            let Some(issues) = state.issues.get(node_id) else { continue };
            let is_shared = |peer_name: &str| {
                state.placed.contains(node_id)
                    || providers.by_peer_name
                        .get(peer_name)
                        .is_none_or(|provider| {
                            provider.as_ref() == state.providers.provider_at(target, peer_name)
                        })
            };
            let PeerDependencyIssues { missing, bad } =
                issues.below(&chain, is_shared, &mut unreported);
            extend_issues(&mut found.missing, missing);
            extend_issues(&mut found.bad, bad);
        }
        found
    }
}

fn extend_issues<Issue: PartialEq>(
    issues_by_peer: &mut HashMap<String, Vec<Issue>>,
    found: HashMap<String, Vec<Issue>>,
) {
    for (peer_name, found) in found {
        let issues = issues_by_peer.entry(peer_name).or_default();
        for issue in found {
            if !issues.contains(&issue) {
                issues.push(issue);
            }
        }
    }
}
