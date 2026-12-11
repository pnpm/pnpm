//! On-disk verification cache.
//!
//! Two-index JSONL log at `<cache_dir>/lockfile-verified.jsonl`:
//!
//! - **by content hash**, recognizes the same lockfile across paths
//!   (worktrees, CI checkouts that reset stat fields, lockfile
//!   copies).
//! - **by absolute path**, same-machine stat shortcut. When the
//!   cached entry's `(size, mtime_ns, inode)` matches the current
//!   stat, trust the cached hash and skip reading the lockfile
//!   altogether.
//!
//! Every active verifier must still agree that the cached policy
//! snapshot is trustworthy under what it currently demands; that's
//! what [`ResolutionVerifier::can_trust_past_check`] decides.
//!
//! All IO is synchronous. The cache is consulted once before the
//! verifier fan-out and recorded once after; the brief blocking
//! `read` / `stat` calls don't overlap with any other in-flight
//! install work.
//!
//! [`ResolutionVerifier::can_trust_past_check`]: pnpm_resolving_resolver_base::ResolutionVerifier::can_trust_past_check

use jiff::Timestamp;
use pnpm_resolving_resolver_base::ResolutionVerifier;
use serde::{
    Deserialize,
    Serialize,
};
use serde_json::Value as JsonValue;
use std::{
    collections::HashMap,
    fs::{
        self,
        OpenOptions,
    },
    io::{
        self,
        Write,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::{
        Arc,
        atomic::{
            AtomicU64,
            Ordering,
        },
    },
    time::SystemTime,
};

/// File name of the cache, relative to `cache_dir`. Shared with pnpm so a
/// pnpm-populated cache file is readable from pacquet and vice versa.
pub const CACHE_FILE_NAME: &str = "lockfile-verified.jsonl";

/// Hard cap on records the cache file holds after compaction.
/// A developer machine that touches a thousand distinct
/// `(path, content)` tuples is far past steady state.
pub const MAX_CACHE_ENTRIES: usize = 1000;

/// Compaction trigger in bytes. Records cluster around a few hundred
/// bytes; a 1.5 KiB-per-entry budget translates to ~1.5 MB with
/// generous slack so we don't trigger a rewrite on every append once
/// the cap is crossed.
pub const COMPACT_TRIGGER_BYTES: u64 = (MAX_CACHE_ENTRIES as u64) * 1024 * 3 / 2;

/// One verified lockfile snapshot persisted to the JSONL log. The wire
/// shape is shared with pnpm field-for-field so the two stacks share a
/// cache file (pacquet reads pnpm's records and vice versa, even though
/// the hash values are unlikely to collide, the stat shortcut still hits
/// across both).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheRecord {
    pub lockfile: CacheLockfile,
    /// ISO-8601 timestamp of when the verification ran.
    #[serde(rename = "verifiedAt")]
    pub verified_at: String,
    /// Merged policy snapshot that passed when the verification ran.
    /// Every active [`ResolutionVerifier`]'s `policy()` contribution
    /// merges into the same map.
    pub policy: serde_json::Map<String, JsonValue>,
}

/// Lockfile identity slot inside a [`CacheRecord`]. Stat fields are
/// stringified because they can exceed `Number.MAX_SAFE_INTEGER` on
/// large filesystems / older nodes; pacquet keeps the same wire shape
/// for cross-stack compat. `inode = "0"` on platforms where the
/// concept doesn't apply (Windows).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheLockfile {
    /// sha256-hex of the lockfile content. Primary index key.
    pub hash: String,
    /// Absolute path the cache last saw this content at. Secondary
    /// index key for the stat fast path.
    pub path: String,
    /// File size in bytes.
    pub size: u64,
    /// Lockfile mtime in nanoseconds, stringified (JSON numbers lose
    /// ns precision).
    #[serde(rename = "mtimeNs")]
    pub mtime_ns: String,
    /// Lockfile ctime in nanoseconds, stringified (`"0"` on Windows).
    #[serde(default, rename = "ctimeNs")]
    pub ctime_ns: String,
    /// Filesystem inode, stringified. `"0"` on platforms without
    /// inodes (Windows).
    pub inode: String,
}

/// Result of a [`try_lockfile_verification_cache`] lookup. `hit ==
/// true` lets the caller skip the verifier fan-out; `precomputed`
/// carries the stat + hash that the lookup already computed so the
/// matching [`record_verification`] call can skip re-doing them on
/// the miss-then-record path.
#[derive(Debug, Default, Clone)]
pub struct CacheLookupResult {
    pub hit: bool,
    /// ISO-8601 timestamp of the verification run the hit is reusing.
    /// `Some` only on a hit, and only when the record carries a
    /// non-empty timestamp.
    pub verified_at: Option<String>,
    pub precomputed: CachePrecomputed,
}

/// Precomputed lockfile fingerprint values shared between
/// [`try_lockfile_verification_cache`] and [`record_verification`].
#[derive(Debug, Default, Clone)]
pub struct CachePrecomputed {
    pub stat: Option<LockfileStat>,
    pub hash: Option<String>,
}

/// Stat fields the cache compares to decide whether the file at a
/// previously-cached path is still the file we saw. Cross-machine
/// values are meaningless; a fresh CI checkout that resets mtime
/// falls through to the content-hash lookup, which is the point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockfileStat {
    pub size: u64,
    pub mtime_ns: String,
    pub ctime_ns: String,
    pub inode: String,
}

/// File path and optional read-time [`LockfileStat`] for the lockfile being verified.
#[derive(Debug, Clone, Copy)]
pub struct LockfileCacheSource<'a> {
    pub path: &'a Path,
    pub stat: Option<&'a LockfileStat>,
}

/// Try to confirm a cached verification covers the lockfile as it
/// currently sits on disk **and** the policies currently in effect.
/// Returns `hit: true` so the caller can skip the verifier fan-out;
/// `hit: false` means the caller should run the gate and persist the
/// result with [`record_verification`].
///
/// `hash_lockfile` is a lazy closure: it's invoked only when the
/// stat shortcut doesn't apply, so a warm-stat install never pays
/// the hash cost. The closure is `FnMut` so callers can wrap a
/// memoised hash that's reused between the lookup and a
/// downstream [`record_verification`] call.
pub fn try_lockfile_verification_cache(
    cache_dir: &Path,
    lockfile_path: &Path,
    verifiers: &[Arc<dyn ResolutionVerifier>],
    hash_lockfile: impl FnMut() -> String,
) -> CacheLookupResult {
    let Some(stat) = stat_lockfile(lockfile_path) else {
        return CacheLookupResult::default();
    };
    try_lockfile_verification_cache_with_stat(
        cache_dir,
        lockfile_path,
        stat,
        verifiers,
        hash_lockfile,
    )
}

/// [`try_lockfile_verification_cache`] using a [`LockfileStat`] captured from
/// the open file handle that produced the lockfile, avoiding a separate `stat`.
pub fn try_lockfile_verification_cache_with_stat(
    cache_dir: &Path,
    lockfile_path: &Path,
    stat: LockfileStat,
    verifiers: &[Arc<dyn ResolutionVerifier>],
    mut hash_lockfile: impl FnMut() -> String,
) -> CacheLookupResult {
    let Ok(indexes) = read_cache(cache_dir) else {
        // A corrupt cache file should never block the install;
        // fall through to verification so the gate still runs.
        // Keep the captured stat so post-verification recording still
        // describes the lockfile that was checked.
        return CacheLookupResult {
            hit: false,
            verified_at: None,
            precomputed: CachePrecomputed { stat: Some(stat), hash: None },
        };
    };

    let path_key = lockfile_path.to_string_lossy().to_string();

    if let Some(record) = indexes.by_path.get(&path_key)
        && stat_matches(&stat, &record.lockfile)
    {
        let hit = every_verifier_trusts_cached_run(record, verifiers);
        return CacheLookupResult {
            hit,
            verified_at: (hit && !record.verified_at.is_empty()).then(|| {
                record.verified_at.clone()
            }),
            precomputed: CachePrecomputed {
                stat: Some(stat),
                hash: Some(record.lockfile.hash.clone()),
            },
        };
    }

    let hash = hash_lockfile();
    let Some(record) = trusted_record_by_hash(&indexes, &hash, verifiers) else {
        return CacheLookupResult {
            hit: false,
            verified_at: None,
            precomputed: CachePrecomputed { stat: Some(stat), hash: Some(hash) },
        };
    };

    let refreshed = refresh_record_path(cache_dir, record, path_key, &stat);

    CacheLookupResult {
        hit: true,
        verified_at: (!refreshed.verified_at.is_empty()).then(|| {
            refreshed.verified_at.clone()
        }),
        precomputed: CachePrecomputed { stat: Some(stat), hash: Some(hash) },
    }
}

/// Refresh the path index for the next stat-only lookup. An append failure
/// loses only the shortcut; the trusted content verdict remains valid.
fn refresh_record_path(
    cache_dir: &Path,
    record: &CacheRecord,
    path_key: String,
    stat: &LockfileStat,
) -> CacheRecord {
    let refreshed = CacheRecord {
        lockfile: CacheLockfile {
            hash: record.lockfile.hash.clone(),
            path: path_key,
            size: stat.size,
            mtime_ns: stat.mtime_ns.clone(),
            ctime_ns: stat.ctime_ns.clone(),
            inode: stat.inode.clone(),
        },
        verified_at: record.verified_at.clone(),
        policy: record.policy.clone(),
    };
    let _ = append_record(cache_dir, &refreshed);

    refreshed
}

/// Look up a verification by content hash without consulting any
/// lockfile path or filesystem metadata.
pub(crate) fn lockfile_verification_is_cached_by_hash(
    cache_dir: &Path,
    hash: &str,
    verifiers: &[Arc<dyn ResolutionVerifier>],
) -> bool {
    let Ok(indexes) = read_cache(cache_dir) else { return false };
    trusted_record_by_hash(&indexes, hash, verifiers).is_some()
}

/// Content-only counterpart to [`try_lockfile_verification_cache`] for
/// lockfiles that do not correspond to a single unchanged on-disk file.
pub(crate) fn try_lockfile_verification_cache_by_hash(
    cache_dir: &Path,
    verifiers: &[Arc<dyn ResolutionVerifier>],
    mut hash_lockfile: impl FnMut() -> String,
) -> CacheLookupResult {
    let Ok(indexes) = read_cache(cache_dir) else {
        return CacheLookupResult::default();
    };
    let hash = hash_lockfile();
    let Some(record) = trusted_record_by_hash(&indexes, &hash, verifiers) else {
        return CacheLookupResult {
            hit: false,
            verified_at: None,
            precomputed: CachePrecomputed { stat: None, hash: Some(hash) },
        };
    };
    CacheLookupResult {
        hit: true,
        verified_at: (!record.verified_at.is_empty()).then(|| record.verified_at.clone()),
        precomputed: CachePrecomputed { stat: None, hash: Some(hash) },
    }
}

/// Persist a successful content-only verification without a path/stat index entry.
pub(crate) fn record_verification_by_hash(
    cache_dir: &Path,
    verifiers: &[Arc<dyn ResolutionVerifier>],
    mut hash_lockfile: impl FnMut() -> String,
    precomputed: CachePrecomputed,
) {
    let hash = precomputed.hash.unwrap_or_else(&mut hash_lockfile);
    let record = CacheRecord {
        lockfile: CacheLockfile {
            hash,
            path: String::new(),
            size: 0,
            mtime_ns: String::new(),
            ctime_ns: String::new(),
            inode: String::new(),
        },
        verified_at: now_rfc3339(),
        policy: merge_policies(verifiers),
    };
    if append_record(cache_dir, &record).is_err() {
        return;
    }
    maybe_compact_cache(cache_dir);
}

/// Persist a successful verification.
///
/// Reuses `precomputed.stat` and `precomputed.hash` from a prior
/// [`try_lockfile_verification_cache`] call so the miss-then-record
/// path doesn't re-stat / re-hash the lockfile. When either is
/// missing, the function falls back to computing it. A
/// stat-after-the-fact failure (file disappeared since verification
/// began) silently drops the record, the gate already passed, the
/// install proceeds without the speedup next time.
pub fn record_verification(
    cache_dir: &Path,
    lockfile_path: &Path,
    verifiers: &[Arc<dyn ResolutionVerifier>],
    mut hash_lockfile: impl FnMut() -> String,
    precomputed: CachePrecomputed,
) {
    let Some(stat) = precomputed.stat.or_else(|| stat_lockfile(lockfile_path)) else { return };
    let hash = precomputed.hash.unwrap_or_else(&mut hash_lockfile);
    let record = CacheRecord {
        lockfile: CacheLockfile {
            hash,
            path: lockfile_path.to_string_lossy().to_string(),
            size: stat.size,
            mtime_ns: stat.mtime_ns,
            ctime_ns: stat.ctime_ns,
            inode: stat.inode,
        },
        verified_at: now_rfc3339(),
        policy: merge_policies(verifiers),
    };
    if append_record(cache_dir, &record).is_err() {
        return;
    }
    maybe_compact_cache(cache_dir);
}

struct CacheIndexes {
    /// Latest record per content hash, primary lookup.
    by_hash: HashMap<String, CacheRecord>,
    /// Latest record per absolute path, same-machine stat fast path.
    by_path: HashMap<String, CacheRecord>,
}

fn trusted_record_by_hash<'a>(
    indexes: &'a CacheIndexes,
    hash: &str,
    verifiers: &[Arc<dyn ResolutionVerifier>],
) -> Option<&'a CacheRecord> {
    let record = indexes.by_hash.get(hash)?;
    every_verifier_trusts_cached_run(record, verifiers).then_some(record)
}

/// Read the cache file, building both indexes in one pass. Records
/// are walked in file order so the last record for any key wins.
/// Returns empty indexes on `NotFound`; propagates other IO errors so
/// the caller can downgrade them to "no cache".
fn read_cache(cache_dir: &Path) -> io::Result<CacheIndexes> {
    let cache_file_path = cache_dir.join(CACHE_FILE_NAME);
    let contents = match fs::read_to_string(&cache_file_path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(CacheIndexes { by_hash: HashMap::new(), by_path: HashMap::new() });
        }
        Err(error) => return Err(error),
    };
    let mut by_hash = HashMap::new();
    let mut by_path = HashMap::new();
    for parsed in contents.lines().filter_map(parse_cache_line) {
        by_hash.insert(parsed.lockfile.hash.clone(), parsed.clone());
        if !parsed.lockfile.path.is_empty() {
            by_path.insert(parsed.lockfile.path.clone(), parsed);
        }
    }
    Ok(CacheIndexes { by_hash, by_path })
}

fn parse_cache_line(line: &str) -> Option<CacheRecord> {
    if line.is_empty() {
        return None;
    }
    let parsed: CacheRecord = serde_json::from_str(line).ok()?;
    (!parsed.lockfile.hash.is_empty()).then_some(parsed)
}

/// Extract [`LockfileStat`] from open-file or path [`fs::Metadata`].
#[must_use]
pub fn stat_from_metadata(metadata: &fs::Metadata) -> LockfileStat {
    let size = metadata.len();
    let mtime_ns = metadata
        .modified()
        .ok()
        .map(|modified| modified.duration_since(SystemTime::UNIX_EPOCH))
        .and_then(Result::ok)
        .map(|duration| duration.as_nanos())
        .map(|text| text.to_string())
        .unwrap_or_else(|| "0".to_string());
    let ctime_ns = ctime_of(metadata);
    let inode = inode_of(metadata);
    LockfileStat { size, mtime_ns, ctime_ns, inode }
}

fn stat_lockfile(lockfile_path: &Path) -> Option<LockfileStat> {
    let metadata = fs::metadata(lockfile_path).ok()?;
    Some(stat_from_metadata(&metadata))
}

#[cfg(unix)]
fn ctime_of(metadata: &fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    i128::from(metadata.ctime())
        .saturating_mul(1_000_000_000)
        .saturating_add(i128::from(metadata.ctime_nsec()))
        .max(0)
        .to_string()
}

#[cfg(not(unix))]
fn ctime_of(_metadata: &fs::Metadata) -> String {
    "0".to_string()
}

#[cfg(unix)]
fn inode_of(metadata: &fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    metadata.ino().to_string()
}

#[cfg(not(unix))]
fn inode_of(_metadata: &fs::Metadata) -> String {
    // Windows has no inode equivalent the cache wants to compare
    // against; leaving the slot empty ("0") keeps the stat shortcut
    // working on Unix and degrades to content-hash on Windows.
    "0".to_string()
}

fn stat_matches(stat: &LockfileStat, lockfile: &CacheLockfile) -> bool {
    stat.size == lockfile.size
        && stat.mtime_ns == lockfile.mtime_ns
        && (!cfg!(unix) || stat.ctime_ns == lockfile.ctime_ns)
        && stat.inode == lockfile.inode
}

fn every_verifier_trusts_cached_run(
    record: &CacheRecord,
    verifiers: &[Arc<dyn ResolutionVerifier>],
) -> bool {
    verifiers
        .iter()
        .all(|verifier| verifier.can_trust_past_check(&record.policy))
}

fn merge_policies(verifiers: &[Arc<dyn ResolutionVerifier>]) -> serde_json::Map<String, JsonValue> {
    let mut merged = serde_json::Map::new();
    for verifier in verifiers {
        for (key, value) in verifier.policy() {
            merged.insert(key.clone(), value.clone());
        }
    }
    merged
}

fn now_rfc3339() -> String {
    pnpm_time::format_millis(Timestamp::now())
}

/// Append a record to the cache file. Single-line writes are atomic
/// on POSIX and NTFS, so concurrent pnpm / pacquet processes can
/// write without coordination.
fn append_record(cache_dir: &Path, record: &CacheRecord) -> io::Result<()> {
    fs::create_dir_all(cache_dir)?;
    let line = format!("{}\n", serde_json::to_string(record).map_err(io::Error::other)?);
    let cache_file_path = cache_dir.join(CACHE_FILE_NAME);
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&cache_file_path)?
        .write_all(line.as_bytes())
}

fn maybe_compact_cache(cache_dir: &Path) {
    let cache_file_path = cache_dir.join(CACHE_FILE_NAME);
    let size = match fs::metadata(&cache_file_path) {
        Ok(meta) => meta.len(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(_) => return,
    };
    if size <= COMPACT_TRIGGER_BYTES {
        return;
    }
    let Ok(contents) = fs::read_to_string(&cache_file_path) else { return };

    let kept = newest_records(&contents);
    let start = kept.len().saturating_sub(MAX_CACHE_ENTRIES);
    let mut new_contents = String::with_capacity(contents.len());
    for line in &kept[start..] {
        new_contents.push_str(line);
        new_contents.push('\n');
    }
    replace_cache_file(&cache_file_path, &new_contents);
}

/// The cache's records with every superseded and unreadable one dropped, in
/// their original order. The newest record for a lockfile wins, so the file is
/// read back to front and the survivors reversed.
fn newest_records(contents: &str) -> Vec<&str> {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut newest: Vec<&str> = Vec::new();
    for line in contents.lines().rev() {
        let Some(parsed) = parse_cache_line(line) else {
            continue;
        };
        if !seen.insert(format!("{}\x00{}", parsed.lockfile.path, parsed.lockfile.hash)) {
            continue;
        }
        newest.push(line);
    }
    newest.reverse();
    newest
}

/// Write to a sibling tempfile and rename, so a concurrent install cannot
/// observe a half-written file.
fn replace_cache_file(cache_file_path: &Path, contents: &str) {
    let temp_path = compact_temp_path(cache_file_path);
    if fs::write(&temp_path, contents.as_bytes()).is_err() {
        return;
    }
    if fs::rename(&temp_path, cache_file_path).is_err() {
        let _ = fs::remove_file(&temp_path);
    }
}

static COMPACT_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn compact_temp_path(target: &Path) -> PathBuf {
    let counter = COMPACT_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = crate::process_id();
    let suffix = format!(".{pid}.{counter}.tmp");
    let mut name = match target.file_name().and_then(|n| n.to_str()) {
        Some(name) => name.to_string(),
        None => "lockfile-verified".to_string(),
    };
    name.push_str(&suffix);
    target.with_file_name(name)
}

#[cfg(test)]
mod tests;
