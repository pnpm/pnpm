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

use canonical_json::{
    RootEntrySubstitute,
    to_canonical_json,
    write_canonical_json,
};
use pnpm_lockfile::Lockfile;
use serde::Serialize;
use serde_json::{
    Map,
    Value,
};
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

/// The canonical JSON of the lockfile's `time:` map after
/// [`pnpm_lockfile::prune_time`], which reads the sections lowered here.
/// `None` when there is nothing to prune.
fn pruned_time(lockfile: &Lockfile) -> Option<RootEntrySubstitute> {
    let time = lockfile.time
        .as_ref()
        .filter(|time| !time.is_empty())?;
    let mut document = Map::new();
    document.insert("importers".into(), lower(&lockfile.importers));
    if let Some(catalogs) = &lockfile.catalogs {
        document.insert("catalogs".into(), lower(catalogs));
    }
    if let Some(settings) = &lockfile.settings {
        document.insert("settings".into(), lower(settings));
    }
    document.insert("time".into(), lower(time));
    let mut document = Value::Object(document);
    pnpm_lockfile::prune_time(&mut document);
    let json = to_canonical_json(&document["time"], None).expect("time keys are strings");
    Some(RootEntrySubstitute { key: "time", json })
}

fn lower<Section: Serialize>(section: &Section) -> Value {
    serde_json::to_value(section).expect("lockfile sections lower to JSON")
}

#[cfg(test)]
mod tests;
