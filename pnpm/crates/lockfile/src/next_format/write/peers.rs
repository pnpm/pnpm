//! Which children of a snapshot are its own peers, and which packages
//! provide the peers bound below it.

pub(super) use constraint::ProviderConstraint;

use super::{
    super::NextFormatError,
    children,
};
use crate::{
    BoundProviders,
    LockfileEntries,
    PackageKey,
    PackageMetadata,
    PeerProviderCache,
    PkgName,
    PkgNameVerPeer,
    PkgVerPeer,
    SnapshotDepRef,
    SnapshotEntry,
    split_peer_suffix_segments,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    sync::OnceLock,
};

mod candidates;
mod constraint;
use candidates::ProviderCandidates;

/// A transitive peer with the provider the peer groups of the key name under
/// the peer's own name.
pub(super) struct KeyNamedPeer<'a> {
    pub(super) alias: PkgName,
    pub(super) name: &'a str,
    /// A guess: the group can belong to another peer, one whose provider is
    /// installed under an alias and has this peer's name as its package name.
    /// [`ProviderFinder::provider_below`] says what the graph binds.
    pub(super) provider: SnapshotDepRef,
}

/// The transitive peers of `key` whose names its peer groups carry, and the
/// names left for [`ProviderFinder`].
///
/// Recorded bindings recover the provider names behind a hashed key.
#[expect(clippy::type_complexity, reason = "a private pair of lists")]
pub(super) fn transitive_named_in_key<'a>(
    key: &PackageKey,
    entry: &'a SnapshotEntry,
) -> Result<(Vec<KeyNamedPeer<'a>>, Vec<(PkgName, &'a str)>), NextFormatError> {
    let providers = entry.recorded_peer_bindings
        .as_ref()
        .and_then(|bindings| bindings.peer_keys_for(key))
        .map(<[_]>::to_vec)
        .or_else(|| {
            provider_segments(&key.suffix)
                .map(|segments| {
                    segments
                        .iter()
                        .map(|segment| segment.parse::<PkgNameVerPeer>())
                        .filter_map(Result::ok)
                        .collect()
                })
        });
    let mut named = Vec::new();
    let mut unnamed = Vec::new();
    for name in entry.transitive_peer_dependencies.iter().flatten() {
        let alias = parse_peer_name(key, name)?;
        let provider = providers
            .iter()
            .flatten()
            .find(|provider| provider.name == alias);
        match provider {
            Some(provider) => named.push(KeyNamedPeer {
                alias,
                name,
                provider: SnapshotDepRef::Plain(provider.suffix.clone()),
            }),
            None => unnamed.push((alias, name.as_str())),
        }
    }
    Ok((named, unnamed))
}

/// Whether every peer group of the key names one of the snapshot's own peers
/// or one of its `named_transitive` peers, so the key names no other provider.
/// A hashed key names none of them.
pub(super) fn all_groups_named(
    key: &PackageKey,
    entry: &SnapshotEntry,
    own_peers: &HashSet<&PkgName>,
    named_transitive: usize,
) -> bool {
    let Some(segments) = provider_segments(&key.suffix) else { return false };
    let own_children = children(entry)
        .filter(|(alias, _)| own_peers.contains(alias))
        .count();
    segments.len() <= own_children + named_transitive
}

/// Finds which package below a snapshot provides a peer it binds from
/// outside, by following the children that need the peer from outside.
pub(super) struct ProviderFinder<'a, 'own> {
    snapshots: &'a HashMap<PackageKey, SnapshotEntry>,
    own_peers: &'own HashMap<&'a PackageKey, HashSet<&'a PkgName>>,
    /// `None` while a lookup is in progress, which ends a dependency cycle.
    found: HashMap<(&'a PackageKey, &'a str), Option<&'a SnapshotDepRef>>,
    candidates: HashMap<&'a str, ProviderCandidates<'a>>,
    needing_peer: OnceLock<HashMap<String, HashSet<&'a PackageKey>>>,
}

impl<'a, 'own> ProviderFinder<'a, 'own> {
    pub(super) fn new(
        snapshots: &'a HashMap<PackageKey, SnapshotEntry>,
        own_peers: &'own HashMap<&'a PackageKey, HashSet<&'a PkgName>>,
    ) -> Self {
        ProviderFinder {
            snapshots,
            own_peers,
            found: HashMap::new(),
            candidates: HashMap::new(),
            needing_peer: OnceLock::new(),
        }
    }

    pub(super) fn provider_below(
        &mut self,
        key: &'a PackageKey,
        name: &'a str,
        constraint: &ProviderConstraint,
    ) -> Option<&'a SnapshotDepRef> {
        if let Some(reference) = self
            .first_provider_below(key, name)
            .filter(|reference| constraint.matches(reference))
        {
            return Some(reference);
        }
        if !self.candidates.contains_key(name) {
            self.candidates.insert(name, ProviderCandidates::of(self, name));
        }
        self.candidates
            .get_mut(name)
            .unwrap()
            .matching(key, constraint)
    }

    fn first_provider_below(
        &mut self,
        key: &'a PackageKey,
        name: &'a str,
    ) -> Option<&'a SnapshotDepRef> {
        if let Some(found) = self.found.get(&(key, name)) {
            return *found;
        }
        self.found.insert((key, name), None);
        let found = self.search(key, name);
        self.found.insert((key, name), found);
        found
    }

    fn search(&mut self, key: &'a PackageKey, name: &'a str) -> Option<&'a SnapshotDepRef> {
        let entry = self.snapshots.get(key)?;
        let own = &self.own_peers[key];
        if let Some((_, reference)) =
            children(entry).find(|(alias, _)| own.contains(alias) && alias.to_string() == name)
        {
            return Some(reference);
        }
        #[expect(clippy::needless_collect, reason = "the search borrows `self` mutably")]
        let candidates: Vec<_> = self.children_needing_peer(key, name).collect();
        candidates
            .into_iter()
            .find_map(|child_key| self.first_provider_below(child_key, name))
    }

    fn children_needing_peer<'finder>(
        &'finder self,
        key: &PackageKey,
        name: &'finder str,
    ) -> impl Iterator<Item = &'a PackageKey> + 'finder {
        children(&self.snapshots[key])
            .filter_map(move |(alias, reference)| {
                let (child_key, _) = self.snapshots.get_key_value(&reference.resolve(alias)?)?;
                self.needs_from_outside(child_key, name).then_some(child_key)
            })
    }

    fn keys_needing_peer(&self, name: &str) -> impl Iterator<Item = &'a PackageKey> + '_ {
        self.needing_peer
            .get_or_init(|| {
                let mut indexed: HashMap<String, HashSet<_>> = HashMap::new();
                for (key, entry) in self.snapshots {
                    let names = entry.transitive_peer_dependencies
                        .iter()
                        .flatten()
                        .cloned()
                        .chain(self.own_peers[key].iter().map(ToString::to_string));
                    for name in names {
                        indexed
                            .entry(name)
                            .or_default()
                            .insert(key);
                    }
                }
                indexed
            })
            .get(name)
            .into_iter()
            .flatten()
            .copied()
    }

    fn needs_from_outside(&self, key: &PackageKey, name: &str) -> bool {
        self.snapshots[key].transitive_peer_dependencies
            .iter()
            .flatten()
            .any(|transitive| transitive == name)
            || self.own_peers[key]
                .iter()
                .any(|own| own.to_string() == name)
    }
}

impl<'a> LockfileEntries<'a> {
    /// The peer bindings of snapshot `key`, for asking which of its children
    /// bind peers the package declares.
    #[must_use]
    pub fn own_peer_bindings(self, key: &'a PackageKey) -> OwnPeerBindings<'a> {
        OwnPeerBindings { entries: self, key, providers: OnceLock::new() }
    }
}

/// The peer bindings of one snapshot; see [`LockfileEntries::own_peer_bindings`].
pub struct OwnPeerBindings<'a> {
    entries: LockfileEntries<'a>,
    key: &'a PackageKey,
    /// Recovering a hashed suffix searches the snapshots, so it runs at most
    /// once, and only for a child the package declares as a peer.
    providers: OnceLock<BoundProviders>,
}

impl OwnPeerBindings<'_> {
    /// Whether child `alias` binds a peer the package declares, as opposed
    /// to a dependency of its own. Requires positive evidence: `false` when
    /// the providers of a hashed suffix cannot be recovered.
    #[must_use]
    pub fn binds(&self, alias: &PkgName) -> bool {
        self.declared_peer(alias)
            .is_some_and(|reference| self.binds_in(&self.providers, alias, reference))
    }

    /// [`Self::binds`] with the providers shared through `cache`, which must
    /// only serve lookups against this lockfile.
    #[must_use]
    pub fn binds_with_cache(&self, alias: &PkgName, cache: &PeerProviderCache) -> bool {
        self.declared_peer(alias)
            .is_some_and(|reference| self.binds_in(&cache.for_snapshot(self.key), alias, reference))
    }

    /// The reference of child `alias` when the package declares it as a peer.
    fn declared_peer(&self, alias: &PkgName) -> Option<&SnapshotDepRef> {
        let entry = self.entries.snapshots?.get(self.key)?;
        let (_, reference) = children(entry).find(|(child, _)| *child == alias)?;
        let metadata = self.entries.packages?.get(&self.key.without_peer())?;
        declares_peer(metadata, &alias.to_string()).then_some(reference)
    }

    fn binds_in(
        &self,
        providers: &OnceLock<BoundProviders>,
        alias: &PkgName,
        reference: &SnapshotDepRef,
    ) -> bool {
        let providers =
            providers.get_or_init(|| BoundProviders::of_snapshot(self.entries, self.key));
        !providers.is_hashed() && binds_reference(Some(providers), alias, reference)
    }
}

/// Non-transitive children whose providers appear in the peer groups.
/// Hashed groups use recovered providers when available, then declared peers.
pub(super) fn own_peer_names<'a>(
    key: &PackageKey,
    entry: &'a SnapshotEntry,
    packages: Option<&HashMap<PackageKey, PackageMetadata>>,
    recovered: Option<&BoundProviders>,
) -> HashSet<&'a PkgName> {
    if key.suffix.peer().len() == key.suffix.patch_group().len() {
        return HashSet::new();
    }
    let segments = provider_segments(&key.suffix);
    let metadata = packages.and_then(|packages| packages.get(&key.without_peer()));
    children(entry)
        .filter(|(alias, _)| {
            !entry.transitive_peer_dependencies
                .as_ref()
                .is_some_and(|names| names.contains(&alias.to_string()))
        })
        .filter(|(alias, reference)| {
            if let Some(segments) = &segments {
                // A group carries the provider's name, so an aliased edge
                // needs a peer declaration under its installed name.
                let ordinary_alias = matches!(reference, SnapshotDepRef::Alias(_))
                    && metadata.is_some_and(|metadata| {
                        !declares_peer(metadata, &alias.to_string())
                    });
                return !ordinary_alias && names_provider(segments, alias, reference);
            }
            is_own_hashed_peer(entry, metadata, recovered, alias, reference)
        })
        .map(|(alias, _)| alias)
        .collect()
}

fn is_own_hashed_peer(
    entry: &SnapshotEntry,
    metadata: Option<&PackageMetadata>,
    recovered: Option<&BoundProviders>,
    alias: &PkgName,
    reference: &SnapshotDepRef,
) -> bool {
    let name = alias.to_string();
    if !metadata.is_some_and(|metadata| declares_peer(metadata, &name)) {
        return false;
    }
    if let Some(recovered) = recovered.filter(|recovered| !recovered.is_hashed()) {
        return binds_reference(Some(recovered), alias, reference);
    }
    let optional_peer = metadata
        .and_then(|metadata| metadata.peer_dependencies_meta.as_ref())
        .and_then(|peers| peers.get(&name))
        .is_some_and(|peer| peer.optional);
    !optional_peer
        || entry.optional_dependencies
            .as_ref()
            .is_some_and(|deps| deps.contains_key(alias))
}

fn declares_peer(metadata: &PackageMetadata, name: &str) -> bool {
    metadata.peer_dependencies
        .as_ref()
        .is_some_and(|declared| declared.contains_key(name))
}

/// The provider groups of a peer suffix, or `None` when it is hashed.
pub(super) fn provider_segments(version: &PkgVerPeer) -> Option<Vec<String>> {
    let mut segments = split_peer_suffix_segments(version.peer()).unwrap_or_default();
    segments.retain(|segment| !segment.starts_with("patch_hash="));
    let hashed = matches!(
        segments.as_slice(),
        [only] if only.len() == 32 && only.bytes().all(|byte| byte.is_ascii_hexdigit()),
    );
    (!hashed).then_some(segments)
}

pub(super) fn names_provider(
    segments: &[String],
    alias: &PkgName,
    reference: &SnapshotDepRef,
) -> bool {
    let named = |name: &str| {
        segments
            .iter()
            .any(|segment| {
                segment
                    .strip_prefix(name)
                    .is_some_and(|rest| rest.starts_with('@'))
            })
    };
    if reference.as_link_target().is_some() {
        return named(&alias.to_string());
    }
    let Some(provider) = reference.resolve(alias) else { return false };
    if !named(&provider.name.to_string()) {
        return false;
    }
    let full = provider.to_string();
    let pair = format!("{}@{}", provider.name, provider.suffix.without_peer());
    segments
        .iter()
        .any(|segment| *segment == full || *segment == pair)
}

pub(super) fn parse_peer_name(key: &PackageKey, name: &str) -> Result<PkgName, NextFormatError> {
    PkgName::parse(name)
        .map_err(|_| NextFormatError::InvalidPeerName {
            referrer: key.to_string(),
            name: name.to_string(),
        })
}

pub(super) fn binds_reference(
    providers: Option<&BoundProviders>,
    alias: &PkgName,
    reference: &SnapshotDepRef,
) -> bool {
    let Some(providers) = providers else { return true };
    providers.is_hashed()
        || reference
            .peer_provider_key(alias)
            .is_some_and(|target| providers.binds_snapshot(&target))
}
