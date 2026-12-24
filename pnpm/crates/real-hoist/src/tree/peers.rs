//! A package's peer names and the providers its key's suffix records.

use crate::HoistOpts;
use indexmap::IndexSet;
use pnpm_lockfile::{
    Lockfile,
    PeerBindings,
    PkgName,
    PkgNameVerPeer,
    SnapshotEntry,
};
use std::{
    collections::{
        BTreeSet,
        HashMap,
        HashSet,
    },
    fmt::Write as _,
    rc::Rc,
};

/// How the hoister sees a package's peers.
pub(crate) struct PeerView {
    /// [`base_peer_names`] without the peers it holds as regular
    /// dependencies (see [`crate::repair`]). Empty when
    /// `auto_install_peers` is on, so the hoister moves freely.
    pub(crate) names: IndexSet<String>,
    /// See [`crate::HoisterTree::auto_installed_peers`].
    pub(crate) auto_installed: IndexSet<String>,
    /// See [`crate::HoisterTree::identity`]. A peer provider held as a
    /// regular dependency is a child the package's other peer variants
    /// lack, so it only shares a directory with variants that hold the
    /// same providers.
    pub(crate) identity: Option<String>,
}

/// The lockfile, with the names it takes a package under another name by.
#[derive(Clone, Copy)]
pub(crate) struct PeerSource<'source> {
    pub(crate) lockfile: &'source Lockfile,
    pub(crate) aliased: &'source AliasedNames,
}

/// Each alias the lockfile's snapshots take a package under that names
/// another package, and each package taken that way. The peer suffix
/// names a provider by its package name, so a peer with one of these
/// names may be bound to a provider of another name.
#[derive(Default)]
pub(crate) struct AliasedNames(HashSet<PkgName>);

impl AliasedNames {
    pub(crate) fn of(lockfile: &Lockfile) -> Self {
        let mut names = HashSet::new();
        let dependencies = lockfile.snapshots
            .iter()
            .flat_map(HashMap::values)
            .flat_map(|snapshot| [&snapshot.dependencies, &snapshot.optional_dependencies])
            .flatten()
            .flatten();
        for (alias, dep_ref) in dependencies {
            let Some(key) = dep_ref.resolve(alias) else { continue };
            if key.name != *alias {
                names.insert(alias.clone());
                names.insert(key.name);
            }
        }
        AliasedNames(names)
    }

    fn contains(&self, name: &str) -> bool {
        PkgName::parse(name).is_ok_and(|name| self.0.contains(&name))
    }
}

pub(crate) fn peer_view(
    dep_key: &PkgNameVerPeer,
    snapshot: &SnapshotEntry,
    source: PeerSource<'_>,
    opts: &HoistOpts,
    regular: Option<&BTreeSet<String>>,
) -> PeerView {
    if opts.auto_install_peers {
        let auto_installed = if opts.hoisting_limits.is_empty() {
            IndexSet::new()
        } else {
            base_peer_names(dep_key, snapshot, source.lockfile)
        };
        return PeerView { names: IndexSet::new(), auto_installed, identity: None };
    }
    let mut names = base_peer_names(dep_key, snapshot, source.lockfile);
    let regular = regular.filter(|regular| !regular.is_empty());
    names.retain(|name| !regular.is_some_and(|regular| regular.contains(name)));
    let identity =
        regular.map(|regular| identity_with_providers(dep_key, snapshot, regular, source));
    PeerView { names, auto_installed: IndexSet::new(), identity }
}

/// The package id followed by each of `regular`'s peers and the provider
/// it is bound to.
fn identity_with_providers(
    dep_key: &PkgNameVerPeer,
    snapshot: &SnapshotEntry,
    regular: &BTreeSet<String>,
    source: PeerSource<'_>,
) -> String {
    let mut identity = crate::pkg_id(dep_key);
    for peer in regular {
        let provider = provider_of(dep_key, snapshot, peer, source).map(|key| key.to_string());
        write!(identity, "({peer}={})", provider.unwrap_or_default()).expect(
            "writing to a String cannot fail",
        );
    }
    identity
}

/// The peers a snapshot binds: each peer name with the key of its
/// provider.
pub(crate) type BoundPeers = Vec<(String, PkgNameVerPeer)>;

/// The peers each snapshot of a hoisted tree binds, by snapshot key.
pub(crate) type BoundPeersByKey = HashMap<String, Rc<BoundPeers>>;

/// The provider of each of `names` that `key` binds.
pub(crate) fn bound_peers(
    key: &PkgNameVerPeer,
    snapshot: &SnapshotEntry,
    names: &IndexSet<String>,
    source: PeerSource<'_>,
) -> BoundPeers {
    names
        .iter()
        .filter_map(|peer| Some((peer.clone(), provider_of(key, snapshot, peer, source)?)))
        .collect()
}

/// The key `peer` is bound to: a dependency of that name, else the
/// provider the key's peer suffix records.
pub(crate) fn provider_of(
    key: &PkgNameVerPeer,
    snapshot: &SnapshotEntry,
    peer: &str,
    source: PeerSource<'_>,
) -> Option<PkgNameVerPeer> {
    own_dependency_key(snapshot, peer)
        .or_else(|| {
            let recorded = recorded_provider(key, snapshot, peer, source)?;
            Some(snapshot_key_of(recorded, snapshot, peer, source.lockfile))
        })
}

/// The provider the key's peer suffix records for `peer`.
///
/// The suffix names a provider by its package name, so a peer taken under
/// an alias records a provider named like another peer. When several
/// providers have `peer`'s name, or `peer` is one of the
/// [`AliasedNames`], the provider a dependency that takes `peer` binds it
/// to wins, else the first with `peer`'s name.
fn recorded_provider(
    key: &PkgNameVerPeer,
    snapshot: &SnapshotEntry,
    peer: &str,
    source: PeerSource<'_>,
) -> Option<PkgNameVerPeer> {
    let providers: Vec<PkgNameVerPeer> = PeerBindings::from_key(key)?.providers().collect();
    choose_provider(&providers, (snapshot, peer), source)
}

/// See [`recorded_provider`]. `providers` lists the suffix's providers in
/// suffix order.
fn choose_provider(
    providers: &[PkgNameVerPeer],
    (snapshot, peer): (&SnapshotEntry, &str),
    source: PeerSource<'_>,
) -> Option<PkgNameVerPeer> {
    let mut named = providers
        .iter()
        .filter(|provider| provider.name.to_string() == peer);
    let first = named.next();
    let several = named.next().is_some();
    if (several || source.aliased.contains(peer))
        && let Some(bound) = bound_by_dependencies(snapshot, peer, source.lockfile)
    {
        let package = bound.without_peer();
        let provider = providers
            .iter()
            .find(|provider| **provider == bound)
            .or_else(|| {
                providers
                    .iter()
                    .find(|provider| provider.without_peer() == package)
            });
        if let Some(provider) = provider {
            return Some(provider.clone());
        }
    }
    first.cloned()
}

/// The key that the nearest dependencies taking `peer` bind it to.
fn bound_by_dependencies(
    snapshot: &SnapshotEntry,
    peer: &str,
    lockfile: &Lockfile,
) -> Option<PkgNameVerPeer> {
    let search = ProviderSearch {
        alias: PkgName::parse(peer).ok()?,
        peer,
        package: None,
        snapshots: lockfile.snapshots.as_ref()?,
        lockfile,
    };
    search.run(snapshot)
}

/// The snapshot key of the provider that a peer suffix records as
/// `recorded`.
///
/// With `dedupePeers` the suffix leaves out the provider's own peers, and
/// no snapshot has that key. A dependency that takes the peer records the
/// full key: the nearest ones are asked first, and the smallest key wins
/// among several. `recorded` is returned when none does.
fn snapshot_key_of(
    recorded: PkgNameVerPeer,
    snapshot: &SnapshotEntry,
    peer: &str,
    lockfile: &Lockfile,
) -> PkgNameVerPeer {
    full_provider_key(&recorded, snapshot, peer, lockfile).unwrap_or(recorded)
}

fn full_provider_key(
    recorded: &PkgNameVerPeer,
    snapshot: &SnapshotEntry,
    peer: &str,
    lockfile: &Lockfile,
) -> Option<PkgNameVerPeer> {
    let snapshots = lockfile.snapshots.as_ref()?;
    if snapshots.contains_key(recorded) {
        return None;
    }
    let search = ProviderSearch {
        alias: PkgName::parse(peer).ok()?,
        peer,
        package: Some(recorded.without_peer()),
        snapshots,
        lockfile,
    };
    search.run(snapshot)
}

/// A peer binding that the dependencies of a snapshot record.
struct ProviderSearch<'search> {
    alias: PkgName,
    peer: &'search str,
    /// The provider's key without its peers. `None` accepts any provider.
    package: Option<PkgNameVerPeer>,
    snapshots: &'search HashMap<PkgNameVerPeer, SnapshotEntry>,
    lockfile: &'search Lockfile,
}

/// What one level of a [`ProviderSearch`] finds.
struct Level<'search> {
    /// The smallest full key a dependency binds the peer to.
    bound: Option<PkgNameVerPeer>,
    /// The smallest full key a dependency may bind the peer to, when its
    /// suffix entry may belong to another of its peers instead.
    ambiguous: Option<PkgNameVerPeer>,
    /// The dependencies that take the peer transitively, in key order.
    carriers: Vec<&'search SnapshotEntry>,
}

/// How a dependency holds the provider of the peer.
enum Binding {
    Bound(PkgNameVerPeer),
    /// The lockfile records the same snapshot whether the dependency takes
    /// the peer or one of its other peers holds the provider.
    Ambiguous(PkgNameVerPeer),
}

impl<'search> ProviderSearch<'search> {
    /// The full key the nearest dependencies of `snapshot` bind the peer
    /// to, level by level through those that take it transitively. The
    /// nearest ambiguous binding is returned when no level holds another.
    fn run(&self, snapshot: &'search SnapshotEntry) -> Option<PkgNameVerPeer> {
        let mut seen: HashSet<PkgNameVerPeer> = HashSet::new();
        let mut fallback = None;
        let mut carriers = vec![snapshot];
        while !carriers.is_empty() {
            let level = self.ask(&carriers, &mut seen);
            if level.bound.is_some() {
                return level.bound;
            }
            fallback = fallback.or(level.ambiguous);
            carriers = level.carriers;
        }
        fallback
    }

    fn ask(
        &self,
        level: &[&'search SnapshotEntry],
        seen: &mut HashSet<PkgNameVerPeer>,
    ) -> Level<'search> {
        let mut bound: Vec<PkgNameVerPeer> = Vec::new();
        let mut ambiguous: Vec<PkgNameVerPeer> = Vec::new();
        let mut carriers: Vec<(PkgNameVerPeer, &SnapshotEntry)> = Vec::new();
        let dependencies =
            level.iter().flat_map(|snapshot| dependencies_of(snapshot, self.snapshots));
        for (key, dependency) in dependencies {
            match self.bound_in(&key, dependency) {
                Some(Binding::Bound(full)) => {
                    bound.push(full);
                    continue;
                }
                Some(Binding::Ambiguous(full)) => ambiguous.push(full),
                None => {}
            }
            if takes_transitively(dependency, self.peer) && seen.insert(key.clone()) {
                carriers.push((key, dependency));
            }
        }
        carriers.sort_by_cached_key(|(key, _)| key.to_string());
        Level {
            bound: bound.into_iter().min_by_key(ToString::to_string),
            ambiguous: ambiguous.into_iter().min_by_key(ToString::to_string),
            carriers: carriers
                .into_iter()
                .map(|(_, dependency)| dependency)
                .collect(),
        }
    }

    /// How `dependency` binds the peer, when it takes it. A dependency of
    /// its own on another package says nothing about the peer.
    ///
    /// Without a `package` to look for, the binding is ambiguous when the
    /// dependency's other peers hold the same provider at least as often as
    /// its suffix records it. A regular dependency declared as a peer then
    /// accounts for an entry, and the lockfile does not say which.
    fn bound_in(&self, key: &PkgNameVerPeer, dependency: &SnapshotEntry) -> Option<Binding> {
        let full = dependency_key(dependency, &self.alias)
            .filter(|full| {
                self.package
                    .as_ref()
                    .is_none_or(|package| full.without_peer() == *package)
            })?;
        let peers = base_peer_names(key, dependency, self.lockfile);
        if !peers.contains(self.peer) {
            return None;
        }
        if self.package.is_none() && self.claimed_by_other_peers((key, dependency), &peers, &full) {
            return Some(Binding::Ambiguous(full));
        }
        Some(Binding::Bound(full))
    }

    /// Whether `key`'s suffix records `full` no more often than the other
    /// peers of the dependency hold it. A hashed suffix names no provider, so
    /// it claims nothing.
    fn claimed_by_other_peers(
        &self,
        (key, dependency): (&PkgNameVerPeer, &SnapshotEntry),
        peers: &IndexSet<String>,
        full: &PkgNameVerPeer,
    ) -> bool {
        let others = peers
            .iter()
            .filter(|name| name.as_str() != self.peer)
            .filter_map(|name| own_dependency_key(dependency, name))
            .filter(|held| held == full)
            .count();
        if others == 0 {
            return false;
        }
        let Some(bindings) = PeerBindings::from_key(key) else { return true };
        if matches!(bindings, PeerBindings::Hashed) {
            return false;
        }
        let package = full.without_peer();
        let recorded = bindings
            .providers()
            .filter(|entry| entry == full || *entry == package)
            .count();
        recorded <= others
    }
}

fn takes_transitively(snapshot: &SnapshotEntry, peer: &str) -> bool {
    snapshot.transitive_peer_dependencies
        .iter()
        .flatten()
        .any(|name| name == peer)
}

/// The snapshot's dependencies that have a snapshot of their own.
fn dependencies_of<'lockfile>(
    snapshot: &'lockfile SnapshotEntry,
    snapshots: &'lockfile HashMap<PkgNameVerPeer, SnapshotEntry>,
) -> impl Iterator<Item = (PkgNameVerPeer, &'lockfile SnapshotEntry)> {
    [&snapshot.dependencies, &snapshot.optional_dependencies]
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|(alias, dep_ref)| {
            let key = dep_ref.resolve(alias)?;
            let dependency = snapshots.get(&key)?;
            Some((key, dependency))
        })
}

/// Each peer the key's suffix records that `has_edge` does not cover, with
/// its provider: the node needs an edge to each, under the peer's name,
/// as a peer edge when the name is still a peer and as a regular
/// dependency otherwise. A hashed suffix names no provider.
///
/// `bound` is what [`bound_peers`] gave for the snapshot. It already holds
/// the provider of a peer the snapshot has no dependency for, which saves
/// looking its key up again.
pub(super) fn unlinked_peer_providers(
    (dep_key, snapshot): (&PkgNameVerPeer, &SnapshotEntry),
    source: PeerSource<'_>,
    bound: &BoundPeers,
    has_edge: impl Fn(&str) -> bool,
) -> BoundPeers {
    let Some(bindings) = PeerBindings::from_key(dep_key) else { return Vec::new() };
    let peers = base_peer_names(dep_key, snapshot, source.lockfile);
    let known = |name: &str| {
        let from_suffix = own_dependency_key(snapshot, name).is_none();
        bound
            .iter()
            .find(|(peer, _)| from_suffix && peer == name)
            .map(|(_, key)| key.clone())
    };
    let providers: Vec<PkgNameVerPeer> = bindings.providers().collect();
    let names: IndexSet<String> = providers
        .iter()
        .map(|provider| provider.name.to_string())
        .filter(|name| peers.contains(name))
        .filter(|name| !has_edge(name))
        .collect();
    names
        .into_iter()
        .filter_map(|name| {
            known(&name)
                .or_else(|| {
                    let recorded = choose_provider(&providers, (snapshot, &name), source)?;
                    Some(snapshot_key_of(recorded, snapshot, &name, source.lockfile))
                })
                .map(|provider| (name, provider))
        })
        .collect()
}

/// The package's peer names, as pnpm v11's `resolvePeerNames` lists
/// them: `peerDependencies` (from the `packages:` map) then
/// `transitivePeerDependencies` (from the `snapshots:` map), without the
/// declared peers the package's own dependencies provide.
fn base_peer_names(
    dep_key: &PkgNameVerPeer,
    snapshot: &SnapshotEntry,
    lockfile: &Lockfile,
) -> IndexSet<String> {
    let declared = declared_peer_names(dep_key, lockfile);
    let own = own_dependencies_declared_as_peers(dep_key, snapshot, &declared);
    let transitive = snapshot.transitive_peer_dependencies
        .iter()
        .flatten()
        .cloned();
    declared
        .into_iter()
        .chain(transitive)
        .filter(|name| !own.contains(name))
        .collect()
}

/// The declared peer names, sorted as the lockfile writes them.
fn declared_peer_names(dep_key: &PkgNameVerPeer, lockfile: &Lockfile) -> Vec<String> {
    let meta = lockfile.packages
        .as_ref()
        .and_then(|packages| packages.get(&dep_key.without_peer()));
    let mut names: Vec<String> = meta
        .and_then(|meta| meta.peer_dependencies.as_ref())
        .into_iter()
        .flat_map(|peers| peers.keys())
        .cloned()
        .collect();
    names.sort();
    names
}

/// Port of pnpm v11's `getOwnDependenciesDeclaredAsPeers`: the declared
/// peers the package's own dependency provides. The lockfile records every
/// declared peer, but the key's peer suffix binds only the peers resolved
/// from outside the package. A hashed suffix names no provider, so every
/// declared peer stays a peer.
fn own_dependencies_declared_as_peers(
    dep_key: &PkgNameVerPeer,
    snapshot: &SnapshotEntry,
    declared: &[String],
) -> Vec<String> {
    let bindings = PeerBindings::from_key(dep_key);
    if declared.is_empty() || matches!(bindings, Some(PeerBindings::Hashed)) {
        return Vec::new();
    }
    let bound: HashSet<PkgNameVerPeer> = bindings
        .iter()
        .flat_map(PeerBindings::providers)
        .map(|key| key.without_peer())
        .collect();
    declared
        .iter()
        .filter(|name| {
            own_dependency_key(snapshot, name)
                .is_some_and(|target| !bound.contains(&target.without_peer()))
        })
        .cloned()
        .collect()
}

/// The snapshot key `name` resolves to among the package's own
/// dependencies.
fn own_dependency_key(snapshot: &SnapshotEntry, name: &str) -> Option<PkgNameVerPeer> {
    dependency_key(snapshot, &PkgName::parse(name).ok()?)
}

/// An alias in both groups resolves to the optional one, the entry the
/// tree is built from (see `spread_groups`).
fn dependency_key(snapshot: &SnapshotEntry, alias: &PkgName) -> Option<PkgNameVerPeer> {
    [&snapshot.optional_dependencies, &snapshot.dependencies]
        .into_iter()
        .flatten()
        .find_map(|deps| deps.get(alias))
        .and_then(|dep_ref| dep_ref.resolve(alias))
}
