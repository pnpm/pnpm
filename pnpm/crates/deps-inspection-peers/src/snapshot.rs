use std::collections::{
    HashMap,
    HashSet,
};

use node_semver::{
    Range,
    Version,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_lockfile::{
    LockfileResolution,
    PackageMetadata,
    PkgName,
    PkgNameVerPeer,
    PkgVerPeer,
    SnapshotDepRef,
    SnapshotEntry,
};
use pnpm_resolving_resolver_base::get_peer_version_range;

use crate::{
    ParentPkg,
    PeerIssues,
    linked::{
        LinkRoots,
        locked_package_version,
        record_bad_peer,
        record_missing_peer,
        resolve_link_version,
        resolve_peer_range,
    },
    ranges::{
        parse_range_to_intervals,
        preprocess_hyphen_ranges,
    },
};

/// A snapshot's peer verdict is shared. Its path from a project is specific
/// to that project, including when a cycle has several entry points.
#[derive(Default)]
pub(super) struct SnapshotReports {
    checked: HashSet<PkgNameVerPeer>,
    affected: HashMap<PkgNameVerPeer, AffectedSnapshot>,
}

struct AffectedSnapshot {
    package: ParentPkg,
    own: PeerIssues,
    children: Vec<PkgNameVerPeer>,
}

impl SnapshotReports {
    pub(super) fn check(
        &mut self,
        mut stack: Vec<PkgNameVerPeer>,
        snapshots: &HashMap<PkgNameVerPeer, SnapshotEntry>,
        packages: &HashMap<PkgNameVerPeer, PackageMetadata>,
        roots: &LinkRoots<'_>,
        catalogs: Option<&Catalogs>,
    ) {
        let mut parents: HashMap<PkgNameVerPeer, Vec<PkgNameVerPeer>> = HashMap::new();
        let mut affected = Vec::new();
        while let Some(key) = stack.pop() {
            if !self.checked.insert(key.clone()) {
                affected.extend(self.affected.contains_key(&key).then_some(key));
                continue;
            }
            let snapshot = snapshots.get(&key);
            let mut issues = PeerIssues::default();
            check_snapshot_peers(SnapshotPeers {
                key: &key,
                snapshot,
                packages,
                roots,
                catalogs,
                issues: &mut issues,
            });
            if !issues.bad.is_empty() || !issues.missing.is_empty() {
                affected.push(key.clone());
                self.affected.insert(
                    key.clone(),
                    AffectedSnapshot::new(&key, packages, roots, issues),
                );
            }
            for child in child_keys(snapshot) {
                parents
                    .entry(child.clone())
                    .or_default()
                    .push(key.clone());
                stack.push(child);
            }
        }
        self.connect(affected, parents, snapshots, packages, roots);
    }

    /// Follow reverse edges so each project only revisits paths to an issue.
    /// A back edge can reach an issue discovered later in the same walk.
    fn connect(
        &mut self,
        mut pending: Vec<PkgNameVerPeer>,
        mut parents: HashMap<PkgNameVerPeer, Vec<PkgNameVerPeer>>,
        snapshots: &HashMap<PkgNameVerPeer, SnapshotEntry>,
        packages: &HashMap<PkgNameVerPeer, PackageMetadata>,
        roots: &LinkRoots<'_>,
    ) {
        let mut changed = HashSet::new();
        while let Some(key) = pending.pop() {
            for parent in parents.remove(&key).unwrap_or_default() {
                if !changed.insert(parent.clone()) {
                    continue;
                }
                self.affected
                    .entry(parent.clone())
                    .or_insert_with(|| {
                        AffectedSnapshot::new(&parent, packages, roots, PeerIssues::default())
                    });
                pending.push(parent);
            }
        }
        for key in changed {
            let children = child_keys(snapshots.get(&key))
                .filter(|child| self.affected.contains_key(child))
                .collect();
            self.affected.get_mut(&key).unwrap().children = children;
        }
    }

    pub(super) fn report(&self, initial_keys: &[PkgNameVerPeer], issues: &mut PeerIssues) {
        let mut stack: Vec<_> = initial_keys
            .iter()
            .map(|key| (key, 0))
            .collect();
        let mut parents = Vec::new();
        let mut visited = HashSet::new();
        while let Some((key, depth)) = stack.pop() {
            let Some(node) = self.affected.get(key) else { continue };
            if !visited.insert(key) {
                continue;
            }
            parents.truncate(depth);
            parents.push(node.package.clone());
            node.report(&parents, issues);
            stack.extend(
                node.children
                    .iter()
                    .map(|child| (child, depth + 1)),
            );
        }
    }
}

impl AffectedSnapshot {
    fn new(
        key: &PkgNameVerPeer,
        packages: &HashMap<PkgNameVerPeer, PackageMetadata>,
        roots: &LinkRoots<'_>,
        own: PeerIssues,
    ) -> Self {
        Self {
            package: ParentPkg {
                name: key.name.to_string(),
                version: get_pkg_version(key, packages, roots),
            },
            own,
            children: Vec::new(),
        }
    }

    fn report(&self, parents: &[ParentPkg], issues: &mut PeerIssues) {
        for (name, entries) in &self.own.bad {
            let reported = issues.bad.entry(name.clone()).or_default();
            for issue in entries {
                reported.push(crate::BadPeerIssue { parents: parents.to_vec(), ..issue.clone() });
            }
        }
        for (name, entries) in &self.own.missing {
            let reported = issues.missing.entry(name.clone()).or_default();
            for issue in entries {
                reported.push(crate::MissingPeerIssue {
                    parents: parents.to_vec(),
                    ..issue.clone()
                });
            }
        }
    }
}

struct SnapshotPeers<'a> {
    key: &'a PkgNameVerPeer,
    snapshot: Option<&'a SnapshotEntry>,
    packages: &'a HashMap<PkgNameVerPeer, PackageMetadata>,
    roots: &'a LinkRoots<'a>,
    catalogs: Option<&'a Catalogs>,
    issues: &'a mut PeerIssues,
}

/// Record every peer dependency the package declares that its snapshot
/// leaves unsatisfied.
fn check_snapshot_peers(inputs: SnapshotPeers<'_>) {
    let issues = inputs.issues;
    let Some(meta) = inputs.packages.get(&inputs.key.without_peer()) else { return };
    let Some(peers) = &meta.peer_dependencies else { return };

    for (peer_name, peer_range) in peers {
        let peer_range = wanted_peer_range(meta, peer_name, peer_range, inputs.catalogs);
        let optional = meta.peer_dependencies_meta
            .as_ref()
            .and_then(|meta_map| meta_map.get(peer_name))
            .is_some_and(|peer_meta| peer_meta.optional);

        let Ok(peer_pkg_name) = peer_name.parse::<PkgName>() else { continue };
        let dep_ref = inputs.snapshot.and_then(|entry| snapshot_dependency(entry, &peer_pkg_name));
        let Some(dep_ref) = dep_ref else {
            record_missing_peer(issues, peer_name, &[], optional, &peer_range);
            continue;
        };

        let Some(found_version) =
            resolved_snapshot_version(dep_ref, &peer_pkg_name, inputs.packages, inputs.roots)
        else {
            continue;
        };
        record_bad_peer(issues, peer_name, &[], optional, &peer_range, found_version);
    }
}

fn wanted_peer_range(
    meta: &PackageMetadata,
    peer_name: &str,
    peer_range: &str,
    catalogs: Option<&Catalogs>,
) -> String {
    // The lockfile records a directory package's peers as written. A range
    // the catalogs cannot resolve is kept, and so reported as unmet.
    if !matches!(meta.resolution, LockfileResolution::Directory(_)) {
        return get_peer_version_range(peer_range);
    }
    let resolved = resolve_peer_range(peer_name, peer_range, catalogs)
        .unwrap_or_else(|_| peer_range.to_string());
    get_peer_version_range(&resolved)
}

pub(super) fn snapshot_dependency<'a>(
    snapshot: &'a SnapshotEntry,
    name: &PkgName,
) -> Option<&'a SnapshotDepRef> {
    snapshot.dependencies
        .as_ref()
        .and_then(|deps| deps.get(name))
        .or_else(|| {
            snapshot.optional_dependencies
                .as_ref()
                .and_then(|deps| deps.get(name))
        })
}

/// Resolve a snapshot peer's package version, preferring package metadata.
pub(crate) fn resolved_snapshot_version(
    dep_ref: &SnapshotDepRef,
    peer_name: &PkgName,
    packages: &HashMap<PkgNameVerPeer, PackageMetadata>,
    roots: &LinkRoots<'_>,
) -> Option<String> {
    if let Some(key) = dep_ref.resolve(peer_name) {
        return Some(get_pkg_version(&key, packages, roots));
    }
    let link_target = dep_ref.as_link_target()?;
    Some(
        resolve_link_version(roots.lockfile, roots, link_target)
            .unwrap_or_else(|| format!("link:{link_target}")),
    )
}

pub(super) fn child_keys(
    snapshot: Option<&SnapshotEntry>,
) -> impl Iterator<Item = PkgNameVerPeer> + '_ {
    snapshot
        .into_iter()
        .flat_map(|snapshot| {
            snapshot.dependencies
                .iter()
                .flat_map(|deps| deps.iter())
                .chain(snapshot.optional_dependencies.iter().flat_map(|deps| deps.iter()))
        })
        .filter_map(|(alias, dep_ref)| dep_ref.resolve(alias))
}

fn get_pkg_version(
    key: &PkgNameVerPeer,
    packages: &HashMap<PkgNameVerPeer, PackageMetadata>,
    roots: &LinkRoots<'_>,
) -> String {
    packages
        .get(&key.without_peer())
        .and_then(|meta| locked_package_version(meta, roots.lockfile, roots))
        .unwrap_or_else(|| extract_peer_version(&key.suffix))
}

pub(super) fn extract_peer_version(ver_peer: &PkgVerPeer) -> String {
    ver_peer
        .registry_qualified()
        .map(|(_, version)| version.to_string())
        .unwrap_or_else(|| ver_peer.version().to_string())
}

pub(super) fn satisfies(version: &str, range: &str) -> bool {
    if range == "*" {
        return true;
    }
    let Ok(parsed_version) = Version::parse(version) else {
        return version == range;
    };
    let Ok(parsed_range) = Range::parse(range) else {
        return version == range;
    };
    if parsed_version.satisfies(&parsed_range) {
        return true;
    }
    if !parsed_version.is_prerelease() {
        return false;
    }
    // pnpm asks semver for `includePrerelease`, which drops the rule
    // that a prerelease only satisfies a comparator carrying a
    // prerelease of its own `major.minor.patch`, `node-semver`'s Rust
    // port applies that rule unconditionally. What is left is the plain
    // bound check, and ordering still holds: `18.3.0-canary` satisfies
    // `^18.0.0`, while `2.0.0-beta.1` stays below `>=2.0.0`.
    parse_range_to_intervals(&preprocess_hyphen_ranges(range))
        .is_some_and(|intervals| {
            intervals
                .iter()
                .any(|interval| interval.contains(&parsed_version))
        })
}
