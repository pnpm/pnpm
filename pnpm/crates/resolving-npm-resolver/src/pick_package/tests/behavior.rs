use super::{
    super::{
        InMemoryPackageMetaCache,
        PickPackageContext,
        PickPackageError,
        persist_meta_to_mirror,
        pick_package,
        shared_packument_fetch_locker,
    },
    PACKAGE_BODY,
    ScopeHook,
    default_opts,
    range_spec,
    version_spec,
};
use pnpm_network::{
    AuthHeaders,
    MetadataCacheScope,
    RetryOpts,
    ThrottledClient,
    UpstreamRouteHook,
};
use pretty_assertions::assert_eq;
use std::sync::Arc;
use tempfile::TempDir;

#[tokio::test]
async fn concurrent_picks_for_same_key_share_one_network_fetch() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_header("etag", r#"W/"fresh""#)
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

    let spec = range_spec("acme", "^1.0.0");
    let opts = default_opts(&registry);
    let results =
        futures_util::future::try_join_all((0..20).map(|_| pick_package(&ctx, &spec, &opts)))
            .await
            .expect("all picks succeed");

    for result in results {
        assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.1.0");
    }
    mock.assert_async().await;
}

/// A `Private` route must fail closed on a `401`: a revoked credential
/// must not keep serving the last cached packument, even from the route's
/// own descriptor-scoped mirror.
#[tokio::test]
async fn private_scope_fails_closed_on_401_without_disk_fallback() {
    let preloaded: pnpm_registry::Package =
        serde_json::from_str(PACKAGE_BODY).expect("parse packument");
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .with_status(401)
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let cache_dir = TempDir::new().expect("tempdir");
    // Warm the descriptor-scoped mirror that the fail-closed path must NOT
    // serve from.
    persist_meta_to_mirror(
        cache_dir.path(),
        "v12/metadata-private/deadbeef/metadata",
        &registry,
        &preloaded,
    )
    .expect("warm scoped mirror");

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default()
        .with_route_hook(Arc::new(ScopeHook {
            scope: MetadataCacheScope::Private { descriptor_id: "deadbeef".to_string() },
        }) as Arc<dyn UpstreamRouteHook>);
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
    let result = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &default_opts(&registry)).await;
    assert!(result.is_err(), "private 401 fails closed instead of serving the stale mirror");
    mock.assert_async().await;
}

/// An install-v2 package document listing `acme@1.0.0` as an external entry:
/// its manifest and archive facts are in its release record.
const PNPR_DOCUMENT_BODY: &str = r#"{
    "name": "acme",
    "distTags": { "latest": "1.0.0" },
    "modified": "2025-01-15T12:00:00.000Z",
    "versions": {
        "1.0.0": {
            "name": "acme",
            "version": "1.0.0",
            "dist": { "pnpr": { "installV2": "external" } }
        }
    }
}"#;

const RECORD_INTEGRITY: &str = "sha512-41Cifkg6e8TylSpdtTpeLVMqvSBEVzTttHvERD741+pnZ8ANv0004MRL43QKPDlK9cGvNp6NZWZUBlbGXYxxng==";

const RELEASE_RECORD_BODY: &str = r#"{
    "name": "acme",
    "version": "1.0.0",
    "integrity": "sha512-41Cifkg6e8TylSpdtTpeLVMqvSBEVzTttHvERD741+pnZ8ANv0004MRL43QKPDlK9cGvNp6NZWZUBlbGXYxxng==",
    "manifest": { "dependencies": { "dep": "^2.0.0" } }
}"#;

/// A `serverType: pnpr` context, as an install of a project whose registry
/// is declared pnpr builds it.
fn pnpr_registry_options(
    registry: &str,
) -> std::collections::BTreeMap<String, pnpm_lockfile::RegistryOptions> {
    std::collections::BTreeMap::from([(
        registry.to_string(),
        pnpm_lockfile::RegistryOptions {
            server_type: Some(pnpm_lockfile::RegistryServerType::Pnpr),
            supports_time_field: None,
        },
    )])
}

fn pnpr_ctx<'a>(
    registry_options: &'a std::collections::BTreeMap<String, pnpm_lockfile::RegistryOptions>,
    cache_dir: Option<&'a std::path::Path>,
    meta_cache: &'a InMemoryPackageMetaCache,
    fetch_locker: &'a crate::PackumentFetchLocker,
    http_client: &'a ThrottledClient,
    auth_headers: &'a AuthHeaders,
) -> PickPackageContext<'a, InMemoryPackageMetaCache> {
    PickPackageContext {
        pnpr_format: Some(crate::PnprFormatPolicy { registry_options, minimum_release_age: None }),
        full_metadata: false,
        needs_full_metadata_for: None,
        filter_metadata: false,
        cache_policy: crate::MetadataCachePolicy {
            network: pnpm_resolving_resolver_base::NetworkPolicy::Online,
            ignore_missing_time_field: false,
        },
        store_view: None,
        metadata: crate::MetadataRequestContext {
            meta_cache,
            fetch_locker,
            cache_dir,
            http: crate::MetadataHttpClient {
                http_client,
                auth_headers,
                retry_opts: RetryOpts::default(),
            },
        },
    }
}

/// A pinned pick whose package document the mirror answers serves no
/// registry request, so a persisted caller-gated release record must not be
/// reused: the record is fetched again and the registry's refusal (the
/// caller's access was revoked) reaches the pick.
#[tokio::test]
async fn a_revoked_caller_cannot_reuse_a_persisted_gated_record_on_a_pinned_pick() {
    let mut server = mockito::Server::new_async().await;
    let document = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_header("content-type", "application/vnd.pnpr.install-v2+json")
        .with_body(PNPR_DOCUMENT_BODY)
        .expect(0)
        .create_async()
        .await;
    let record = server
        .mock("GET", "/acme/1.0.0+r0")
        .with_status(403)
        .expect(1)
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let cache_dir = TempDir::new().expect("tempdir");

    // Seed what an earlier, authorized install left on disk: the pnpr
    // package document in its mirror, and the gated release record.
    let parsed = pnpm_registry::parse_install_v2(PNPR_DOCUMENT_BODY).expect("parse document");
    persist_meta_to_mirror(cache_dir.path(), crate::mirror::PNPR_META_DIR, &registry, &parsed)
        .expect("seed document mirror");
    let meta_dir = crate::mirror::scoped_meta_dir(
        &MetadataCacheScope::Public,
        crate::mirror::RELEASE_RECORDS_DIR,
    );
    let record_path = crate::mirror::release_record_path(
        cache_dir.path(),
        &meta_dir,
        &registry,
        "acme",
        ("1.0.0", 0),
        crate::mirror::RecordKind::Gated,
    )
    .expect("record path");
    crate::mirror::save_meta(&record_path, RELEASE_RECORD_BODY.as_bytes()).expect("seed record");

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let registry_options = pnpr_registry_options(&registry);
    let ctx = pnpr_ctx(
        &registry_options,
        Some(cache_dir.path()),
        &meta_cache,
        &fetch_locker,
        &http_client,
        &auth_headers,
    );
    let result = pick_package(&ctx, &version_spec("acme", "1.0.0"), &default_opts(&registry)).await;
    let error = result.expect_err("the revoked caller gets the registry's refusal");
    assert!(matches!(error, PickPackageError::ReleaseRecord { .. }), "{error}");
    document.assert_async().await;
    record.assert_async().await;
}

/// When the install revalidates the package document with the registry, the
/// access check ran this install, so the persisted gated record is reused
/// from disk without a second record request.
#[tokio::test]
async fn a_revalidated_document_lets_a_pinned_pick_reuse_the_gated_record_from_disk() {
    let mut server = mockito::Server::new_async().await;
    let document = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_header("content-type", "application/vnd.pnpr.install-v2+json")
        .with_body(PNPR_DOCUMENT_BODY)
        .expect(2)
        .create_async()
        .await;
    let record = server
        .mock("GET", "/acme/1.0.0+r0")
        .with_status(200)
        .with_header("cache-control", "private, no-store, immutable")
        .with_body(RELEASE_RECORD_BODY)
        .expect(1)
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let cache_dir = TempDir::new().expect("tempdir");

    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let registry_options = pnpr_registry_options(&registry);
    let ctx = pnpr_ctx(
        &registry_options,
        Some(cache_dir.path()),
        &meta_cache,
        &fetch_locker,
        &http_client,
        &auth_headers,
    );
    let first = pick_package(&ctx, &version_spec("acme", "1.0.0"), &default_opts(&registry))
        .await
        .expect("first pick");
    assert_eq!(
        first.picked_package
            .expect("picked")
            .dist
            .integrity
            .as_ref()
            .map(ToString::to_string)
            .as_deref(),
        Some(RECORD_INTEGRITY),
    );

    // A fresh install over the same cache dir, revalidating the document: the
    // record is served from disk, the registry sees no second record request.
    let meta_cache2 = InMemoryPackageMetaCache::default();
    let fetch_locker2 = shared_packument_fetch_locker();
    let ctx2 = pnpr_ctx(
        &registry_options,
        Some(cache_dir.path()),
        &meta_cache2,
        &fetch_locker2,
        &http_client,
        &auth_headers,
    );
    let mut opts = default_opts(&registry);
    opts.request.refresh_metadata = true;
    let second = pick_package(&ctx2, &version_spec("acme", "1.0.0"), &opts)
        .await
        .expect("second pick");
    assert!(second.picked_package.expect("picked").dist.integrity.is_some());
    document.assert_async().await;
    record.assert_async().await;
}
