use std::{
    collections::HashMap,
    sync::{
        Arc,
        Mutex,
    },
};

use pnpm_registry::{
    DerivedPackuments,
    Package,
    PackageVersions,
};

use super::{
    DashMap,
    InMemoryPackageMetaCache,
    MAX_EXIT_POOL,
    PackageMetaCache,
    retain_dropped_map,
};

type Pool = Mutex<Vec<DashMap<String, super::CachedPackument>>>;

fn empty_pool() -> Pool {
    Mutex::new(Vec::new())
}

fn pool_len(pool: &Pool) -> usize {
    pool.lock().unwrap().len()
}

fn pool_contains(pool: &Pool, key: &str) -> bool {
    pool.lock()
        .unwrap()
        .iter()
        .any(|map| map.contains_key(key))
}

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

/// Retention runs on a local pool and local enablement state, so it is
/// deterministic under plain parallel `cargo test`: no other test's
/// drop can mutate the pool between the steps below.
#[test]
fn dropped_cache_map_is_retained_and_pool_is_capped_when_enabled() {
    let pool = empty_pool();
    let key = "registry\0acme";
    let mut cache = cache_with_entry(key);
    retain_dropped_map(true, &pool, std::mem::take(&mut cache.inner));
    assert!(pool_contains(&pool, key), "the dropped cache's map moves into the pool");

    // An empty map is never retained, and a disabled flag retains nothing.
    retain_dropped_map(true, &pool, DashMap::new());
    let mut other = cache_with_entry("registry\0other");
    retain_dropped_map(false, &pool, std::mem::take(&mut other.inner));
    assert_eq!(pool_len(&pool), 1, "empty maps and disabled retention add nothing");

    for i in 0..MAX_EXIT_POOL {
        let mut cache = cache_with_entry(&format!("registry\0evict-{i}"));
        retain_dropped_map(true, &pool, std::mem::take(&mut cache.inner));
    }
    assert_eq!(pool_len(&pool), MAX_EXIT_POOL, "the pool evicts past {MAX_EXIT_POOL}");
    assert!(!pool_contains(&pool, key), "the oldest entry is the one evicted");
}
