//! Classify every depPath in a lockfile as dev-only, prod-only, or
//! both. Rust counterpart of `@pnpm/lockfile.detect-dep-types`.

use std::collections::{
    HashMap,
    HashSet,
};

use pnpm_lockfile::{
    Lockfile,
    PeerSatisfactionEdges,
    PkgNameVerPeer,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepType {
    DevOnly,
    DevAndProd,
    ProdOnly,
}

pub type DepTypes = HashMap<PkgNameVerPeer, DepType>;

/// A peer-satisfaction edge in `peer_edges` does not make its target a
/// dependency of the dependent's type: a devDependency that only satisfies a
/// production package's optional peer is dev-only.
#[must_use]
pub fn detect_dep_types(lockfile: &Lockfile, peer_edges: &PeerSatisfactionEdges) -> DepTypes {
    let group_dep_paths = |group: fn(
        &pnpm_lockfile::ProjectSnapshot,
    ) -> Option<&pnpm_lockfile::ResolvedDependencyMap>| {
        lockfile.importers
            .values()
            .filter_map(group)
            .flat_map(|deps| {
                deps.iter()
                    .filter_map(|(alias, spec)| spec.version.resolved_key(alias))
            })
            .collect::<Vec<_>>()
    };

    let dev_dep_paths = group_dep_paths(|importer| importer.dev_dependencies.as_ref());
    let mut prod_dep_paths =
        group_dep_paths(|importer| importer.optional_dependencies.as_ref());
    prod_dep_paths.extend(group_dep_paths(|importer| importer.dependencies.as_ref()));

    let mut dep_types = DepTypes::new();
    for dep_path in reachable_snapshots(lockfile, peer_edges, dev_dep_paths) {
        dep_types.insert(dep_path, DepType::DevOnly);
    }
    for dep_path in reachable_snapshots(lockfile, peer_edges, prod_dep_paths) {
        record_prod_reach(&mut dep_types, dep_path);
    }
    dep_types
}

/// Every package with a snapshot that `pending` reaches, however long the
/// path to it, each once.
fn reachable_snapshots(
    lockfile: &Lockfile,
    peer_edges: &PeerSatisfactionEdges,
    mut pending: Vec<PkgNameVerPeer>,
) -> Vec<PkgNameVerPeer> {
    let mut walked = HashSet::new();
    let mut reached = Vec::new();
    while let Some(dep_path) = pending.pop() {
        if !walked.insert(dep_path.clone()) {
            continue;
        }
        let Some(snapshot) = lockfile.snapshots
            .as_ref()
            .and_then(|snapshots| snapshots.get(&dep_path))
        else {
            continue;
        };
        pending.extend(
            peer_edges
                .followed_entries(&dep_path, snapshot, true)
                .filter_map(|(alias, dep_ref)| dep_ref.resolve(alias)),
        );
        reached.push(dep_path);
    }
    reached
}

/// Widen the type of a package a production dependency reaches. A package
/// reached both ways is `DevAndProd`.
fn record_prod_reach(dep_types: &mut DepTypes, dep_path: PkgNameVerPeer) {
    dep_types
        .entry(dep_path)
        .and_modify(|dep_type| {
            if *dep_type == DepType::DevOnly {
                *dep_type = DepType::DevAndProd;
            }
        })
        .or_insert(DepType::ProdOnly);
}

#[cfg(test)]
mod tests;
