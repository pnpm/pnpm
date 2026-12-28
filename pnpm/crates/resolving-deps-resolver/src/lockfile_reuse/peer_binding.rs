//! The prior lockfile's binding of a peer hoisted to an importer.

use super::prior_child_key;
use pnpm_fs::lexical_normalize;
use pnpm_lockfile::{
    Lockfile,
    LockfileEntries,
    PeerProviderCache,
    PkgName,
    PkgNameVerPeer,
    RegistryContext,
    SnapshotEntry,
    importer_link_target,
};
use pnpm_package_manifest::DependencyGroup;
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// The snapshot key the prior lockfile binds peer `alias` to, for a peer
/// hoisted at `bare_specifier` by the importer whose [`importer_closure`] is
/// `reached`. `None` unless every reached snapshot that binds `alias` as its
/// own peer, at a version admitting `bare_specifier`, binds the same package.
/// Variants of that package that differ only in their own peers agree, and
/// the least key is returned.
pub(crate) fn locked_peer_binding_key(
    lockfile: &Lockfile,
    reached: &HashSet<PkgNameVerPeer>,
    (alias, bare_specifier): (&str, &str),
    registries: &RegistryContext,
    providers: &PeerProviderCache,
) -> Option<PkgNameVerPeer> {
    let name: PkgName = alias.parse().ok()?;
    let snapshots = lockfile.snapshots.as_ref()?;
    let entries = LockfileEntries::from(lockfile);
    let mut bound: Option<PkgNameVerPeer> = None;
    for key in reached {
        let Some(child) =
            prior_child_key(Some(lockfile), snapshots.get(key)?, alias, bare_specifier, registries)
        else {
            continue;
        };
        if !entries
            .own_peer_bindings(key)
            .binds_with_cache(&name, Some(providers))
        {
            continue;
        }
        bound = match bound {
            None => Some(child),
            Some(existing) if !same_package(&existing, &child) => return None,
            Some(existing) => Some(std::cmp::min_by_key(existing, child, ToString::to_string)),
        };
    }
    bound
}

/// Whether two snapshot keys name the same package artifact: one version,
/// registry, and patch, whatever peers each variant binds.
fn same_package(left: &PkgNameVerPeer, right: &PkgNameVerPeer) -> bool {
    left.without_peer() == right.without_peer()
        && left.suffix.patch_group() == right.suffix.patch_group()
}

/// Importer id by the absolute directory a `link:` to that importer
/// resolves to, see [`importer_link_target`].
pub(crate) struct LinkedImporters {
    lockfile_dir: PathBuf,
    by_dir: HashMap<PathBuf, String>,
}

impl LinkedImporters {
    pub(crate) fn of(lockfile: &Lockfile, lockfile_dir: &Path) -> Self {
        let by_dir = lockfile.importers
            .iter()
            .map(|(id, importer)| {
                (
                    lexical_normalize(&lockfile_dir.join(importer_link_target(id, importer))),
                    id.clone(),
                )
            })
            .collect();
        Self { lockfile_dir: lockfile_dir.to_path_buf(), by_dir }
    }

    /// The importer `target` names. A relative target is resolved against
    /// `base`, which is relative to the lockfile directory.
    fn resolve(&self, base: &str, target: &str) -> Option<&String> {
        let target = Path::new(target);
        let directory = if target.is_absolute() {
            lexical_normalize(target)
        } else {
            lexical_normalize(&self.lockfile_dir.join(base).join(target))
        };
        self.by_dir.get(&directory)
    }
}

/// The snapshot keys importer `importer_id` reaches through its dependencies
/// and their snapshots' `dependencies` and `optionalDependencies`. A `link:`
/// edge continues into the importer it points at, through that importer's
/// production and optional dependencies only, since it is installed as a
/// package. An importer's relative link is resolved against that importer, a
/// snapshot's against the lockfile directory.
pub(crate) fn importer_closure(
    lockfile: &Lockfile,
    linked_importers: &LinkedImporters,
    importer_id: String,
) -> HashSet<PkgNameVerPeer> {
    let mut walk = ClosureWalk {
        lockfile,
        linked_importers,
        importer_queue: Vec::new(),
        visited_importers: HashSet::new(),
        snapshot_queue: Vec::new(),
        reached: HashSet::new(),
    };
    walk.visit_importer(importer_id, &ALL_GROUPS);
    loop {
        while let Some(id) = walk.importer_queue.pop() {
            walk.visit_importer(id, &PACKAGE_GROUPS);
        }
        let Some(key) = walk.snapshot_queue.pop() else { return walk.reached };
        walk.visit_snapshot(key);
    }
}

const ALL_GROUPS: [DependencyGroup; 3] =
    [DependencyGroup::Prod, DependencyGroup::Optional, DependencyGroup::Dev];
const PACKAGE_GROUPS: [DependencyGroup; 2] = [DependencyGroup::Prod, DependencyGroup::Optional];

struct ClosureWalk<'a> {
    lockfile: &'a Lockfile,
    linked_importers: &'a LinkedImporters,
    importer_queue: Vec<String>,
    visited_importers: HashSet<String>,
    snapshot_queue: Vec<PkgNameVerPeer>,
    reached: HashSet<PkgNameVerPeer>,
}

impl ClosureWalk<'_> {
    fn visit_importer(&mut self, id: String, groups: &[DependencyGroup]) {
        let lockfile = self.lockfile;
        let Some(importer) = lockfile.importers.get(&id) else { return };
        if self.visited_importers.contains(&id) {
            return;
        }
        for (alias, spec) in importer.dependencies_by_groups(groups.iter().copied()) {
            match spec.version.as_link_target() {
                Some(target) => self.enqueue_link(&id, target),
                None => self.snapshot_queue.extend(spec.version.resolved_key(alias)),
            }
        }
        self.visited_importers.insert(id);
    }

    fn visit_snapshot(&mut self, key: PkgNameVerPeer) {
        let lockfile = self.lockfile;
        let Some(snapshot) = lockfile.snapshots
            .as_ref()
            .and_then(|snapshots| snapshots.get(&key))
        else {
            return;
        };
        if !self.reached.insert(key) {
            return;
        }
        for (child, reference) in snapshot_children(snapshot) {
            match reference.as_link_target() {
                Some(target) => self.enqueue_link(".", target),
                None => self.snapshot_queue.extend(reference.resolve(child)),
            }
        }
    }

    fn enqueue_link(&mut self, base: &str, target: &str) {
        if let Some(id) = self.linked_importers.resolve(base, target) {
            self.importer_queue.push(id.clone());
        }
    }
}

/// The `dependencies` and `optionalDependencies` of `snapshot`.
pub(crate) fn snapshot_children(
    snapshot: &SnapshotEntry,
) -> impl Iterator<Item = (&PkgName, &pnpm_lockfile::SnapshotDepRef)> {
    [snapshot.dependencies.as_ref(), snapshot.optional_dependencies.as_ref()]
        .into_iter()
        .flatten()
        .flatten()
}
