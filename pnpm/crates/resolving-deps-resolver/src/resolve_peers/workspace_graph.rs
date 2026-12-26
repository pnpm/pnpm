//! The workspace graph rebuilt with full peer suffixes, before the injected-deps dedupe.

use super::{
    ImporterPeerInput,
    context::importer_relative_link_dep_path,
    finalize::FinalDepPaths,
    walker::Walker,
};
use crate::{
    collapse_guard::collect_unbound_optional_peers,
    dedupe_injected_deps::dedupe_injected_deps,
    dependencies_graph::DependenciesGraph,
    node_id::NodeId,
};
use pnpm_deps_path::DepPath;
use rustc_hash::FxHashMap as HashMap;
use std::{
    collections::BTreeMap,
    path::Path,
};

pub(super) struct FinishedWorkspaceGraph {
    pub(super) graph: DependenciesGraph,
    pub(super) direct_dependencies_by_importer: BTreeMap<String, BTreeMap<String, DepPath>>,
    pub(super) paths_by_node_id: HashMap<NodeId, DepPath>,
}

impl FinishedWorkspaceGraph {
    pub(super) fn dedupe_injected_deps(&mut self, importers: &[&ImporterPeerInput]) {
        let unbound_optional_peers = collect_unbound_optional_peers(
            &self.graph,
            &self.direct_dependencies_by_importer,
            importers
                .iter()
                .map(|importer| (importer.id.as_str(), &importer.rejected_optional_peers)),
        );
        dedupe_injected_deps(
            &mut self.graph,
            &mut self.direct_dependencies_by_importer,
            &importers
                .iter()
                .map(|importer| (importer.id.clone(), importer.root_dir.clone()))
                .collect(),
            &unbound_optional_peers,
        );
    }
}

/// Recompute depPaths with full peer suffixes once, after every importer
/// is walked, then rebuild the graph and re-key each importer's direct
/// deps.
pub(super) fn finish_workspace_graph(
    walker: &mut Walker<'_>,
    importers: &[&ImporterPeerInput],
    lockfile_dir: &Path,
) -> FinishedWorkspaceGraph {
    let paths = walker.build_final_dep_paths();
    let mut graph = walker.build_final_graph(&paths.by_node_id);
    paths.record_bindings(&mut graph);
    let FinalDepPaths { by_node_id: final_dep_paths, .. } = paths;
    let direct_dependencies_by_importer = importers
        .iter()
        .map(|importer| {
            let anchor = crate::link_target::ImporterAnchor::new(&importer.root_dir, lockfile_dir);
            let direct_by_alias = importer.direct
                .iter()
                .map(|dep| {
                    let dep_path = importer_relative_link_dep_path(
                        &walker.final_dep_path_of(&dep.node_id, &final_dep_paths),
                        &anchor,
                        Some(lockfile_dir),
                        Some(&importer.root_dir),
                    );
                    (dep.alias.clone(), dep_path)
                })
                .collect();
            (importer.id.clone(), direct_by_alias)
        })
        .collect();
    FinishedWorkspaceGraph {
        graph,
        direct_dependencies_by_importer,
        paths_by_node_id: walker.final_paths_by_node_id(&final_dep_paths),
    }
}
