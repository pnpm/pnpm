use super::{
    super::{
        InMemoryPackageMetaCache,
        PickPackageContext,
        PickPackageError,
        PickPackageOptions,
        persist_meta_to_mirror,
        pick_package,
        shared_packument_fetch_locker,
    },
    ABBREVIATED_BODY,
    PACKAGE_BODY,
    PARTIAL_TIME_PACKAGE_BODY,
    STALE_PACKAGE_BODY,
    default_opts,
    parse_cutoff,
    range_spec,
    version_spec,
};
use crate::{
    mirror::{
        ABBREVIATED_META_DIR,
        get_pkg_mirror_path,
        load_meta,
    },
    pick_package::metadata_cache::PackageMetaCache,
    pick_package_from_meta::RegistryPackageSpec,
};
use jiff::Timestamp;
use pnpm_network::{
    AuthHeaders,
    RetryOpts,
    ThrottledClient,
};
use pnpm_version_policy::create_package_version_policy;
use pretty_assertions::assert_eq;
use std::sync::Arc;
use tempfile::TempDir;

#[tokio::test]
async fn invalid_package_name_errors_synchronously() {
    let registry = "https://registry.example.com/".to_string();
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
            cache_dir: None,
            http: crate::MetadataHttpClient {
                http_client: &http_client,
                auth_headers: &auth_headers,
                retry_opts: RetryOpts::default(),
            },
        },
    };

    let err = pick_package(&ctx, &range_spec("foo/bar", "*"), &default_opts(&registry))
        .await
        .expect_err("invalid name");
    assert!(matches!(err, PickPackageError::InvalidPackageName { .. }), "got {err:?}");
}

#[tokio::test]
async fn published_by_triggers_upgrade_when_modified_after_cutoff() {
    let mut server = mockito::Server::new_async().await;
    let abbrev_mock = server
        .mock("GET", "/acme")
        .match_header(
            "accept",
            "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8, */*",
        )
        .with_status(200)
        .with_body(ABBREVIATED_BODY)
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

    let mut opts = default_opts(&registry);
    // Cutoff sits before `modified=2024-12-01` AND before every
    // version's publish date in PACKAGE_BODY, so every version is
    // immature; the picker still returns a fall-back pick so the
    // call doesn't error.
    opts.policy.published_by = Some(parse_cutoff("2023-01-01T00:00:00Z"));
    let _ = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("ok");

    abbrev_mock.assert_async().await;
    full_mock.assert_async().await;

    let abbrev_path =
        get_pkg_mirror_path(cache_dir.path(), ABBREVIATED_META_DIR, &registry, "acme")
            .expect("path");
    let persisted = load_meta(&abbrev_path).expect("abbreviated mirror readable");
    assert!(
        persisted.time.is_some(),
        "abbreviated mirror should now carry time so the next install skips the upgrade",
    );
}

/// A `time` map covering only some of the packument's versions can't decide
/// maturity for the rest: the untimed ones drop out of the filter and
/// resolution falls back to the lowest match. Upgrade to full metadata first,
/// so every version is judged on a real publish timestamp.
#[tokio::test]
async fn published_by_upgrades_metadata_with_partial_time_map() {
    let mut server = mockito::Server::new_async().await;
    let abbrev_mock = server
        .mock("GET", "/acme")
        .match_header(
            "accept",
            "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8, */*",
        )
        .with_status(200)
        .with_body({
            let mut body: serde_json::Value =
                serde_json::from_str(PARTIAL_TIME_PACKAGE_BODY).unwrap();
            body["modified"] = "2024-12-01T00:00:00Z".into();
            body.to_string()
        })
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
    let registry_options = std::collections::BTreeMap::from([(
        registry.clone(),
        pnpm_lockfile::RegistryOptions {
            missing_time: Some(pnpm_lockfile::AgePolicyAction::Error),
            ..Default::default()
        },
    )]);
    let ctx = PickPackageContext {
        pnpr_format: Some(super::super::PnprFormatPolicy {
            registry_options: &registry_options,
            minimum_release_age: Some(1440),
        }),
        full_metadata: false,
        needs_full_metadata_for: None,
        filter_metadata: false,
        cache_policy: crate::MetadataCachePolicy {
            network: pnpm_resolving_resolver_base::NetworkPolicy::Online,
            ignore_missing_time_field: true,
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
    let pin = create_package_version_policy(["acme@1.0.0"]).unwrap();
    opts.policy.published_by_exclude = Some(&pin);
    opts.include_latest_tag = true;
    opts.policy.published_by = Some(parse_cutoff("2025-01-01T00:00:00Z"));
    let result = pick_package(&ctx, &version_spec("acme", "1.0.0"), &opts).await.expect("ok");

    assert_eq!(result.picked_package.expect("picked").version.to_string(), "1.1.0");
    abbrev_mock.assert_async().await;
    full_mock.assert_async().await;
}

/// Boundary case: `modified == cutoff`. `modified` is an upper
/// bound on every version's publish time, so when it equals the
/// cutoff every version passes the per-version `<=` filter and
/// the upgrade fetch is unnecessary (the boundary is inclusive).
#[tokio::test]
async fn published_by_skips_upgrade_when_modified_equals_cutoff() {
    let mut server = mockito::Server::new_async().await;
    let abbrev_mock = server
        .mock("GET", "/acme")
        .match_header(
            "accept",
            "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8, */*",
        )
        .with_status(200)
        .with_body(ABBREVIATED_BODY)
        .expect(1)
        .create_async()
        .await;
    // No second mock, the registry must NOT see a full-metadata
    // request. If the upgrade trigger fires by mistake, the test
    // panics on an unmatched request from `mockito`.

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
            ignore_missing_time_field: true,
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
    opts.policy.published_by = Some(parse_cutoff("2024-12-01T00:00:00Z"));
    let _ = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("ok");

    abbrev_mock.assert_async().await;
}

/// Excluded packages must skip abbreviated->full upgrade even when
/// `modified` is newer than the cutoff, because minimumReleaseAge is
/// disabled for `PolicyMatch::AnyVersion`.
#[tokio::test]
async fn published_by_exclude_skips_upgrade_for_abbreviated_meta_without_time() {
    let mut server = mockito::Server::new_async().await;
    let abbrev_mock = server
        .mock("GET", "/acme")
        .match_header(
            "accept",
            "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8, */*",
        )
        .with_status(200)
        .with_body(ABBREVIATED_BODY)
        .expect(1)
        .create_async()
        .await;

    // No full-metadata mock on purpose: excluded packages must not trigger
    // the upgrade fetch even when abbreviated metadata has no `time` field.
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

    let policy = create_package_version_policy(["acme"]).expect("policy");
    let mut opts = default_opts(&registry);
    opts.policy.published_by = Some(parse_cutoff("2020-01-01T00:00:00Z"));
    opts.policy.published_by_exclude = Some(&policy);

    let result = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("ok");
    assert_eq!(
        result.picked_package.expect("picked").version.to_string(),
        "1.0.0",
        "exclude policy should bypass release-age upgrade and pick from abbreviated meta",
    );
    abbrev_mock.assert_async().await;
}

fn seed_offline_mirrors(
    cache_dir: &TempDir,
    registry: &str,
    abbreviated: Option<&str>,
    full: Option<&str>,
) {
    for (dir, body) in [(ABBREVIATED_META_DIR, abbreviated), (crate::mirror::FULL_META_DIR, full)] {
        if let Some(body) = body {
            persist_meta_to_mirror(
                cache_dir.path(),
                dir,
                registry,
                &serde_json::from_str(body).unwrap(),
            )
            .unwrap();
        }
    }
}

#[tokio::test]
async fn offline_age_checks_find_the_pin_across_memory_and_disk_mirrors() {
    let registry = "https://registry.example/";
    let pin = create_package_version_policy(["acme@1.1.0"]).unwrap();
    for (abbreviated, full, excluded, latest, memory) in [
        (Some(PACKAGE_BODY), None, false, false, None),
        (None, Some(PACKAGE_BODY), false, false, None),
        (Some(PACKAGE_BODY), Some(PARTIAL_TIME_PACKAGE_BODY), false, false, None),
        (Some(PACKAGE_BODY), None, true, false, None),
        (None, Some(PACKAGE_BODY), true, false, None),
        (Some(ABBREVIATED_BODY), Some(PACKAGE_BODY), true, false, None),
        (Some(ABBREVIATED_BODY), Some(PACKAGE_BODY), true, true, None),
        (Some(PACKAGE_BODY), None, true, false, Some(STALE_PACKAGE_BODY)),
        (Some(PACKAGE_BODY), None, false, false, Some(STALE_PACKAGE_BODY)),
        (Some(STALE_PACKAGE_BODY), None, false, false, Some(PACKAGE_BODY)),
    ] {
        let cache_dir = TempDir::new().unwrap();
        seed_offline_mirrors(&cache_dir, registry, abbreviated, full);
        let meta_cache = InMemoryPackageMetaCache::default();
        if let Some(body) = memory {
            meta_cache.set(
                format!("{registry}\x00acme"),
                Arc::new(serde_json::from_str(body).unwrap()),
            );
        }
        let offline = PickPackageContext {
            pnpr_format: None,
            full_metadata: false,
            needs_full_metadata_for: Some(&|_, requirements| requirements.check_age),
            filter_metadata: false,
            cache_policy: crate::MetadataCachePolicy {
                network: pnpm_resolving_resolver_base::NetworkPolicy::Offline,
                ignore_missing_time_field: false,
            },
            metadata: crate::MetadataRequestContext {
                meta_cache: &meta_cache,
                fetch_locker: &shared_packument_fetch_locker(),
                cache_dir: Some(cache_dir.path()),
                http: crate::MetadataHttpClient {
                    http_client: &ThrottledClient::default(),
                    auth_headers: &AuthHeaders::default(),
                    retry_opts: RetryOpts::default(),
                },
            },
            store_view: None,
        };
        let mut opts = default_opts(registry);
        opts.policy.published_by = Some(parse_cutoff("2025-01-01T00:00:00Z"));
        opts.policy.published_by_exclude = excluded.then_some(&pin);
        opts.include_latest_tag = latest;
        if memory == Some(PACKAGE_BODY) {
            let absent = pick_package(&offline, &version_spec("acme", "2.0.0"), &opts)
                .await
                .unwrap();
            assert!(absent.picked_package.is_none());
        }
        let cached = pick_package(&offline, &version_spec("acme", "1.1.0"), &opts)
            .await
            .unwrap();
        assert_eq!(cached.picked_package.unwrap().version.to_string(), "1.1.0");
        let memory_only = PickPackageContext {
            metadata: crate::MetadataRequestContext { cache_dir: None, ..offline.metadata },
            ..offline
        };
        opts.include_latest_tag = false;
        opts.policy.published_by_exclude = None;
        if !excluded && abbreviated.is_none() {
            let absent = pick_package(&memory_only, &version_spec("acme", "2.0.0"), &opts)
                .await
                .unwrap();
            assert!(absent.picked_package.is_none());
        }
    }
}

/// A release-age upgrade is remembered within one install, but not by a
/// metadata cache reused by the next install.
#[tokio::test]
async fn published_by_upgrade_marker_is_scoped_to_install() {
    let mut server = mockito::Server::new_async().await;
    let full_mock = server
        .mock("GET", "/acme")
        .match_header("accept", "application/json; q=1.0, */*")
        .match_header("if-none-match", mockito::Matcher::Missing)
        .match_header("if-modified-since", mockito::Matcher::Missing)
        .with_status(200)
        .with_body(PARTIAL_TIME_PACKAGE_BODY)
        .expect(2)
        .create_async()
        .await;

    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    // The document a prior mirror load would have produced: abbreviated
    // (no `time`), carrying the mirror's etag next to the fixture's `modified`.
    let mut seeded: pnpm_registry::Package =
        serde_json::from_str(ABBREVIATED_BODY).expect("parse fixture");
    seeded.etag = Some(r#""acme-etag""#.to_string());
    meta_cache.set(format!("{registry}\u{0}acme"), Arc::new(seeded));
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = PickPackageContext {
        pnpr_format: None,
        full_metadata: false,
        needs_full_metadata_for: None,
        filter_metadata: false,
        cache_policy: crate::MetadataCachePolicy {
            network: pnpm_resolving_resolver_base::NetworkPolicy::Online,
            // The post-304 document still has no `time`, so let the picker
            // take its warn-and-skip fallback instead of erroring.
            ignore_missing_time_field: true,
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
    // Cutoff before `modified=2024-12-01`, so the upgrade trigger fires.
    opts.policy.published_by = Some(parse_cutoff("2023-01-01T00:00:00Z"));

    let _ = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("first pick");
    let _ = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("second pick");

    // A new install gets fresh fetch state but reuses the caller-owned metadata
    // cache. It must retry the upgrade instead of inheriting the first
    // install's marker from the cached Package.
    let next_install_fetch_locker = shared_packument_fetch_locker();
    let next_install_ctx = PickPackageContext {
        pnpr_format: None,
        full_metadata: false,
        needs_full_metadata_for: None,
        filter_metadata: false,
        cache_policy: crate::MetadataCachePolicy {
            network: pnpm_resolving_resolver_base::NetworkPolicy::Online,
            ignore_missing_time_field: true,
        },
        store_view: None,
        metadata: crate::MetadataRequestContext {
            meta_cache: &meta_cache,
            fetch_locker: &next_install_fetch_locker,
            cache_dir: Some(cache_dir.path()),
            http: crate::MetadataHttpClient {
                http_client: &http_client,
                auth_headers: &auth_headers,
                retry_opts: RetryOpts::default(),
            },
        },
    };
    let _ = pick_package(&next_install_ctx, &range_spec("acme", "^1.0.0"), &opts)
        .await
        .expect("next install pick");

    // One request for each install: the repeat pick in the first install is
    // the only one suppressed.
    full_mock.assert_async().await;
}

/// The upgrade sends no validator, so a `304` answering it is unsolicited:
/// `fetch_full_metadata` retries once with intermediary cache reuse disabled
/// and then reports `NotModifiedWithoutCache`. A registry that keeps answering
/// that way has no fuller form to give, which must not fail an install that
/// would otherwise succeed.
#[tokio::test]
async fn published_by_upgrade_answering_repeated_304_does_not_fail_the_pick() {
    let mut server = mockito::Server::new_async().await;
    let full_mock = server
        .mock("GET", "/acme")
        .match_header("accept", "application/json; q=1.0, */*")
        .with_status(304)
        .expect(2)
        .create_async()
        .await;

    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let seeded: pnpm_registry::Package =
        serde_json::from_str(ABBREVIATED_BODY).expect("parse fixture");
    meta_cache.set(format!("{registry}\u{0}acme"), Arc::new(seeded));
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = PickPackageContext {
        pnpr_format: None,
        full_metadata: false,
        needs_full_metadata_for: None,
        filter_metadata: false,
        cache_policy: crate::MetadataCachePolicy {
            network: pnpm_resolving_resolver_base::NetworkPolicy::Online,
            // The retained document still has no `time`, so let the picker take
            // its warn-and-skip fallback instead of erroring.
            ignore_missing_time_field: true,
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
    opts.policy.published_by = Some(parse_cutoff("2023-01-01T00:00:00Z"));

    let result = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await
        .expect("a registry with no fuller form must not fail the pick");
    assert_eq!(
        result.picked_package.expect("picked").version.to_string(),
        "1.0.0",
        "the abbreviated document should still be picked from",
    );
    full_mock.assert_async().await;
}

/// A registry whose full representation is no more complete than its
/// abbreviated one answers the upgrade with `200`, not `304`. That outcome
/// has to be remembered too, or every dependency edge re-asks for the same
/// full document and one package amplifies into a request per edge.
#[tokio::test]
async fn published_by_upgrade_answering_200_is_remembered_across_picks() {
    let mut server = mockito::Server::new_async().await;
    let abbrev_mock = server
        .mock("GET", "/acme")
        .match_header(
            "accept",
            "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8, */*",
        )
        .with_status(200)
        .with_body(PARTIAL_TIME_PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;
    let full_mock = server
        .mock("GET", "/acme")
        .match_header("accept", "application/json; q=1.0, */*")
        .with_status(200)
        .with_body(PARTIAL_TIME_PACKAGE_BODY)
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
            // The upgraded document is still undecidable, so let the picker take
            // its warn-and-skip fallback instead of erroring.
            ignore_missing_time_field: true,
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
    opts.policy.published_by = Some(parse_cutoff("2023-01-01T00:00:00Z"));

    let _ = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("first pick");
    let _ = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("second pick");

    // One abbreviated fetch and one upgrade, not one upgrade per pick.
    abbrev_mock.assert_async().await;
    full_mock.assert_async().await;
}

/// A same-install checksum refresh can replace an abbreviated packument while
/// retaining its cache key. A prior document's upgrade marker must not
/// suppress the full-metadata check for that new response.
#[tokio::test]
async fn published_by_upgrade_marker_is_scoped_to_document() {
    let mut server = mockito::Server::new_async().await;
    let first_full_mock = server
        .mock("GET", "/acme")
        .match_header("accept", "application/json; q=1.0, */*")
        .match_header("if-none-match", mockito::Matcher::Missing)
        .match_header("if-modified-since", mockito::Matcher::Missing)
        .with_status(200)
        .with_body(PARTIAL_TIME_PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;
    let abbreviated_mock = server
        .mock("GET", "/acme")
        .match_header(
            "accept",
            "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8, */*",
        )
        .with_status(200)
        .with_header("etag", r#""acme-etag-2""#)
        .with_body(ABBREVIATED_BODY)
        .expect(1)
        .create_async()
        .await;
    let second_full_mock = server
        .mock("GET", "/acme")
        .match_header("accept", "application/json; q=1.0, */*")
        .match_header("if-none-match", mockito::Matcher::Missing)
        .match_header("if-modified-since", mockito::Matcher::Missing)
        .with_status(200)
        .with_body(PARTIAL_TIME_PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;

    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let mut seeded: pnpm_registry::Package =
        serde_json::from_str(ABBREVIATED_BODY).expect("parse fixture");
    seeded.etag = Some(r#""acme-etag""#.to_string());
    meta_cache.set(format!("{registry}\u{0}acme"), Arc::new(seeded));
    let fetch_locker = shared_packument_fetch_locker();
    let ctx = PickPackageContext {
        pnpr_format: None,
        full_metadata: false,
        needs_full_metadata_for: None,
        filter_metadata: false,
        cache_policy: crate::MetadataCachePolicy {
            network: pnpm_resolving_resolver_base::NetworkPolicy::Online,
            ignore_missing_time_field: true,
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
    opts.policy.published_by = Some(parse_cutoff("2023-01-01T00:00:00Z"));
    let _ = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("first pick");

    let update_opts = PickPackageOptions {
        request: crate::MetadataPickRequest { update_checksums: true, ..opts.request },
        ..opts
    };
    let _ = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &update_opts)
        .await
        .expect("checksum-refresh pick");

    first_full_mock.assert_async().await;
    abbreviated_mock.assert_async().await;
    second_full_mock.assert_async().await;
}

#[tokio::test]
async fn update_checksums_revalidates_a_mirror_that_could_answer_the_pick() {
    struct Case {
        name: &'static str,
        spec: RegistryPackageSpec,
        published_by: Option<Timestamp>,
        pick_lowest_version: bool,
    }
    let cutoff = Some(parse_cutoff("2025-01-01T00:00:00Z"));
    let cases = [
        Case {
            name: "range within the release-age window",
            spec: range_spec("acme", "^1.0.0"),
            published_by: cutoff,
            pick_lowest_version: false,
        },
        Case {
            name: "version within the release-age window",
            spec: version_spec("acme", "1.1.0"),
            published_by: cutoff,
            pick_lowest_version: false,
        },
        Case {
            name: "lowest version",
            spec: range_spec("acme", "^1.1.0"),
            published_by: None,
            pick_lowest_version: true,
        },
    ];
    let republished_body = PACKAGE_BODY.replace("BBBB", "CCCC");

    for Case {
        name,
        spec,
        published_by,
        pick_lowest_version,
    } in cases
    {
        let mut server = mockito::Server::new_async().await;
        let network_mock = server
            .mock("GET", "/acme")
            .with_status(200)
            .with_body(&republished_body)
            .expect(1)
            .create_async()
            .await;
        let registry = format!("{}/", server.url());
        let cache_dir = TempDir::new().expect("tempdir");
        let preloaded = serde_json::from_str(PACKAGE_BODY).expect("parse packument");
        persist_meta_to_mirror(cache_dir.path(), ABBREVIATED_META_DIR, &registry, &preloaded)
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
        let mut opts = default_opts(&registry);
        opts.policy.published_by = published_by;
        opts.pick_lowest_version = pick_lowest_version;
        opts.request.update_checksums = true;

        let picked =
            pick_package(&ctx, &spec, &opts).await.expect("pick").picked_package.expect("picked");
        assert_eq!(picked.version.to_string(), "1.1.0", "{name}");
        let integrity = picked.dist.integrity
            .as_ref()
            .expect("integrity")
            .to_string();
        assert!(integrity.starts_with("sha512-CCCC"), "{name}: {integrity}");
        network_mock.assert_async().await;
    }
}

/// Fully excluded packages (`minimumReleaseAgeExclude: ['acme']`) must bypass
/// the publishedBy file-mtime cache shortcut, otherwise a stale abbreviated
/// mirror can pin resolution to an old latest forever until the cutoff window
/// moves past the file mtime.
#[tokio::test]
async fn published_by_excluded_package_bypasses_mtime_shortcut_and_revalidates() {
    assert_recent_mirror_picks("acme", STALE_PACKAGE_BODY, 1, "1.1.0").await;
}

/// An exact-version exclusion admits a version younger than the cutoff, so a
/// mirror without that version is revalidated however recent it is.
#[tokio::test]
async fn published_by_mirror_missing_an_excluded_version_is_revalidated() {
    assert_recent_mirror_picks("acme@1.1.0", STALE_PACKAGE_BODY, 1, "1.1.0").await;
    assert_recent_mirror_picks("acme@1.0.0 || 1.1.0", STALE_PACKAGE_BODY, 1, "1.1.0").await;
}

#[tokio::test]
async fn published_by_mirror_holding_the_excluded_versions_answers_without_a_request() {
    assert_recent_mirror_picks("acme@1.1.0", PACKAGE_BODY, 0, "1.1.0").await;
    assert_recent_mirror_picks("other@1.1.0", STALE_PACKAGE_BODY, 0, "1.0.0").await;
}

/// Pick `acme@^1.0.0` twice from a mirror of `mirror_body` written after the
/// cutoff, with the registry serving [`PACKAGE_BODY`]. The second pick reads
/// what the first left in the in-memory cache.
async fn assert_recent_mirror_picks(
    exclude: &str,
    mirror_body: &str,
    expected_requests: usize,
    expected_version: &str,
) {
    let mut server = mockito::Server::new_async().await;
    let network_mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_header("etag", r#"W/"fresh""#)
        .with_body(PACKAGE_BODY)
        .expect(expected_requests)
        .create_async()
        .await;

    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());

    let preloaded: pnpm_registry::Package =
        serde_json::from_str(mirror_body).expect("parse mirror packument");
    persist_meta_to_mirror(cache_dir.path(), ABBREVIATED_META_DIR, &registry, &preloaded)
        .expect("warm mirror");
    let mirror_path =
        get_pkg_mirror_path(cache_dir.path(), ABBREVIATED_META_DIR, &registry, "acme")
            .expect("path");
    let forced_mtime: std::time::SystemTime =
        std::time::SystemTime::try_from(parse_cutoff("2024-01-01T00:00:00Z")).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&mirror_path)
        .expect("open mirror")
        .set_times(std::fs::FileTimes::new().set_modified(forced_mtime))
        .expect("set mirror mtime");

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

    let policy = create_package_version_policy([exclude]).expect("policy");
    let mut opts = default_opts(&registry);
    // Keep the mtime-guard condition deterministic: mirror mtime is set
    // explicitly to 2024-01-01 above.
    opts.policy.published_by = Some(parse_cutoff("2020-01-01T00:00:00Z"));
    opts.policy.published_by_exclude = Some(&policy);

    for pick in ["first", "second"] {
        let result = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts)
            .await
            .expect("ok");
        assert_eq!(
            result.picked_package.expect("picked").version.to_string(),
            expected_version,
            "{pick} pick with {exclude} excluded",
        );
    }
    network_mock.assert_async().await;
}

/// [`published_by_upgrade_answering_200_is_remembered_across_picks`] for an
/// online lowest-version pick, which reads the mirror before it fetches and
/// upgrades the mirror's document there.
#[tokio::test]
async fn published_by_upgrade_of_a_lowest_version_mirror_pick_is_remembered_across_picks() {
    let mut server = mockito::Server::new_async().await;
    let full_mock = server
        .mock("GET", "/acme")
        .match_header("accept", "application/json; q=1.0, */*")
        .with_status(200)
        .with_body(PARTIAL_TIME_PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;

    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let preloaded: pnpm_registry::Package =
        serde_json::from_str(ABBREVIATED_BODY).expect("parse abbreviated packument");
    persist_meta_to_mirror(cache_dir.path(), ABBREVIATED_META_DIR, &registry, &preloaded)
        .expect("warm mirror");
    // Older than the cutoff, so the release-age mtime shortcut does not
    // answer the pick before the lowest-version mirror read.
    let mirror_path =
        get_pkg_mirror_path(cache_dir.path(), ABBREVIATED_META_DIR, &registry, "acme")
            .expect("path");
    let forced_mtime: std::time::SystemTime =
        std::time::SystemTime::try_from(parse_cutoff("2022-01-01T00:00:00Z")).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&mirror_path)
        .expect("open mirror")
        .set_times(std::fs::FileTimes::new().set_modified(forced_mtime))
        .expect("set mirror mtime");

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
            ignore_missing_time_field: true,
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
    opts.pick_lowest_version = true;
    opts.policy.published_by = Some(parse_cutoff("2023-01-01T00:00:00Z"));

    let _ = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("first pick");
    let _ = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("second pick");

    full_mock.assert_async().await;
}

/// A mirror written after the cutoff holds every mature version, but not an
/// immature one that `minimumReleaseAgeExclude` lets through. The in-memory
/// entry a pick without the exclusion promotes from that mirror must not
/// answer an excluded pick with "no matching version".
/// An excluded range pick must not get the stale version either.
#[tokio::test]
async fn published_by_mirror_pick_revalidates_a_later_excluded_immature_version() {
    assert_later_excluded_pick_revalidates(version_spec("acme", "1.1.0")).await;
    assert_later_excluded_pick_revalidates(range_spec("acme", "^1.0.0")).await;
}

async fn assert_later_excluded_pick_revalidates(excluded_spec: RegistryPackageSpec) {
    let mut server = mockito::Server::new_async().await;
    let network_mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_body(PACKAGE_BODY)
        .expect(1)
        .create_async()
        .await;

    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let stale: pnpm_registry::Package =
        serde_json::from_str(STALE_PACKAGE_BODY).expect("parse stale packument");
    persist_meta_to_mirror(cache_dir.path(), ABBREVIATED_META_DIR, &registry, &stale)
        .expect("warm stale mirror");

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

    let policy = create_package_version_policy(["acme@1.1.0"]).expect("policy");
    let mut opts = default_opts(&registry);
    opts.policy.published_by = Some(parse_cutoff("2024-06-01T00:00:00Z"));

    let first = pick_package(&ctx, &range_spec("acme", "^1.0.0"), &opts).await.expect("range pick");
    assert_eq!(first.picked_package.expect("picked").version.to_string(), "1.0.0");

    opts.policy.published_by_exclude = Some(&policy);
    let second = pick_package(&ctx, &excluded_spec, &opts).await.expect("excluded pick");
    assert_eq!(second.picked_package.expect("picked").version.to_string(), "1.1.0");
    network_mock.assert_async().await;
}
