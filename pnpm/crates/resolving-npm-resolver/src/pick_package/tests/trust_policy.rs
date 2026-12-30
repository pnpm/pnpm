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
use crate::mirror::ABBREVIATED_META_DIR;
use pnpm_network::{
    AuthHeaders,
    RetryOpts,
    ThrottledClient,
};
use pnpm_resolving_resolver_base::{
    EXISTING_VERSION_SELECTOR_WEIGHT,
    VersionSelectorEntry,
    VersionSelectorType,
    VersionSelectorWithWeight,
    VersionSelectors,
};
use tempfile::TempDir;

#[tokio::test]
async fn normal_range_fetches_when_trust_policy_is_active() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_body(PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;
    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let cached: pnpm_registry::Package =
        serde_json::from_str(PACKAGE_BODY).expect("parse packument");
    persist_meta_to_mirror(cache_dir.path(), ABBREVIATED_META_DIR, &registry, &cached)
        .expect("warm mirror");
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = PickPackageContext {
        pnpr_format: None,
        full_metadata: false,
        needs_full_metadata_for: None,
        filter_metadata: false,
        cache_policy: crate::MetadataCachePolicy {
            network: pnpm_resolving_resolver_base::NetworkPolicy::Online,
            ignore_missing_time_field: false,
        },
        store_view: None,
        metadata: crate::MetadataRequestContext {
            meta_cache: &meta_cache,
            fetch_locker: &fetch_locker,
            cache_dir: Some(cache_dir.path()),
            http: crate::MetadataHttpClient {
                http_client: &http_client,
                auth_headers: &auth_headers,
                retry_opts: RetryOpts::default(),
            },
        },
    };
    let mut selectors = VersionSelectors::new();
    selectors.insert(
        "1.0.0".to_string(),
        VersionSelectorEntry::Weighted(VersionSelectorWithWeight {
            selector_type: VersionSelectorType::Version,
            weight: EXISTING_VERSION_SELECTOR_WEIGHT,
        }),
    );
    let mut opts = default_opts(&registry);
    opts.preferred_version_selectors = Some(&selectors);
    opts.policy.trust_policy = Some(pnpm_resolving_resolver_base::TrustPolicy::NoDowngrade);

    pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("ok");

    mock.assert_async().await;
}

#[tokio::test]
async fn abbreviated_packument_without_time_upgrades_to_full_when_trust_policy_is_active() {
    let mut server = mockito::Server::new_async().await;
    let abbrev_mock = server
        .mock("GET", "/acme")
        .match_header(
            "accept",
            "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8, */*",
        )
        .with_status(200)
        .with_body(super::ABBREVIATED_BODY)
        .expect(1)
        .create_async()
        .await;
    let full_mock = server
        .mock("GET", "/acme")
        .match_header("accept", "application/json; q=1.0, */*")
        .with_status(200)
        .with_body(PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;
    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let needs_full_metadata_for =
        |_: &str, _: pnpm_resolving_resolver_base::MetadataRequirements| false;
    let ctx = PickPackageContext {
        pnpr_format: None,
        full_metadata: false,
        needs_full_metadata_for: Some(&needs_full_metadata_for),
        filter_metadata: false,
        cache_policy: crate::MetadataCachePolicy {
            network: pnpm_resolving_resolver_base::NetworkPolicy::Online,
            ignore_missing_time_field: false,
        },
        store_view: None,
        metadata: crate::MetadataRequestContext {
            meta_cache: &meta_cache,
            fetch_locker: &fetch_locker,
            cache_dir: Some(cache_dir.path()),
            http: crate::MetadataHttpClient {
                http_client: &http_client,
                auth_headers: &auth_headers,
                retry_opts: RetryOpts::default(),
            },
        },
    };
    let mut opts = default_opts(&registry);
    opts.policy.trust_policy = Some(pnpm_resolving_resolver_base::TrustPolicy::NoDowngrade);

    let result = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("ok");

    assert!(result.meta.time.is_some());
    abbrev_mock.assert_async().await;
    full_mock.assert_async().await;
}
