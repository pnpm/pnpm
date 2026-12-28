use super::{
    AgeCache,
    AgeKey,
    CACHE_FILE,
};
use jiff::Timestamp;
use rusqlite::Connection;
use tempfile::TempDir;

#[test]
fn stale_or_malformed_evidence_is_a_miss() {
    let dir = TempDir::new().unwrap();
    let cache = AgeCache::default();
    let key = AgeKey { path: dir.path(), digest: [0; 32], cutoff: Timestamp::now() };
    assert!(!cache.covers(key));
    cache.record(key, Timestamp::UNIX_EPOCH);
    cache.flush();
    assert!(cache.covers(key));
    cache.flush();

    let database = Connection::open(dir.path().join(CACHE_FILE)).unwrap();
    database
        .execute("UPDATE release_age SET checked_at = 0", [])
        .unwrap();
    assert!(!cache.covers(key));
    cache.flush();
    database
        .execute("UPDATE release_age SET upper_bound = 'invalid', checked_at = unixepoch()", [])
        .unwrap();
    assert!(!cache.covers(key));
}

#[test]
fn a_busy_writer_does_not_prevent_verification() {
    let dir = TempDir::new().unwrap();
    let cache = AgeCache::default();
    let key = AgeKey { path: dir.path(), digest: [0; 32], cutoff: Timestamp::now() };
    assert!(!cache.covers(key));
    let database = Connection::open(dir.path().join(CACHE_FILE)).unwrap();
    database.execute_batch("BEGIN IMMEDIATE").unwrap();
    cache.record(key, Timestamp::UNIX_EPOCH);
    cache.flush();
    database.execute_batch("ROLLBACK").unwrap();
    assert!(!cache.covers(key));
}

#[cfg(unix)]
#[test]
fn a_symlinked_cache_root_works_without_following_a_database_symlink() {
    let dir = TempDir::new().unwrap();
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
    let cache = AgeCache::default();
    let key = AgeKey { path: &alias, digest: [0; 32], cutoff: Timestamp::now() };
    assert!(!cache.covers(key));
    cache.record(key, Timestamp::UNIX_EPOCH);
    cache.flush();
    assert!(cache.covers(key));
    cache.flush();

    let database = dir.path().join(CACHE_FILE);
    let target = dir.path().join("other.db");
    std::fs::rename(&database, &target).unwrap();
    std::os::unix::fs::symlink(target, database).unwrap();
    assert!(!cache.covers(key));
}
