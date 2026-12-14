//! A tool that another package of its project takes as a peer dependency.

use super::ToolError;
use pnpm_lockfile::{
    Lockfile,
    PackageKey,
    PkgName,
    ProjectSnapshot,
    SnapshotEntry,
};
use pnpm_package_manifest::DependencyGroup;
use std::collections::{
    HashMap,
    HashSet,
};

/// Fail when a package that the importer reaches through its dependencies
/// other than tools resolves a peer dependency to one of its tools.
pub(super) fn check_tools_are_no_peers(
    project: &str,
    importer: &ProjectSnapshot,
    lockfile: &Lockfile,
) -> Result<(), ToolError> {
    let tools: HashMap<PackageKey, &PkgName> = importer
        .tools()
        .filter_map(|(alias, spec)| Some((spec.version.resolved_key(alias)?, alias)))
        .collect();
    let Some(snapshots) = lockfile.snapshots
        .as_ref()
        .filter(|_| !tools.is_empty())
    else {
        return Ok(());
    };
    for key in reached_through_dependencies(importer, snapshots) {
        let Some(snapshot) = snapshots.get(&key) else { continue };
        if let Some(alias) = peer_tool(lockfile, (&key, snapshot), &tools) {
            return Err(ToolError::IsPeer {
                alias: alias.to_string(),
                project: project.to_string(),
                dependent: key.to_string(),
            });
        }
    }
    Ok(())
}

/// Every snapshot the importer's dependencies other than its tools reach.
fn reached_through_dependencies(
    importer: &ProjectSnapshot,
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
) -> HashSet<PackageKey> {
    let mut pending: Vec<PackageKey> =
        [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional]
            .into_iter()
            .flat_map(|group| {
                importer
                    .get_map_by_group(group)
                    .into_iter()
                    .flatten()
                    .filter(move |(alias, spec)| !importer.is_tool(group, alias, spec))
            })
            .filter_map(|(alias, spec)| spec.version.resolved_key(alias))
            .collect();
    let mut reached = HashSet::new();
    while let Some(key) = pending.pop() {
        let Some(snapshot) = snapshots.get(&key) else { continue };
        if !reached.insert(key) {
            continue;
        }
        pending.extend(children(snapshot).map(|(_, child)| child));
    }
    reached
}

/// The tool that one of the snapshot's peer dependencies resolves to.
fn peer_tool<'t>(
    lockfile: &Lockfile,
    (key, snapshot): (&PackageKey, &SnapshotEntry),
    tools: &HashMap<PackageKey, &'t PkgName>,
) -> Option<&'t PkgName> {
    let peers = lockfile.packages
        .as_ref()?
        .get(&key.without_peer())?
        .peer_dependencies
        .as_ref()?;
    children(snapshot)
        .filter(|(alias, _)| peers.contains_key(&alias.to_string()))
        .find_map(|(_, child)| tools.get(&child).copied())
}

fn children(snapshot: &SnapshotEntry) -> impl Iterator<Item = (&PkgName, PackageKey)> {
    snapshot.dependencies
        .iter()
        .chain(snapshot.optional_dependencies.iter())
        .flatten()
        .filter_map(|(alias, dep_ref)| Some((alias, dep_ref.resolve(alias)?)))
}
