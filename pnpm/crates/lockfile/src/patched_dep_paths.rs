use crate::{
    ImporterDepVersion,
    Lockfile,
    PackageKey,
    PackageMetadata,
    PkgName,
    PkgVerPeer,
    SnapshotDepRef,
};
use pnpm_patching_config::{
    PatchGroup,
    PatchGroupRecord,
    PatchInput,
    get_patch_info,
    group_patched_dependencies,
    parse_key,
};
use pnpm_pkg_name_split::groups::{
    Group,
    split_trailing_groups,
};
use std::collections::{
    BTreeMap,
    BTreeSet,
    HashMap,
    HashSet,
};

/// The version a patch was matched against, when the lockfile records one.
///
/// The version slot of a key only holds a bare semver for a registry package;
/// a git / tarball / `file:` one holds its resolution there instead, and the
/// version it resolved to is what `packages:` records, so that entry wins
/// when there is one. A registry-qualified key
/// (`<name>@<registryName>:<version>`) gets no such entry, because its slot
/// already carries the semver behind the registry alias.
fn recorded_version(
    key: &PackageKey,
    packages: Option<&HashMap<PackageKey, PackageMetadata>>,
) -> Option<String> {
    let metadata_key = key.without_peer();
    packages
        .and_then(|packages| packages.get(&metadata_key))
        .and_then(|metadata| metadata.version.clone())
        .or_else(|| match metadata_key.suffix.registry_qualified() {
            Some((_, version)) => Some(version.to_string()),
            None => metadata_key.suffix.version_semver().map(ToString::to_string),
        })
}

/// The package identity a `snapshots:` key stands for, as every consumer that
/// matches a lockfile entry against `patchedDependencies` must derive it.
///
/// Falls back to the key's version slot verbatim when the lockfile records no
/// version of its own, which is the identity a resolution-shaped lookup gets.
///
/// Mirrors pnpm's `nameVerFromPkgSnapshot` composed with its `parse`, which is
/// what the same lookups on the TypeScript side are derived from.
#[must_use]
pub fn name_version_from_package_key(
    key: &PackageKey,
    packages: Option<&HashMap<PackageKey, PackageMetadata>>,
) -> (String, String) {
    let metadata_key = key.without_peer();
    let version = recorded_version(key, packages)
        .unwrap_or_else(|| metadata_key.suffix.version().to_string());
    (metadata_key.name.to_string(), version)
}

const PATCH_HASH_PREFIX: &str = "(patch_hash=";

/// What [`check_patched_dep_paths`] could establish about a lockfile's
/// `(patch_hash=...)` segments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchedDepPathsStatus {
    /// Every depPath carries the segment `patchedDependencies` gives its
    /// package, or none when no patch applies.
    UpToDate,
    /// At least one depPath disagrees with `patchedDependencies`.
    Stale,
    /// No depPath was shown to disagree, but at least one could not be judged.
    Indeterminate,
}

/// A patched dependency's hash is recorded in a lockfile more than once:
///
/// 1. In `patchedDependencies`, which is the authoritative source of truth.
/// 2. As a `(patch_hash=...)` segment on references that carry a package's
///    full depPath. These are importer entries, `snapshots:` keys, and the
///    dependency edges between snapshots. (`packages:` is keyed without the
///    patch hash, so it carries none of these.) A peer collapsed to
///    `name@version` to break a peer cycle carries no hash, as does every peer
///    when peers are deduped.
///
/// They disagree only when the file was hand-edited or a merge conflict was
/// resolved wrongly: nothing pnpm writes can produce it, and the
/// config-vs-lockfile gate in [`crate::check_lockfile_settings`] cannot see
/// it, because that compares `patchedDependencies` against the configured
/// patches and never reads the segments. A full depPath missing the segment
/// its patch calls for disagrees as much as one carrying the wrong hash.
///
/// Judging a depPath needs the package's version and the patch set, and a
/// lockfile in that state can be missing either. Neither failing is a
/// patch-hash problem, so [`PatchedDepPathsStatus::Indeterminate`] keeps them
/// apart from a hash that genuinely disagrees: a caller can re-resolve without
/// reporting a cause it has not established. A `patchedDependencies` key that
/// does not resolve leaves only its own package without a verdict.
///
/// Stops at the first depPath that definitely disagrees.
#[must_use]
pub fn check_patched_dep_paths(lockfile: &Lockfile) -> PatchedDepPathsStatus {
    let mut checker = Checker::new(lockfile);
    let stale = checker.visit_importers(lockfile) || checker.visit_snapshots(lockfile);
    if stale {
        PatchedDepPathsStatus::Stale
    } else if checker.indeterminate {
        PatchedDepPathsStatus::Indeterminate
    } else {
        PatchedDepPathsStatus::UpToDate
    }
}

#[derive(Clone, Copy)]
enum Verdict {
    Ok,
    Stale,
    Indeterminate,
}

impl Verdict {
    fn worse(self, other: Verdict) -> Verdict {
        match (self, other) {
            (Verdict::Stale, _) | (_, Verdict::Stale) => Verdict::Stale,
            (Verdict::Indeterminate, _) | (_, Verdict::Indeterminate) => Verdict::Indeterminate,
            (Verdict::Ok, Verdict::Ok) => Verdict::Ok,
        }
    }
}

struct Checker<'a> {
    groups: PatchGroupRecord,
    /// Packages with a `patchedDependencies` key that does not resolve to a
    /// patch set. The resolver reports the key itself, against the configured
    /// patches, where the one the user can act on lives.
    unusable: HashSet<String>,
    /// Every package named in `patchedDependencies`. A depPath for any other
    /// package is judged only when it carries a segment, which keeps the walk
    /// from allocating for the unpatched bulk of the graph.
    patched_names: HashSet<PkgName>,
    /// `(<name>@` for every patched package, which a peer segment naming it
    /// starts with. Empty when peers are deduped. Bare peer segments carry no
    /// hash whether produced by deduplication or cycle collapse.
    patched_peer_markers: Vec<String>,
    packages: Option<&'a HashMap<PackageKey, PackageMetadata>>,
    verdicts: HashMap<PackageKey, Verdict>,
    indeterminate: bool,
}

/// The recorded patch keys that group without an error, and the package names
/// of the ones that do not.
fn group_recorded_patches(lockfile: &Lockfile) -> (PatchGroupRecord, HashSet<String>) {
    let mut usable = Vec::new();
    let mut unusable = HashSet::new();
    for (key, hash) in lockfile.patched_dependencies.iter().flatten() {
        let entry = (key.clone(), PatchInput { hash: hash.clone(), patch_file_path: None });
        if group_patched_dependencies([entry.clone()]).is_ok() {
            usable.push(entry);
        } else {
            unusable.insert(parse_key(key).name.unwrap_or(key).to_string());
        }
    }
    let duplicated = names_with_duplicate_exact_versions(&usable);
    usable.retain(|(key, _)| !parse_key(key).name.is_some_and(|name| duplicated.contains(name)));
    unusable.extend(duplicated);
    let groups =
        group_patched_dependencies(usable).expect("every remaining key groups without an error");
    (groups, unusable)
}

/// Package names with two keys for the same exact version, such as
/// `foo@1.2.3` and `foo@v1.2.3`.
fn names_with_duplicate_exact_versions(entries: &[(String, PatchInput)]) -> HashSet<String> {
    let mut seen = HashSet::new();
    let mut duplicated = HashSet::new();
    for (key, _) in entries {
        let parsed = parse_key(key);
        if let (Some(name), Some(version)) = (parsed.name, parsed.version)
            && !seen.insert((name, version))
        {
            duplicated.insert(name.to_string());
        }
    }
    duplicated
}

impl<'a> Checker<'a> {
    fn new(lockfile: &'a Lockfile) -> Self {
        let (groups, unusable) = group_recorded_patches(lockfile);
        let patched_names = groups
            .keys()
            .chain(&unusable)
            .map(String::as_str)
            .map(PkgName::parse)
            .filter_map(Result::ok)
            .collect();
        let peers_are_deduped = lockfile.settings
            .as_ref()
            .and_then(|settings| settings.dedupe_peers)
            .unwrap_or(false);
        let patched_peer_markers = if peers_are_deduped {
            Vec::new()
        } else {
            groups
                .keys()
                .chain(&unusable)
                .map(|name| format!("({name}@"))
                .collect()
        };
        Checker {
            groups,
            unusable,
            patched_names,
            patched_peer_markers,
            packages: lockfile.packages.as_ref(),
            verdicts: HashMap::new(),
            indeterminate: false,
        }
    }

    /// Returns `true` once a depPath definitely disagrees.
    fn visit_importers(&mut self, lockfile: &Lockfile) -> bool {
        lockfile.importers
            .values()
            .flat_map(|importer| {
                [
                    &importer.dependencies,
                    &importer.dev_dependencies,
                    &importer.optional_dependencies,
                ]
            })
            .flatten()
            .flatten()
            .any(|(alias, spec)| self.visit_importer_reference(alias, &spec.version))
    }

    fn visit_importer_reference(&mut self, alias: &PkgName, version: &ImporterDepVersion) -> bool {
        match version {
            ImporterDepVersion::Regular(ver_peer) => self.visit(alias, ver_peer),
            ImporterDepVersion::Alias(key) => self.visit(&key.name, &key.suffix),
            ImporterDepVersion::File(_) => version
                .resolved_key(alias)
                .is_some_and(|key| self.visit(&key.name, &key.suffix)),
            ImporterDepVersion::Link(_) => false,
        }
    }

    /// Returns `true` once a depPath definitely disagrees.
    fn visit_snapshots(&mut self, lockfile: &Lockfile) -> bool {
        lockfile.snapshots
            .iter()
            .flatten()
            .any(|(key, snapshot)| {
                self.visit(&key.name, &key.suffix)
                    || [&snapshot.dependencies, &snapshot.optional_dependencies]
                        .into_iter()
                        .flatten()
                        .flatten()
                        .any(|(alias, reference)| self.visit_snapshot_reference(alias, reference))
            })
    }

    fn visit_snapshot_reference(&mut self, alias: &PkgName, reference: &SnapshotDepRef) -> bool {
        match reference {
            SnapshotDepRef::Plain(ver_peer) => self.visit(alias, ver_peer),
            SnapshotDepRef::Alias(key) => self.visit(&key.name, &key.suffix),
            SnapshotDepRef::Link(_) => false,
        }
    }

    /// Returns `true` when the depPath definitely disagrees.
    fn visit(&mut self, name: &PkgName, ver_peer: &PkgVerPeer) -> bool {
        let suffix = ver_peer.peer();
        if !suffix.contains(PATCH_HASH_PREFIX)
            && !self.patched_names.contains(name)
            && !self.patched_peer_markers
                .iter()
                .any(|marker| suffix.contains(marker.as_str()))
        {
            return false;
        }
        let verdict = self.verdict(PackageKey::new(name.clone(), ver_peer.clone()));
        match verdict {
            Verdict::Ok => false,
            Verdict::Stale => true,
            Verdict::Indeterminate => {
                self.indeterminate = true;
                false
            }
        }
    }

    fn verdict(&mut self, key: PackageKey) -> Verdict {
        if let Some(verdict) = self.verdicts.get(&key) {
            return *verdict;
        }
        let verdict = self.judge_with_peers(&key);
        self.verdicts.insert(key, verdict);
        verdict
    }

    /// The worst verdict among the depPath and the peer depPaths nested in its
    /// suffix that [`Checker::peer_to_judge`] selects.
    ///
    /// pnpm writes a package's own hash as the first segment of the suffix. A
    /// peer segment carrying the peer's whole depPath includes its hash, which
    /// is part of this depPath's identity. A bare peer segment does not.
    ///
    /// A depPath holding a marker is [`Verdict::Indeterminate`] when the
    /// marker is anywhere but the leading segment of its suffix, which is the
    /// trailing run of balanced, back-to-back parenthesized segments pnpm's
    /// `parse` reads, or when a peer segment does not parse. Peers are walked level by level, so the depth a lockfile
    /// chooses never reaches the call stack.
    fn judge_with_peers(&self, key: &PackageKey) -> Verdict {
        let mut verdict = Verdict::Ok;
        let mut level = vec![key.clone()];
        while !level.is_empty() && !matches!(verdict, Verdict::Stale) {
            let mut next_level = Vec::new();
            for path in &level {
                let (own, peers) = self.judge_own_hash(path);
                verdict = verdict.worse(own);
                next_level.extend(peers);
            }
            level = next_level;
        }
        verdict
    }

    /// The verdict on the depPath's own hash, and the peer depPaths in its
    /// suffix that carry one.
    fn judge_own_hash(&self, key: &PackageKey) -> (Verdict, Vec<PackageKey>) {
        let suffix = key.suffix.peer();
        let has_marker = suffix.contains(PATCH_HASH_PREFIX);
        let Some((locator, groups)) = split_trailing_groups(suffix) else {
            let verdict = if has_marker { Verdict::Indeterminate } else { self.judge(key, None) };
            return (verdict, Vec::new());
        };
        let segments: Vec<&str> = groups
            .into_iter()
            .map(Group::as_str)
            .collect();
        // The hash is only read from the leading segment.
        if has_marker
            && (locator.contains(PATCH_HASH_PREFIX)
                || segments
                    .iter()
                    .skip(1)
                    .any(|segment| segment.starts_with(PATCH_HASH_PREFIX)))
        {
            return (Verdict::Indeterminate, Vec::new());
        }
        let recorded = segments
            .first()
            .and_then(|segment| segment.strip_prefix(PATCH_HASH_PREFIX)?.strip_suffix(')'));
        let mut verdict = self.judge(key, recorded);
        let mut peers = Vec::new();
        // Only a registry version is known to end before the suffix. A `file:`
        // or other locator can end in text shaped like a peer segment, so a
        // peer without a hash is not inferred there.
        let infers_unmarked_peers = is_registry_version(&key.suffix);
        for peer in segments
            .into_iter()
            .filter_map(|segment| self.peer_to_judge(segment, infers_unmarked_peers))
        {
            match peer {
                Ok(peer) => peers.push(peer),
                Err(()) => verdict = verdict.worse(Verdict::Indeterminate),
            }
        }
        (verdict, peers)
    }

    /// The peer depPath a suffix segment names, when it has a patch hash to
    /// judge: one it carries, or one it should carry because it names a
    /// registry version of a patched package, `infers_unmarked_peers` holds
    /// for the depPath around it, and peers are not deduped. A
    /// `link:` peer is written with a path where the version goes, and patches
    /// never apply to it. A bare `name@version` peer may be the resolver's
    /// hashless cycle collapse, so its missing hash cannot establish staleness.
    /// `Some(Err(()))` for a segment carrying a marker that does not parse as
    /// a depPath.
    fn peer_to_judge(
        &self,
        segment: &str,
        infers_unmarked_peers: bool,
    ) -> Option<Result<PackageKey, ()>> {
        if segment.starts_with(PATCH_HASH_PREFIX) {
            return None;
        }
        let inner = segment.strip_prefix('(')?.strip_suffix(')')?;
        if segment.contains(PATCH_HASH_PREFIX) {
            return Some(
                inner
                    .parse::<PackageKey>()
                    .map_err(|_| ()),
            );
        }
        if !infers_unmarked_peers || self.patched_peer_markers.is_empty() {
            return None;
        }
        let peer = inner.parse::<PackageKey>().ok()?;
        (is_registry_version(&peer.suffix)
            && !peer.suffix.peer().is_empty()
            && self.patched_names.contains(&peer.name))
        .then_some(Ok(peer))
    }

    /// Compares `recorded`, the depPath's own patch hash, with the one
    /// `patchedDependencies` gives its package.
    fn judge(&self, key: &PackageKey, recorded: Option<&str>) -> Verdict {
        let name = key.name.to_string();
        if self.unusable.contains(&name) {
            return Verdict::Indeterminate;
        }
        // A non-registry package's version slot holds its resolution, so the
        // version a patch was matched against is only the one its entry records.
        // Without that, a key that selects on version cannot be matched either way.
        let version = match recorded_version(key, self.packages) {
            Some(version) => version,
            None if patch_selects_on_version(self.groups.get(&name)) => {
                return Verdict::Indeterminate;
            }
            None => String::new(),
        };
        // A conflict between two configured ranges is the resolver's to report
        // (`ERR_PNPM_PATCH_KEY_CONFLICT`), and leaves this with no patch to
        // compare the segment against.
        let Ok(patch) = get_patch_info(Some(&self.groups), &name, &version) else {
            return Verdict::Indeterminate;
        };
        if patch.map(|patch| patch.hash.as_str()) == recorded {
            Verdict::Ok
        } else {
            Verdict::Stale
        }
    }
}

/// Whether the version slot holds a registry version rather than a locator.
fn is_registry_version(suffix: &PkgVerPeer) -> bool {
    suffix.version_semver().is_some() || suffix.registry_qualified().is_some()
}

/// Whether which patch applies for `group`, if any, can depend on the
/// package's version. No entry resolves to no patch for every version, and a
/// bare-name entry to the same patch for every version. Either way the version
/// cannot change the answer.
fn patch_selects_on_version(group: Option<&PatchGroup>) -> bool {
    group.is_some_and(|group| !group.exact.is_empty() || !group.range.is_empty())
}

/// Bucket `hashes` the way the resolver buckets configured patches.
///
/// The patch file path is left out: callers here only match keys and hashes,
/// and the hashes `pnpm_config::Config::patched_dependency_hashes` or the
/// lockfile already hold are the only payload needed, so no patch file is read
/// twice.
///
/// `None` for a key whose version segment is neither a version nor a range,
/// leaving `ERR_PNPM_PATCH_NON_SEMVER_RANGE` to the resolver.
#[must_use]
pub fn patch_groups_from_hashes(hashes: &BTreeMap<String, String>) -> Option<PatchGroupRecord> {
    group_patched_dependencies(
        hashes
            .iter()
            .map(|(key, hash)| {
                (key.clone(), PatchInput { hash: hash.clone(), patch_file_path: None })
            }),
    )
    .ok()
}

/// The patch keys in `patch_groups` that match a package the lockfile records,
/// matched the way the resolver matches them.
///
/// `None` when a locked package matches more than one configured range, so the
/// caller falls back and lets the resolver raise `ERR_PNPM_PATCH_KEY_CONFLICT`
/// instead of quietly picking a winner.
#[must_use]
pub fn applied_patch_keys<'a>(
    lockfile: &Lockfile,
    patch_groups: &'a PatchGroupRecord,
) -> Option<BTreeSet<&'a str>> {
    let Some(snapshots) = lockfile.snapshots.as_ref() else {
        return Some(BTreeSet::new());
    };
    let mut applied = BTreeSet::new();
    for key in snapshots.keys() {
        let (name, version) = name_version_from_package_key(key, lockfile.packages.as_ref());
        if let Some(info) = get_patch_info(Some(patch_groups), &name, &version).ok()? {
            applied.insert(info.key.as_str());
        }
    }
    Some(applied)
}

#[cfg(test)]
mod tests;
