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
    /// one of the project's own dependencies, or to a directory it links.
    pub(super) fn check_tools_take_no_peers(self) -> Result<(), ToolError> {
        let Some(snapshots) = self.lockfile.snapshots.as_ref() else { return Ok(()) };
        let scope = self.scope();
        for (tool, key) in direct_tools(self.importer) {
            for package in reached_from([key], snapshots) {
                let taken = peer_edges(self.lockfile, snapshots, &package)
                    .find(|(peer, target)| takes_from_project(&scope, peer, target));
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
        let scope = self.scope();
        if scope.values().all(|provider| provider.tool.is_none()) {
            return Ok(());
        }
        let roots = regular_dependencies(self.importer).map(|(_, key)| key);
        for package in reached_from(roots, snapshots) {
            let tool = peer_edges(self.lockfile, snapshots, &package)
                .find_map(|(peer, target)| {
                    let PeerTarget::Snapshot(target) = target else { return None };
                    let provider = scope.get(&peer.to_string())?;
                    if provider.key == target { provider.tool } else { None }
                });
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

    /// The providers of the project's peers by name: the workspace root's,
    /// replaced by the project's own of the same name.
    fn scope(self) -> HashMap<String, Provider<'l>> {
        let mut scope = self.root.map(importer_scope).unwrap_or_default();
        scope.extend(importer_scope(self.importer));
        scope
    }
}

/// Whether the peer `peer` resolving to `target` is one the project
/// provides: a regular dependency of the project under that name, or a
/// directory of the workspace.
fn takes_from_project(
    scope: &HashMap<String, Provider<'_>>,
    peer: &PkgName,
    target: &PeerTarget,
) -> bool {
    match target {
        PeerTarget::Link => true,
        PeerTarget::Snapshot(target) => scope
            .get(&peer.to_string())
            .is_some_and(|provider| provider.tool.is_none() && &provider.key == target),
    }
}

/// A direct dependency a peer can resolve to.
struct Provider<'l> {
    key: PackageKey,
    /// The alias of a tool, `None` for a regular dependency.
    tool: Option<&'l PkgName>,
}

/// What a peer edge resolves to.
enum PeerTarget {
    Snapshot(PackageKey),
    /// A directory of the workspace, which only the project can provide.
    Link,
}

/// The importer's direct dependencies by the names they provide a peer
/// under, as the resolver indexes them: each alias, then the package name
/// of an `npm:` alias where no alias takes it, the newest of several.
fn importer_scope(importer: &ProjectSnapshot) -> HashMap<String, Provider<'_>> {
    let tools: HashSet<&PkgName> = importer
        .tools()
        .map(|(alias, _)| alias)
        .collect();
    let dependencies: Vec<(&PkgName, PackageKey)> =
        [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional]
            .into_iter()
            .flat_map(|group| {
                importer
                    .get_map_by_group(group)
                    .into_iter()
                    .flatten()
            })
            .filter_map(|(alias, spec)| Some((alias, spec.version.resolved_key(alias)?)))
            .collect();
    let mut scope = HashMap::new();
    for (alias, key) in &dependencies {
        let tool = tools.contains(alias).then_some(*alias);
        scope.insert(alias.to_string(), Provider { key: key.clone(), tool });
    }
    let aliases: HashSet<String> = scope.keys().cloned().collect();
    for (alias, key) in dependencies {
        let name = key.name.to_string();
        if aliases.contains(&name) {
            continue;
        }
        let provider = Provider { tool: tools.contains(alias).then_some(alias), key };
        if scope.get(&name).is_none_or(|existing| is_newer(&provider.key, &existing.key)) {
            scope.insert(name, provider);
        }
    }
    scope
}

/// Whether `key` is a newer version than `other`. Of several `npm:` aliases
/// of a package, the resolver takes the newest as that package's provider.
fn is_newer(key: &PackageKey, other: &PackageKey) -> bool {
    let version =
        |key: &PackageKey| node_semver::Version::parse(key.suffix.version().to_string()).ok();
    match (version(key), version(other)) {
        (Some(version), Some(other)) => version > other,
        _ => false,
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

/// The peer dependencies of the snapshot `key`, with what each resolves to.
fn peer_edges<'s>(
    lockfile: &Lockfile,
    snapshots: &'s HashMap<PackageKey, SnapshotEntry>,
    key: &PackageKey,
) -> impl Iterator<Item = (&'s PkgName, PeerTarget)> {
    let peers = lockfile.packages
        .as_ref()
        .and_then(|packages| packages.get(&key.without_peer()))
        .and_then(|package| package.peer_dependencies.as_ref());
    snapshots
        .get(key)
        .into_iter()
        .flat_map(|snapshot| {
            snapshot.dependencies
                .iter()
                .chain(snapshot.optional_dependencies.iter())
                .flatten()
        })
        .filter(move |(alias, _)| peers.is_some_and(|peers| peers.contains_key(&alias.to_string())))
        .filter_map(|(alias, dep_ref)| {
            let target = match dep_ref.resolve(alias) {
                Some(target) => PeerTarget::Snapshot(target),
                None => dep_ref.as_link_target().map(|_| PeerTarget::Link)?,
            };
            Some((alias, target))
        })
}

fn children(snapshot: &SnapshotEntry) -> impl Iterator<Item = (&PkgName, PackageKey)> {
    snapshot.dependencies
        .iter()
        .chain(snapshot.optional_dependencies.iter())
        .flatten()
        .filter_map(|(alias, dep_ref)| Some((alias, dep_ref.resolve(alias)?)))
}
