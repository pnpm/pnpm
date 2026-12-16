//! The peer dependencies between a project's tools and its other packages.
//!
//! The checks read snapshots, not names: a peer edge resolves to a snapshot,
//! and a snapshot a package reaches through regular dependencies is its own.
//! Under `resolvePeersFromWorkspaceRoot` the workspace root's direct
//! dependencies count as the project's too.

use super::ToolError;
use pnpm_lockfile::{
    Lockfile,
    PackageKey,
    PkgName,
    ProjectSnapshot,
    SnapshotEntry,
};
use pnpm_package_manifest::DependencyGroup;
use std::{
    cell::RefCell,
    collections::{
        HashMap,
        HashSet,
    },
};

/// The lockfile's snapshots, with the peer bindings of each snapshot key
/// read once for every check of one install.
pub(super) struct PeerGraph<'l> {
    lockfile: &'l Lockfile,
    snapshots: &'l HashMap<PackageKey, SnapshotEntry>,
    bound: RefCell<HashMap<PackageKey, pnpm_lockfile::BoundProviders>>,
}

impl<'l> PeerGraph<'l> {
    /// None when the lockfile has no snapshots, so no package takes a peer.
    pub(super) fn new(lockfile: &'l Lockfile) -> Option<Self> {
        Some(Self { lockfile, snapshots: lockfile.snapshots.as_ref()?, bound: RefCell::default() })
    }
}

/// One project of the lockfile, with the workspace root's importer when it
/// is another project.
#[derive(Clone, Copy)]
pub(super) struct Project<'l> {
    pub(super) id: &'l str,
    pub(super) importer: &'l ProjectSnapshot,
    pub(super) root: Option<&'l ProjectSnapshot>,
    pub(super) graph: &'l PeerGraph<'l>,
}

impl<'l> Project<'l> {
    /// Fail when a package of a tool's tree resolves a peer dependency to a
    /// directory the project links, or to a snapshot of the project's own
    /// dependencies that the tool's tree does not hold as a regular
    /// dependency.
    pub(super) fn check_tools_take_no_peers(self) -> Result<(), ToolError> {
        let graph = self.graph;
        let project: HashSet<PackageKey> = self
            .importers()
            .flat_map(regular_dependencies)
            .map(|(_, key)| key)
            .collect();
        for (tool, key) in direct_tools(self.importer) {
            let tree = graph.reached_from([key.clone()]);
            let own = graph.regular_closure([key]);
            let taken = tree
                .iter()
                .flat_map(|package| graph.peer_edges(package))
                .find(|(_, target)| match target {
                    PeerTarget::Link => true,
                    PeerTarget::Snapshot(target) => {
                        project.contains(target) && !own.contains(target)
                    }
                });
            if let Some((peer, _)) = taken {
                return Err(ToolError::NeedsPeers {
                    alias: tool.to_string(),
                    project: self.id.to_string(),
                    peer: peer.to_string(),
                });
            }
        }
        Ok(())
    }

    /// Fail when a package that the project reaches through its dependencies
    /// other than tools resolves a peer dependency to the snapshot of a
    /// [marked tool](marked_tools) of the project or the workspace root,
    /// which the project does not reach as a regular dependency.
    pub(super) fn check_tools_are_no_peers(self) -> Result<(), ToolError> {
        let graph = self.graph;
        let tools: HashMap<PackageKey, &PkgName> = self
            .importers()
            .flat_map(marked_tools)
            .map(|(alias, key)| (key, alias))
            .collect();
        if tools.is_empty() {
            return Ok(());
        }
        let direct: Vec<PackageKey> = self
            .importers()
            .flat_map(regular_dependencies)
            .map(|(_, key)| key)
            .collect();
        let regular = graph.regular_closure(direct);
        let own = graph.reached_from(regular_dependencies(self.importer).map(|(_, key)| key));
        for package in &own {
            let tool = graph
                .peer_edges(package)
                .find_map(|(_, target)| {
                    let PeerTarget::Snapshot(target) = target else { return None };
                    if regular.contains(&target) { None } else { tools.get(&target).copied() }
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

    fn importers(self) -> impl Iterator<Item = &'l ProjectSnapshot> {
        std::iter::once(self.importer).chain(self.root)
    }
}

/// What a peer edge resolves to.
enum PeerTarget {
    Snapshot(PackageKey),
    /// A directory of the workspace, which only the project can provide.
    Link,
}

/// The importer's direct dependencies that are tools, by resolved key.
fn direct_tools(importer: &ProjectSnapshot) -> impl Iterator<Item = (&PkgName, PackageKey)> {
    importer
        .tools()
        .filter_map(|(alias, spec)| Some((alias, spec.version.resolved_key(alias)?)))
}

/// The importer's direct tools that only `dependenciesMeta` makes tools, by
/// resolved key. Such a tool can be installed as a regular dependency, which
/// a tool by its protocol cannot, so another package may take only the
/// latter as a peer.
fn marked_tools(importer: &ProjectSnapshot) -> impl Iterator<Item = (&PkgName, PackageKey)> {
    direct_tools(importer).filter(|(_, key)| !key.suffix.prefix().is_tool())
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

impl<'l> PeerGraph<'l> {
    /// Every snapshot `roots` reach, themselves included.
    fn reached_from(&self, roots: impl IntoIterator<Item = PackageKey>) -> HashSet<PackageKey> {
        let mut pending: Vec<PackageKey> = roots.into_iter().collect();
        let mut reached = HashSet::new();
        while let Some(key) = pending.pop() {
            let Some(snapshot) = self.snapshots.get(&key) else { continue };
            if !reached.insert(key) {
                continue;
            }
            pending.extend(children(snapshot).map(|(_, child)| child));
        }
        reached
    }

    /// The snapshots `roots` reach through dependencies other than peers,
    /// themselves included, which they therefore provide on their own. A
    /// peer edge is not followed, so what a peer reaches does not count.
    fn regular_closure(&self, roots: impl IntoIterator<Item = PackageKey>) -> HashSet<PackageKey> {
        let mut pending: Vec<PackageKey> = roots.into_iter().collect();
        let mut reached = HashSet::new();
        while let Some(key) = pending.pop() {
            let Some(snapshot) = self.snapshots.get(&key) else { continue };
            if reached.contains(&key) {
                continue;
            }
            let regular: Vec<PackageKey> = children(snapshot)
                .filter(|(alias, child)| !self.is_peer_edge(&key, alias, child))
                .map(|(_, child)| child)
                .collect();
            reached.insert(key);
            pending.extend(regular);
        }
        reached
    }

    /// Whether the edge `alias -> child` of `parent` binds a peer of
    /// `parent`: `parent` declares the peer, and its key records the
    /// binding. A package that also depends on its peer keeps that
    /// dependency as an ordinary one when nothing binds it.
    fn is_peer_edge(&self, parent: &PackageKey, alias: &PkgName, child: &PackageKey) -> bool {
        if !self
            .peer_names(parent)
            .is_some_and(|peers| peers.contains_key(&alias.to_string()))
        {
            return false;
        }
        if let Some(bound) = self.bound.borrow().get(parent) {
            return bound.binds(child);
        }
        let bound = pnpm_lockfile::BoundProviders::of_key(self.lockfile.into(), parent);
        let binds = bound.binds(child);
        self.bound.borrow_mut().insert(parent.clone(), bound);
        binds
    }

    /// The peer dependencies of the snapshot `key` that its key binds, with
    /// what each resolves to. A linked directory counts as bound.
    fn peer_edges<'k>(
        &'k self,
        key: &'k PackageKey,
    ) -> impl Iterator<Item = (&'l PkgName, PeerTarget)> + 'k {
        let peers = self.peer_names(key);
        self.snapshots
            .get(key)
            .into_iter()
            .flat_map(|snapshot| {
                snapshot.dependencies
                    .iter()
                    .chain(snapshot.optional_dependencies.iter())
                    .flatten()
            })
            .filter(move |(alias, _)| {
                peers.is_some_and(|peers| peers.contains_key(&alias.to_string()))
            })
            .filter_map(move |(alias, dep_ref)| {
                let target = match dep_ref.resolve(alias) {
                    Some(target) if self.is_peer_edge(key, alias, &target) => {
                        PeerTarget::Snapshot(target)
                    }
                    Some(_) => return None,
                    None => dep_ref.as_link_target().map(|_| PeerTarget::Link)?,
                };
                Some((alias, target))
            })
    }

    fn peer_names(&self, key: &PackageKey) -> Option<&'l HashMap<String, String>> {
        self.lockfile.packages
            .as_ref()?
            .get(&key.without_peer())?
            .peer_dependencies
            .as_ref()
    }
}

fn children(snapshot: &SnapshotEntry) -> impl Iterator<Item = (&PkgName, PackageKey)> {
    snapshot.dependencies
        .iter()
        .chain(snapshot.optional_dependencies.iter())
        .flatten()
        .filter_map(|(alias, dep_ref)| Some((alias, dep_ref.resolve(alias)?)))
}
