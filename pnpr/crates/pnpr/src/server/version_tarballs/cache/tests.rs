use super::{
    super::super::release_age::PublishTime,
    CAPACITY,
    DistOrigin,
    VersionTgz,
    VersionTgzCache,
};
use pnpr_package_name::CanonicalPackageName;
use pnpr_storage::DocumentStamp;
use std::{
    sync::Arc,
    time::{
        Duration,
        Instant,
        SystemTime,
    },
};

const TTL: Duration = Duration::from_mins(1);

fn tgz() -> Arc<VersionTgz> {
    Arc::new(VersionTgz {
        filename: "foo-1.0.0.tgz".to_string(),
        route: pnpr_upstream::UpstreamTarballRoute::Archive,
        dist: serde_json::from_str("{}").unwrap(),
        integrity_key: None,
        manifest_generation: None,
        packument_generation: None,
        published: PublishTime::Unread,
    })
}

fn foo() -> CanonicalPackageName {
    CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap()
}

fn stamp(size: u64) -> DocumentStamp {
    DocumentStamp { modified: SystemTime::UNIX_EPOCH + Duration::from_secs(1), size }
}

fn from_packument(size: u64) -> DistOrigin {
    DistOrigin::Packument(stamp(size))
}

#[test]
fn a_dist_answers_only_its_namespace_and_version() {
    let cache = VersionTgzCache::default();
    cache.put("npmjs".to_string(), &foo(), "1.0.0".to_owned(), from_packument(1), tgz());
    assert!(
        cache
            .get("npmjs".to_owned(), &foo(), "1.0.0".to_owned(), Some(stamp(1)), TTL)
            .is_some(),
    );
    assert!(
        cache
            .get("private".to_owned(), &foo(), "1.0.0".to_owned(), Some(stamp(1)), TTL)
            .is_none(),
    );
    assert!(
        cache
            .get("npmjs".to_owned(), &foo(), "1.0.1".to_owned(), Some(stamp(1)), TTL)
            .is_none(),
    );
}

#[test]
fn a_rewritten_packument_retires_its_dists() {
    let cache = VersionTgzCache::default();
    cache.put("npmjs".to_string(), &foo(), "1.0.0".to_owned(), from_packument(1), tgz());
    assert!(
        cache
            .get("npmjs".to_owned(), &foo(), "1.0.0".to_owned(), Some(stamp(2)), TTL)
            .is_none(),
    );
    assert!(
        cache
            .get("npmjs".to_owned(), &foo(), "1.0.0".to_owned(), None, TTL)
            .is_none(),
    );
}

#[test]
fn a_version_manifest_dist_answers_for_the_ttl() {
    let cache = VersionTgzCache::default();
    let fetched = Instant::now()
        .checked_sub(Duration::from_secs(30))
        .unwrap();
    cache.put(
        "npmjs".to_string(),
        &foo(),
        "1.0.0".to_owned(),
        DistOrigin::VersionManifest(fetched),
        tgz(),
    );
    assert!(
        cache
            .get("npmjs".to_owned(), &foo(), "1.0.0".to_owned(), None, TTL)
            .is_some(),
    );
    assert!(
        cache
            .get("npmjs".to_owned(), &foo(), "1.0.0".to_owned(), None, Duration::from_secs(10))
            .is_none(),
    );
}

#[test]
fn a_cached_packument_supersedes_a_version_manifest_dist() {
    let cache = VersionTgzCache::default();
    cache.put(
        "npmjs".to_string(),
        &foo(),
        "1.0.0".to_owned(),
        DistOrigin::VersionManifest(Instant::now()),
        tgz(),
    );
    assert!(
        cache
            .get("npmjs".to_owned(), &foo(), "1.0.0".to_owned(), Some(stamp(1)), TTL)
            .is_none(),
    );
}

#[test]
fn a_full_cache_keeps_most_of_its_entries() {
    let cache = VersionTgzCache::default();
    for version in 0..=CAPACITY {
        cache.put("npmjs".to_string(), &foo(), version.to_string(), from_packument(1), tgz());
    }
    let kept = cache.entries.lock().unwrap().len();
    assert_eq!(kept, CAPACITY - CAPACITY / 4 + 1);
}

#[test]
fn a_dist_inserted_after_refresh_keeps_its_original_generation() {
    let cache = VersionTgzCache::default();
    let generations = crate::server::striped_locks::StripedLocks::new();
    let mut dist = tgz();
    Arc::get_mut(&mut dist).unwrap().packument_generation =
        Some(generations.generation("npmjs:foo"));
    generations.advance_generation("npmjs:foo");
    cache.put("npmjs".to_string(), &foo(), "1.0.0".to_owned(), from_packument(1), dist);
    let cached = cache
        .get("npmjs".to_owned(), &foo(), "1.0.0".to_owned(), Some(stamp(1)), TTL)
        .unwrap();
    assert!(!cached.is_current(generations.generation("npmjs:foo")));
    let mut current = tgz();
    Arc::get_mut(&mut current).unwrap().packument_generation =
        Some(generations.generation("npmjs:foo"));
    cache.put("npmjs".to_string(), &foo(), "1.0.0".to_owned(), from_packument(1), current);
    let cached = cache
        .get("npmjs".to_owned(), &foo(), "1.0.0".to_owned(), Some(stamp(1)), TTL)
        .unwrap();
    assert!(cached.is_current(generations.generation("npmjs:foo")));
}
