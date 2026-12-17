//! Stable content hash of an in-memory [`Lockfile`].
//!
//! Used by the verification cache to recognise the
//! same lockfile across paths, committed-then-restored CI checkouts,
//! parallel git worktrees, lockfile copies. The same parsed
//! [`Lockfile`] must yield the same hash every time regardless of
//! how the underlying YAML was ordered when written.
//!
//! Upstream uses `@pnpm/crypto.object-hasher`'s `hashObject` (a
//! sha256-base64 streamed through the `object-hash` npm package with
//! `unorderedObjects: true`). Pacquet's implementation is functionally
//! equivalent but format-divergent: it hashes the lockfile's
//! [canonical JSON](canonical_json) with sha256 and outputs **hex** (not
//! base64). Cross-stack cache hits are not expected (each stack reads its
//! own records out of the shared JSONL) and the per-stack determinism is
//! what the cache contract actually requires.

use std::collections::{
    BTreeMap,
    HashSet,
};

use canonical_json::{
    RootEntrySubstitute,
    to_canonical_json,
    write_canonical_json,
};
use pnpm_lockfile::Lockfile;
use sha2::{
    Digest,
    Sha256,
};

mod canonical_json;

/// Sha256 hex digest of the lockfile content.
///
/// The same on-write normalization the writer applies runs first, so an
/// in-memory lockfile hashes to what it will hash to once saved and read
/// back, which is what lets an install record the verification its
/// successor looks up.
#[must_use]
#[expect(
    clippy::missing_panics_doc,
    reason = "every map in a lockfile has string keys, and `Sha256` never fails a write"
)]
pub fn hash_lockfile(lockfile: &Lockfile) -> String {
    let mut hasher = Sha256::new();
    write_canonical_json(lockfile, pruned_time(lockfile), &mut hasher)
        .expect("every map in a lockfile has string keys, and Sha256 never fails a write");
    format!("{:x}", hasher.finalize())
}

/// The canonical JSON of the lockfile's `time:` map after pruning, which
/// keeps only the importers' direct dependencies. `None` when there is
/// nothing to prune.
fn pruned_time(lockfile: &Lockfile) -> Option<RootEntrySubstitute> {
    let time = lockfile.time
        .as_ref()
        .filter(|time| !time.is_empty())?;
    let direct_dep_paths = direct_dep_paths(lockfile);
    let retained: BTreeMap<&str, &String> = time
        .iter()
        .filter(|(dep_path, _)| direct_dep_paths.contains(*dep_path))
        .map(|(dep_path, date)| (dep_path.as_str(), date))
        .collect();
    let json = to_canonical_json(&retained).expect("time keys are strings");
    Some(RootEntrySubstitute { key: "time", json })
}

/// Every depPath the importers depend on directly, peer suffix stripped:
/// the keys a `time:` entry is allowed to carry. The same set
/// [`pnpm_lockfile::prune_time`] keeps on save, computed from the typed
/// importers instead of a serialized document.
fn direct_dep_paths(lockfile: &Lockfile) -> HashSet<String> {
    let mut dep_paths = HashSet::new();
    for importer in lockfile.importers.values() {
        let groups =
            [&importer.dependencies, &importer.dev_dependencies, &importer.optional_dependencies];
        for dependencies in groups.into_iter().flatten() {
            for (alias, dependency) in dependencies {
                if let Some(key) = dependency.version.resolved_key(alias) {
                    dep_paths.insert(key.without_peer().to_string());
                }
            }
        }
    }
    dep_paths
}

#[cfg(test)]
mod tests;
