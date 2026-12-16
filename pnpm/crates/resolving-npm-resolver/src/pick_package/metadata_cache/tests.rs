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

fn cache_with_entry(key: &str) -> InMemoryPackageMetaCache {
    let cache = InMemoryPackageMetaCache::default();
    cache.set(
        key.to_string(),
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

fn pool_contains(key: &str) -> bool {
    EXIT_POOL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .any(|map| map.contains_key(key))
}

/// Resets the process-wide retention flag when the test ends, even on
/// panic, so no other test in the same process observes it enabled.
struct RetentionGuard;

impl Drop for RetentionGuard {
    fn drop(&mut self) {
        RETAIN_AT_EXIT.store(false, Ordering::Relaxed);
    }
}

// One test covers every retention state: the flag and the pool are
// process-wide, and `cargo test` runs tests as threads of one process.
#[test]
fn dropped_cache_is_retained_only_when_enabled_and_pool_is_capped() {
    drop(cache_with_entry("before-opt-in"));
    assert!(!pool_contains("before-opt-in"), "a cache dropped before the opt-in is freed");

    let _guard = RetentionGuard;
    retain_packument_caches_at_exit();

    drop(cache_with_entry("first"));
    assert!(pool_contains("first"), "the dropped cache's map moves into the exit pool");

    for _ in 0..MAX_EXIT_POOL {
        drop(cache_with_entry("later"));
    }
    assert!(!pool_contains("first"), "the pool evicts its oldest map past {MAX_EXIT_POOL}");
}
