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
    ExitPool,
    InMemoryPackageMetaCache,
    PackageMetaCache,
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

fn pool_contains(pool: &ExitPool, key: &str) -> bool {
    pool.maps
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .any(|map| map.contains_key(key))
}

#[test]
fn exit_pool_retains_only_when_enabled_and_is_capped() {
    let pool = ExitPool::new();

    let mut cache = cache_with_entry("before-opt-in");
    pool.retain(&mut cache.inner);
    assert!(!pool_contains(&pool, "before-opt-in"), "a disabled pool takes nothing");
    assert!(cache.inner.contains_key("before-opt-in"), "a disabled pool leaves the map alone");

    pool.enabled.store(true, Ordering::Relaxed);

    pool.retain(&mut cache_with_entry("first").inner);
    assert!(pool_contains(&pool, "first"), "the map moves into the enabled pool");

    for _ in 0..ExitPool::MAX_MAPS {
        pool.retain(&mut cache_with_entry("later").inner);
    }
    assert!(!pool_contains(&pool, "first"), "the pool evicts its oldest map past its cap");
}
