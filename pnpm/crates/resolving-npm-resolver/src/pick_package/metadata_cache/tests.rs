use std::{
    collections::HashMap,
    sync::{
        Arc,
        PoisonError,
        atomic::Ordering,
    },
};

use pnpm_registry::{
    DerivedPackuments,
    Package,
    PackageVersions,
};

use super::{
    EXIT_POOL,
    InMemoryPackageMetaCache,
    MAX_EXIT_POOL,
    PackageMetaCache,
    RETAIN_AT_EXIT,
    retain_packument_caches_at_exit,
};

fn exit_pool_len() -> usize {
    EXIT_POOL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .len()
}

fn cache_with_entry() -> InMemoryPackageMetaCache {
    let cache = InMemoryPackageMetaCache::default();
    cache.set(
        "registry\0acme".to_string(),
        Arc::new(Package {
            name: "acme".to_string(),
            dist_tags: HashMap::default(),
            versions: PackageVersions::default(),
            time: None,
            modified: None,
            etag: None,
            homepage: None,
            mutex: Arc::default(),
            derived: DerivedPackuments::default(),
        }),
    );
    cache
}

/// Resets the process-wide retention flag when the test ends, even on
/// panic, so no other test in the same process observes it enabled.
struct RetentionGuard;

impl Drop for RetentionGuard {
    fn drop(&mut self) {
        RETAIN_AT_EXIT.store(false, Ordering::Relaxed);
    }
}

// One test owns the process-wide flag and pool. It clears the pool under
// a lock so the assertions below do not depend on what other tests in
// the same `cargo test` process dropped before this one ran.
static RETENTION_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn pool_contains(key: &str) -> bool {
    EXIT_POOL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .any(|map| map.contains_key(key))
}

#[test]
fn dropped_cache_is_retained_and_pool_is_capped_when_enabled() {
    let _lock = RETENTION_TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let _guard = RetentionGuard;
    retain_packument_caches_at_exit();
    EXIT_POOL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let key = format!("registry\0acme-{}", std::process::id());
    let cache = InMemoryPackageMetaCache::default();
    cache.set(
        key.clone(),
        Arc::new(Package {
            name: "acme".to_string(),
            dist_tags: HashMap::default(),
            versions: PackageVersions::default(),
            time: None,
            modified: None,
            etag: None,
            homepage: None,
            mutex: Arc::default(),
            derived: DerivedPackuments::default(),
        }),
    );
    drop(cache);
    assert!(pool_contains(&key), "the dropped cache's map moves into the exit pool");
    for _ in 0..MAX_EXIT_POOL {
        drop(cache_with_entry());
    }
    assert!(exit_pool_len() <= MAX_EXIT_POOL, "the pool evicts past {MAX_EXIT_POOL}");
}
