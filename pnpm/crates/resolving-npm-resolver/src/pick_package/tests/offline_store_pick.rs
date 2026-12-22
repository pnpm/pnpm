use super::{
    super::{
        InMemoryPackageMetaCache,
        PickPackageContext,
        persist_meta_to_mirror,
        pick_package,
        shared_packument_fetch_locker,
    },
    PACKAGE_BODY,
    default_opts,
    range_spec,
};
use crate::{
    OfflineStoreView,
    mirror::ABBREVIATED_META_DIR,
};
use pnpm_network::{
    AuthHeaders,
    RetryOpts,
    ThrottledClient,
};
use pnpm_store_dir::{
    PackageFilesIndex,
    StoreIndex,
    store_index_key,
};
use pretty_assertions::assert_eq;
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    sync::{
        Arc,
        Mutex,
        atomic::{
            AtomicUsize,
            Ordering,
        },
    },
};
use tempfile::TempDir;
use tracing_subscriber::layer::SubscriberExt;

/// Offline mode resolves against the store: when the packument offers several
/// versions but the store holds only an older one, the pick must land on the
/// store-held version instead of the newest one, whose tarball the fetcher
/// could only reject with `ERR_PNPM_NO_OFFLINE_TARBALL`
/// ([pnpm/pnpm#10715](https://github.com/pnpm/pnpm/issues/10715)).
fn offline_ctx<'a>(
    cache_dir: &'a TempDir,
    store_view: Option<&'a OfflineStoreView>,
    meta_cache: &'a InMemoryPackageMetaCache,
    fetch_locker: &'a crate::PackumentFetchLocker,
    http_client: &'a ThrottledClient,
    auth_headers: &'a AuthHeaders,
) -> PickPackageContext<'a, InMemoryPackageMetaCache> {
    PickPackageContext {
        pnpr_format: None,
        full_metadata: false,
        needs_full_metadata_for: None,
        filter_metadata: false,
        cache_policy: crate::MetadataCachePolicy {
            network: pnpm_resolving_resolver_base::NetworkPolicy::Offline,
            ignore_missing_time_field: false,
        },
        store_view,
        metadata: crate::MetadataRequestContext {
            meta_cache,
            fetch_locker,
            cache_dir: Some(cache_dir.path()),
            http: crate::MetadataHttpClient {
                http_client,
                auth_headers,
                retry_opts: RetryOpts::default(),
            },
        },
    }
}

fn seed_store(store_dir: &TempDir, pkg_id: &str, integrity: &str) -> OfflineStoreView {
    let index = StoreIndex::open(store_dir.path()).expect("open store index for write");
    index
        .set(
            &store_index_key(integrity, pkg_id),
            &PackageFilesIndex {
                manifest: Some(serde_json::json!({
                    "name": "acme",
                    "version": "1.0.0",
                })),
                algo: "sha512".to_string(),
                files: HashMap::new(),
                ..Default::default()
            },
        )
        .expect("seed store index");
    drop(index);
    OfflineStoreView::new(Arc::new(Mutex::new(
        StoreIndex::open_readonly(store_dir.path()).expect("open store index read-only"),
    )))
}

#[tokio::test]
async fn offline_pick_prefers_the_version_whose_tarball_the_store_holds() {
    let preloaded: pnpm_registry::Package =
        serde_json::from_str(PACKAGE_BODY).expect("parse packument");
    let body: serde_json::Value = serde_json::from_str(PACKAGE_BODY).expect("parse packument body");
    let integrity =
        body["versions"]["1.0.0"]["dist"]["integrity"].as_str().expect("1.0.0 integrity");

    let cache_dir = TempDir::new().expect("tempdir");
    persist_meta_to_mirror(
        cache_dir.path(),
        ABBREVIATED_META_DIR,
        "https://registry.invalid/",
        &preloaded,
    )
    .expect("warm mirror");

    let store_dir = TempDir::new().expect("tempdir");
    let store_view = seed_store(&store_dir, "acme@1.0.0", integrity);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = offline_ctx(
        &cache_dir,
        Some(&store_view),
        &meta_cache,
        &fetch_locker,
        &http_client,
        &auth_headers,
    );

    let result = pick_package(
        &ctx,
        &range_spec("acme", "^1.0.0"),
        &default_opts("https://registry.invalid/"),
    )
    .await
    .expect("offline pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.0.0");
    assert!(result.meta.versions.contains_key("1.1.0"));
}

#[tokio::test]
async fn offline_pick_falls_back_to_the_newest_version_when_the_store_holds_none() {
    let preloaded: pnpm_registry::Package =
        serde_json::from_str(PACKAGE_BODY).expect("parse packument");

    let cache_dir = TempDir::new().expect("tempdir");
    persist_meta_to_mirror(
        cache_dir.path(),
        ABBREVIATED_META_DIR,
        "https://registry.invalid/",
        &preloaded,
    )
    .expect("warm mirror");

    let store_dir = TempDir::new().expect("tempdir");
    let store_view: OfflineStoreView = OfflineStoreView::new(Arc::new(Mutex::new(
        StoreIndex::open(store_dir.path()).expect("open empty store index"),
    )));

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = offline_ctx(
        &cache_dir,
        Some(&store_view),
        &meta_cache,
        &fetch_locker,
        &http_client,
        &auth_headers,
    );

    let result = pick_package(
        &ctx,
        &range_spec("acme", "^1.0.0"),
        &default_opts("https://registry.invalid/"),
    )
    .await
    .expect("offline pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.1.0");
}

/// The offline memo is keyed by the packument route alone, so it must be
/// derived from the unfiltered packument: a pick whose `blocked_versions`
/// excluded a store-held version must not poison a later pick that allows it.
#[tokio::test]
async fn offline_pick_memo_survives_a_caller_that_blocked_the_store_held_version() {
    let preloaded: pnpm_registry::Package =
        serde_json::from_str(PACKAGE_BODY).expect("parse packument");
    let body: serde_json::Value = serde_json::from_str(PACKAGE_BODY).expect("parse packument body");
    let integrity =
        body["versions"]["1.0.0"]["dist"]["integrity"].as_str().expect("1.0.0 integrity");

    let cache_dir = TempDir::new().expect("tempdir");
    persist_meta_to_mirror(
        cache_dir.path(),
        ABBREVIATED_META_DIR,
        "https://registry.invalid/",
        &preloaded,
    )
    .expect("warm mirror");

    let store_dir = TempDir::new().expect("tempdir");
    let store_view = seed_store(&store_dir, "acme@1.0.0", integrity);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = offline_ctx(
        &cache_dir,
        Some(&store_view),
        &meta_cache,
        &fetch_locker,
        &http_client,
        &auth_headers,
    );

    // First caller blocks 1.0.0 (the only version the store holds) so the
    // adjustment finds nothing installable and keeps the newest pick.
    let mut blocked_opts = default_opts("https://registry.invalid/");
    let blocked = HashSet::from(["1.0.0".to_string()]);
    blocked_opts.blocked_versions = Some(&blocked);
    let result = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &blocked_opts)
        .await
        .expect("offline pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.1.0");

    // A later caller without the block set must still find 1.0.0 through the
    // memo, which was derived from the unfiltered packument.
    let result = pick_package(
        &ctx,
        &range_spec("acme", "^1.0.0"),
        &default_opts("https://registry.invalid/"),
    )
    .await
    .expect("offline pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.0.0");
}

#[tokio::test]
async fn offline_pick_falls_back_when_the_picked_version_has_no_integrity() {
    // The newest version carries no integrity, so it can never be verified
    // against the store: the adjustment must still run and pick the older
    // integrity-carrying version the store holds.
    let body: serde_json::Value = serde_json::from_str(PACKAGE_BODY).expect("parse packument body");
    let mut no_integrity_body = body.clone();
    no_integrity_body["versions"]["1.1.0"]["dist"]
        .as_object_mut()
        .expect("dist object")
        .remove("integrity");
    let preloaded: pnpm_registry::Package =
        serde_json::from_value(no_integrity_body).expect("parse packument");
    let integrity =
        body["versions"]["1.0.0"]["dist"]["integrity"].as_str().expect("1.0.0 integrity");

    let cache_dir = TempDir::new().expect("tempdir");
    persist_meta_to_mirror(
        cache_dir.path(),
        ABBREVIATED_META_DIR,
        "https://registry.invalid/",
        &preloaded,
    )
    .expect("warm mirror");

    let store_dir = TempDir::new().expect("tempdir");
    let store_view = seed_store(&store_dir, "acme@1.0.0", integrity);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = offline_ctx(
        &cache_dir,
        Some(&store_view),
        &meta_cache,
        &fetch_locker,
        &http_client,
        &auth_headers,
    );

    let result = pick_package(
        &ctx,
        &range_spec("acme", "^1.0.0"),
        &default_opts("https://registry.invalid/"),
    )
    .await
    .expect("offline pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.0.0");
}

#[tokio::test]
async fn offline_pick_without_a_store_index_keeps_the_newest_version() {
    let preloaded: pnpm_registry::Package =
        serde_json::from_str(PACKAGE_BODY).expect("parse packument");

    let cache_dir = TempDir::new().expect("tempdir");
    persist_meta_to_mirror(
        cache_dir.path(),
        ABBREVIATED_META_DIR,
        "https://registry.invalid/",
        &preloaded,
    )
    .expect("warm mirror");

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx =
        offline_ctx(&cache_dir, None, &meta_cache, &fetch_locker, &http_client, &auth_headers);

    let result = pick_package(
        &ctx,
        &range_spec("acme", "^1.0.0"),
        &default_opts("https://registry.invalid/"),
    )
    .await
    .expect("offline pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.1.0");
}

#[tokio::test]
async fn offline_pick_with_published_by_still_narrows_to_store_held_version() {
    let preloaded: pnpm_registry::Package =
        serde_json::from_str(PACKAGE_BODY).expect("parse packument");
    let body: serde_json::Value = serde_json::from_str(PACKAGE_BODY).expect("parse packument body");
    let integrity =
        body["versions"]["1.0.0"]["dist"]["integrity"].as_str().expect("1.0.0 integrity");

    let cache_dir = TempDir::new().expect("tempdir");
    persist_meta_to_mirror(
        cache_dir.path(),
        ABBREVIATED_META_DIR,
        "https://registry.invalid/",
        &preloaded,
    )
    .expect("warm mirror");

    let store_dir = TempDir::new().expect("tempdir");
    let store_view = seed_store(&store_dir, "acme@1.0.0", integrity);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = offline_ctx(
        &cache_dir,
        Some(&store_view),
        &meta_cache,
        &fetch_locker,
        &http_client,
        &auth_headers,
    );

    let mut opts = default_opts("https://registry.invalid/");
    opts.policy.published_by = Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1));

    let result = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await
        .expect("offline pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.0.0");
}

/// A version published before subresource integrity carries only
/// `dist.shasum`. The store keys its tarball under the derived `sha1-`
/// integrity, so the offline pick must look it up under that key too.
#[tokio::test]
async fn offline_pick_finds_a_stored_version_that_only_has_a_shasum() {
    let shasum = "0123456789abcdef0123456789abcdef01234567";
    let mut body: serde_json::Value =
        serde_json::from_str(PACKAGE_BODY).expect("parse packument body");
    let dist = body["versions"]["1.0.0"]["dist"].as_object_mut().expect("1.0.0 dist");
    dist.remove("integrity");
    dist.insert("shasum".to_string(), serde_json::json!(shasum));
    let preloaded: pnpm_registry::Package =
        serde_json::from_value(body).expect("parse shasum-only packument");

    let cache_dir = TempDir::new().expect("tempdir");
    persist_meta_to_mirror(
        cache_dir.path(),
        ABBREVIATED_META_DIR,
        "https://registry.invalid/",
        &preloaded,
    )
    .expect("warm mirror");

    let store_dir = TempDir::new().expect("tempdir");
    let integrity = ssri::Integrity::from_hex(shasum, ssri::Algorithm::Sha1)
        .expect("sha1 integrity from shasum")
        .to_string();
    let store_view = seed_store(&store_dir, "acme@1.0.0", &integrity);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = offline_ctx(
        &cache_dir,
        Some(&store_view),
        &meta_cache,
        &fetch_locker,
        &http_client,
        &auth_headers,
    );

    let result = pick_package(
        &ctx,
        &range_spec("acme", "^1.0.0"),
        &default_opts("https://registry.invalid/"),
    )
    .await
    .expect("offline pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.0.0");
}

/// Counts the events `pnpm_registry` emits, which include one warning per
/// version manifest that fails to decode when something hydrates it.
struct RegistryEventCount(Arc<AtomicUsize>);

impl<Subscriber: tracing::Subscriber> tracing_subscriber::Layer<Subscriber> for RegistryEventCount {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _: tracing_subscriber::layer::Context<'_, Subscriber>,
    ) {
        if event.metadata().target() == "pnpm_registry" {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// The offline narrowing builds a store key only for versions the range
/// admits. Building a key hydrates the version's manifest, and a packument
/// can list thousands of versions outside the range. 2.0.0's manifest here
/// does not decode, so hydrating it would log a warning.
#[tokio::test]
async fn offline_pick_does_not_hydrate_versions_outside_the_range() {
    let mut body: serde_json::Value =
        serde_json::from_str(PACKAGE_BODY).expect("parse packument body");
    let integrity = body["versions"]["1.0.0"]["dist"]["integrity"]
        .as_str()
        .expect("1.0.0 integrity")
        .to_string();
    body["versions"]["2.0.0"] = serde_json::json!({ "name": "acme", "version": 2 });
    let preloaded: pnpm_registry::Package = serde_json::from_value(body).expect("parse packument");

    let cache_dir = TempDir::new().expect("tempdir");
    persist_meta_to_mirror(
        cache_dir.path(),
        ABBREVIATED_META_DIR,
        "https://registry.invalid/",
        &preloaded,
    )
    .expect("warm mirror");

    let store_dir = TempDir::new().expect("tempdir");
    let store_view = seed_store(&store_dir, "acme@1.0.0", &integrity);

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = offline_ctx(
        &cache_dir,
        Some(&store_view),
        &meta_cache,
        &fetch_locker,
        &http_client,
        &auth_headers,
    );

    let registry_events = Arc::new(AtomicUsize::new(0));
    let _subscriber = tracing::subscriber::set_default(
        tracing_subscriber::registry().with(RegistryEventCount(Arc::clone(&registry_events))),
    );
    let result = pick_package(
        &ctx,
        &range_spec("acme", "^1.0.0"),
        &default_opts("https://registry.invalid/"),
    )
    .await
    .expect("offline pick succeeds");
    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.0.0");
    assert_eq!(registry_events.load(Ordering::Relaxed), 0, "2.0.0 was hydrated");
}
