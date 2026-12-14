//! The peer dependencies between a project's tools and its other packages.
//!
//! A package resolves a peer from its own dependencies only when no ancestor
//! provides it, so a peer that resolves to one of the project's own direct
//! dependencies came from the project. Under `resolvePeersFromWorkspaceRoot`
//! the workspace root's direct dependencies provide peers to every project.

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

/// One project of the lockfile, with the workspace root's importer when it
/// is another project.
#[derive(Clone, Copy)]
pub(super) struct Project<'l> {
    pub(super) id: &'l str,
    pub(super) importer: &'l ProjectSnapshot,
    pub(super) root: Option<&'l ProjectSnapshot>,
    pub(super) lockfile: &'l Lockfile,
}

impl<'l> Project<'l> {
    /// Fail when a package of a tool's tree resolves a peer dependency to
    /// one of the project's own dependencies.
    pub(super) fn check_tools_take_no_peers(self) -> Result<(), ToolError> {
        let Some(snapshots) = self.lockfile.snapshots.as_ref() else { return Ok(()) };
        let providers: HashMap<PackageKey, &PkgName> = self
            .importers()
            .flat_map(regular_dependencies)
            .map(|(alias, key)| (key, alias))
            .collect();
        for (tool, key) in direct_tools(self.importer) {
            for package in reached_from([key], snapshots) {
                let taken = peer_edges(self.lockfile, snapshots, &package)
                    .find(|(peer, target)| providers.get(target) == Some(peer));
                if let Some((peer, _)) = taken {
                    return Err(ToolError::NeedsPeers {
                        alias: tool.to_string(),
                        project: self.id.to_string(),
                        peer: peer.to_string(),
                    });
                }
            }
        }
        Ok(())
    }

    /// Fail when a package that the project reaches through its dependencies
    /// other than tools resolves a peer dependency to a tool the project or
    /// the workspace root lists.
    pub(super) fn check_tools_are_no_peers(self) -> Result<(), ToolError> {
        let Some(snapshots) = self.lockfile.snapshots.as_ref() else { return Ok(()) };
        let tools: HashMap<PackageKey, &PkgName> = self
            .importers()
            .flat_map(direct_tools)
            .map(|(alias, key)| (key, alias))
            .collect();
        if tools.is_empty() {
            return Ok(());
        }
        let roots = regular_dependencies(self.importer).map(|(_, key)| key);
        for package in reached_from(roots, snapshots) {
            let tool = peer_edges(self.lockfile, snapshots, &package)
                .find_map(|(_, target)| tools.get(&target).copied());
            if let Some(alias) = tool {
                return Err(ToolError::IsPeer {
                    alias: alias.to_string(),
                    project: self.id.to_string(),
                    dependent: package.to_string(),
                });
            }
        }
        Ok(())
    }

    fn importers(self) -> impl Iterator<Item = &'l ProjectSnapshot> {
        std::iter::once(self.importer).chain(self.root)
    }
}

/// The importer's direct dependencies that are tools, by resolved key.
fn direct_tools(importer: &ProjectSnapshot) -> impl Iterator<Item = (&PkgName, PackageKey)> {
    importer
        .tools()
        .filter_map(|(alias, spec)| Some((alias, spec.version.resolved_key(alias)?)))
}

/// The importer's direct dependencies other than its tools, by resolved key.
fn regular_dependencies(
    importer: &ProjectSnapshot,
) -> impl Iterator<Item = (&PkgName, PackageKey)> {
    [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional]
        .into_iter()
        .flat_map(move |group| {
            importer
                .get_map_by_group(group)
                .into_iter()
                .flatten()
                .filter(move |(alias, spec)| !importer.is_tool(group, alias, spec))
        })
        .filter_map(|(alias, spec)| Some((alias, spec.version.resolved_key(alias)?)))
}

/// Every snapshot `roots` reach, themselves included.
fn reached_from(
    roots: impl IntoIterator<Item = PackageKey>,
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
) -> HashSet<PackageKey> {
    let mut pending: Vec<PackageKey> = roots.into_iter().collect();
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

/// The peer dependencies of the snapshot `key`, with the snapshot each
/// resolves to.
fn peer_edges<'s>(
    lockfile: &Lockfile,
    snapshots: &'s HashMap<PackageKey, SnapshotEntry>,
    key: &PackageKey,
) -> impl Iterator<Item = (&'s PkgName, PackageKey)> {
    let peers = lockfile.packages
        .as_ref()
        .and_then(|packages| packages.get(&key.without_peer()))
        .and_then(|package| package.peer_dependencies.as_ref());
    snapshots
        .get(key)
        .into_iter()
        .flat_map(children)
        .filter(move |(alias, _)| peers.is_some_and(|peers| peers.contains_key(&alias.to_string())))
}

fn children(snapshot: &SnapshotEntry) -> impl Iterator<Item = (&PkgName, PackageKey)> {
    snapshot.dependencies
        .iter()
        .chain(snapshot.optional_dependencies.iter())
        .flatten()
        .filter_map(|(alias, dep_ref)| Some((alias, dep_ref.resolve(alias)?)))
}
