use std::{
    collections::BTreeMap,
    path::Path,
    sync::Arc,
};

use pnpm_lockfile::{
    RegistryOptions,
    RegistryServerType,
};
use pnpm_network::{
    AuthHeaders,
    RetryOpts,
    ThrottledClient,
};
use pnpm_registry::{
    InstallV2Entry,
    PackageVersion,
};
use pnpm_resolving_resolver_base::NetworkPolicy;
use serde_json::{
    Value,
    json,
};

use super::{
    AccessCheck,
    RecordPersistence,
    record_persistence,
    record_revision,
    with_release_record,
};
use crate::{
    InMemoryPackageMetaCache,
    PackumentFetchLocker,
    RegistryRevisionSelector,
    pick_package::PickPackageContext,
    shared_packument_fetch_locker,
};

const INTEGRITY: &str = "sha512-41Cifkg6e8TylSpdtTpeLVMqvSBEVzTttHvERD741+pnZ8ANv0004MRL43QKPDlK9cGvNp6NZWZUBlbGXYxxng==";

/// The state one install's picks share, with `registry` declared
/// `serverType: pnpr` unless `declared` is false.
struct Install {
    http_client: ThrottledClient,
    auth_headers: AuthHeaders,
    meta_cache: InMemoryPackageMetaCache,
    fetch_locker: PackumentFetchLocker,
    registry_options: BTreeMap<String, RegistryOptions>,
}

impl Install {
    fn new(registry: &str, declared: bool) -> Self {
        let server_type = declared.then_some(RegistryServerType::Pnpr);
        let options = RegistryOptions { server_type, ..Default::default() };
        Install {
            http_client: ThrottledClient::default(),
            auth_headers: AuthHeaders::default(),
            meta_cache: InMemoryPackageMetaCache::default(),
            fetch_locker: shared_packument_fetch_locker(),
            registry_options: BTreeMap::from([(registry.to_string(), options)]),
        }
    }

    fn ctx<'a>(
        &'a self,
        cache_dir: Option<&'a Path>,
        network: NetworkPolicy,
    ) -> PickPackageContext<'a, InMemoryPackageMetaCache> {
        PickPackageContext {
            pnpr_format: Some(crate::PnprFormatPolicy {
                registry_options: &self.registry_options,
                minimum_release_age: None,
            }),
            full_metadata: false,
            needs_full_metadata_for: None,
            filter_metadata: false,
            cache_policy: crate::MetadataCachePolicy { network, ..Default::default() },
            store_view: None,
            metadata: crate::MetadataRequestContext {
                meta_cache: &self.meta_cache,
                fetch_locker: &self.fetch_locker,
                cache_dir,
                http: crate::MetadataHttpClient {
                    http_client: &self.http_client,
                    auth_headers: &self.auth_headers,
                    retry_opts: RetryOpts::default(),
                },
            },
        }
    }
}

/// A version as pnpr's document lists it: `entry` names how, and `dist`
/// adds to its `dist`.
fn listed(name: &str, entry: InstallV2Entry, dist: &Value) -> Arc<PackageVersion> {
    let mut dist = dist.clone();
    dist["pnpr"] = json!({ "installV2": entry });
    let version = json!({ "name": name, "version": "1.0.0", "deprecated": "use 2", "dist": dist });
    Arc::new(serde_json::from_value(version).expect("version"))
}

fn record(name: &str, version: &str) -> String {
    json!({
        "name": name,
        "version": version,
        "integrity": INTEGRITY,
        "manifest": { "dependencies": { "dep": "^2.0.0" } },
    })
    .to_string()
}

fn integrity_of(version: &PackageVersion) -> Option<String> {
    version.dist.integrity.as_ref().map(ToString::to_string)
}

#[tokio::test]
async fn an_external_version_is_read_once_per_install_from_its_release_record() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme/1.0.0+r0")
        .with_body(record("acme", "1.0.0"))
        .expect(1)
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let install = Install::new(&registry, true);
    let ctx = install.ctx(None, NetworkPolicy::default());
    for _ in 0..2 {
        let picked = listed("acme", InstallV2Entry::External, &json!({}));
        let picked =
            with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
                .await
                .expect("read");
        assert_eq!(integrity_of(&picked).as_deref(), Some(INTEGRITY));
        // The deprecation may change after publication, so it comes from the
        // document, never from the release record.
        assert_eq!(picked.deprecated.as_deref(), Some("use 2"));
        assert!(
            picked.dependencies
                .as_ref()
                .is_some_and(|deps| deps.contains_key("dep")),
        );
    }
    mock.assert_async().await;
}

#[tokio::test]
async fn a_scoped_name_is_escaped_in_the_record_address() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/@acme%2Fwidget/1.0.0+r0")
        .with_body(record("@acme/widget", "1.0.0"))
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let install = Install::new(&registry, true);
    let ctx = install.ctx(None, NetworkPolicy::default());
    let picked = listed("@acme/widget", InstallV2Entry::External, &json!({}));
    with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
        .await
        .expect("read");
    mock.assert_async().await;
}

#[tokio::test]
async fn a_cached_record_is_read_offline() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme/1.0.0+r0")
        .with_header("cache-control", "public, max-age=31536000, immutable")
        .with_body(record("acme", "1.0.0"))
        .expect(1)
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let cache_dir = tempfile::tempdir().expect("cache dir");
    let first = Install::new(&registry, true);
    let picked = listed("acme", InstallV2Entry::External, &json!({}));
    let ctx = first.ctx(Some(cache_dir.path()), NetworkPolicy::default());
    with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
        .await
        .expect("fetched");

    let second = Install::new(&registry, true);
    let picked = listed("acme", InstallV2Entry::External, &json!({}));
    let ctx = second.ctx(Some(cache_dir.path()), NetworkPolicy::Offline);
    let picked =
        with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
            .await
            .expect("cached");
    assert_eq!(integrity_of(&picked).as_deref(), Some(INTEGRITY));
    mock.assert_async().await;
}

#[tokio::test]
async fn a_complete_version_and_an_undeclared_registry_read_no_record() {
    // No server: neither pick may reach the network.
    let registry = "http://127.0.0.1:9/";
    let install = Install::new(registry, true);
    let ctx = install.ctx(None, NetworkPolicy::default());
    let picked = listed("acme", InstallV2Entry::Complete, &json!({ "integrity": INTEGRITY }));
    let picked =
        with_release_record(&ctx, registry, picked, None, || AccessCheck::RegistryThisInstall)
            .await
            .expect("kept");
    assert_eq!(integrity_of(&picked).as_deref(), Some(INTEGRITY));

    let undeclared = Install::new(registry, false);
    let ctx = undeclared.ctx(None, NetworkPolicy::default());
    let picked = listed("acme", InstallV2Entry::External, &json!({}));
    with_release_record(&ctx, registry, picked, None, || AccessCheck::RegistryThisInstall)
        .await
        .expect("kept");
}

#[tokio::test]
async fn a_record_of_another_version_is_rejected() {
    let mut server = mockito::Server::new_async().await;
    let _mock = server
        .mock("GET", "/acme/1.0.0+r0")
        .with_body(record("acme", "1.0.1"))
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let install = Install::new(&registry, true);
    let ctx = install.ctx(None, NetworkPolicy::default());
    let picked = listed("acme", InstallV2Entry::External, &json!({}));
    let error =
        with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
            .await
            .expect_err("rejected");
    assert!(error.to_string().contains("acme@1.0.1"), "{error}");
}

#[tokio::test]
async fn an_override_of_another_revision_reads_that_revisions_record() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme/1.0.0+r0")
        .with_body(record("acme", "1.0.0"))
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let install = Install::new(&registry, true);
    let ctx = install.ctx(None, NetworkPolicy::default());
    let picked = listed("acme", InstallV2Entry::Complete, &json!({ "revision": 2 }));
    let requested = RegistryRevisionSelector::Valid(0);
    let picked = with_release_record(&ctx, &registry, picked, Some(&requested), || {
        AccessCheck::RegistryThisInstall
    })
    .await
    .expect("read");
    assert_eq!(picked.dist.revision, Some(json!(0)));
    assert_eq!(integrity_of(&picked).as_deref(), Some(INTEGRITY));
    mock.assert_async().await;
}

#[test]
fn every_cache_control_line_decides_a_records_persistence() {
    fn persistence(lines: &[&'static str]) -> RecordPersistence {
        let mut headers = reqwest::header::HeaderMap::new();
        for line in lines {
            headers.append(
                reqwest::header::CACHE_CONTROL,
                reqwest::header::HeaderValue::from_static(line),
            );
        }
        record_persistence(&headers)
    }
    assert_eq!(persistence(&["public, immutable"]), RecordPersistence::Shared);
    assert_eq!(persistence(&["private, no-store, immutable"]), RecordPersistence::Gated);
    assert_eq!(persistence(&["Private, No-Store, Immutable"]), RecordPersistence::Gated);
    assert_eq!(persistence(&["immutable", "private, no-store"]), RecordPersistence::Gated);
    assert_eq!(persistence(&["private, no-store"]), RecordPersistence::Ephemeral);
    assert_eq!(persistence(&[]), RecordPersistence::Ephemeral);
}

#[test]
fn the_record_a_pick_needs() {
    let registry = "https://registry.example/";
    let external = listed("acme", InstallV2Entry::External, &json!({ "revision": 2 }));
    assert_eq!(record_revision(&external, registry, None).unwrap(), Some(2));
    let complete = listed("acme", InstallV2Entry::Complete, &json!({ "revision": 2 }));
    assert_eq!(record_revision(&complete, registry, None).unwrap(), None);
    let selected = RegistryRevisionSelector::Valid(2);
    assert_eq!(record_revision(&complete, registry, Some(&selected)).unwrap(), None);
    let original = RegistryRevisionSelector::Valid(0);
    assert_eq!(record_revision(&complete, registry, Some(&original)).unwrap(), Some(0));
    // A version outside the revision protocol has only its original.
    let ordinary = listed("acme", InstallV2Entry::Complete, &json!({}));
    assert_eq!(
        record_revision(&ordinary, registry, Some(&RegistryRevisionSelector::Valid(1))).unwrap(),
        None,
    );
    let ordinary_external = listed("acme", InstallV2Entry::External, &json!({}));
    assert_eq!(record_revision(&ordinary_external, registry, None).unwrap(), Some(0));
    let another = RegistryRevisionSelector::Valid(1);
    assert_eq!(record_revision(&ordinary_external, registry, Some(&another)).unwrap(), None);

    for invalid in [json!("bad"), json!(-1), json!(9_007_199_254_740_992_u64)] {
        let malformed = listed("acme", InstallV2Entry::External, &json!({ "revision": invalid }));
        assert!(record_revision(&malformed, registry, None).is_err());
    }
}

#[tokio::test]
async fn a_malformed_revision_is_rejected_without_reading_a_record() {
    use miette::Diagnostic as _;

    let registry = "http://127.0.0.1:9/";
    let install = Install::new(registry, true);
    let ctx = install.ctx(None, NetworkPolicy::default());
    let picked = listed("acme", InstallV2Entry::External, &json!({ "revision": "bad" }));
    let error =
        with_release_record(&ctx, registry, picked, None, || AccessCheck::RegistryThisInstall)
            .await
            .expect_err("rejected");
    assert_eq!(
        error
            .code()
            .map(|code| code.to_string())
            .as_deref(),
        Some("ERR_PNPM_MALFORMED_METADATA"),
    );
    assert!(error.to_string().contains("acme@1.0.0"), "{error}");
}

#[tokio::test]
async fn a_record_that_may_still_change_is_not_kept_on_disk() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme/1.0.0+r0")
        .with_body(record("acme", "1.0.0"))
        .expect(2)
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let cache_dir = tempfile::tempdir().expect("cache dir");
    // Two installs: a record pnpr does not serve as immutable is read again.
    for _ in 0..2 {
        let install = Install::new(&registry, true);
        let picked = listed("acme", InstallV2Entry::External, &json!({}));
        let ctx = install.ctx(Some(cache_dir.path()), NetworkPolicy::default());
        with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
            .await
            .expect("fetched");
    }
    mock.assert_async().await;
}

#[tokio::test]
async fn an_oversized_record_is_refused() {
    let mut server = mockito::Server::new_async().await;
    let _mock = server
        .mock("GET", "/acme/1.0.0+r0")
        .with_body(vec![b' '; super::RELEASE_RECORD_BODY_LIMIT + 1])
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let install = Install::new(&registry, true);
    let ctx = install.ctx(None, NetworkPolicy::default());
    let picked = listed("acme", InstallV2Entry::External, &json!({}));
    let error =
        with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
            .await
            .expect_err("refused");
    assert!(error.to_string().contains("larger than"), "{error}");
}

/// A gated record pnpr has finished deriving (`private, no-store, immutable`).
const GATED_IMMUTABLE: &str = "private, no-store, immutable";

#[tokio::test]
async fn preview_fetches_an_immutable_record_without_saving_it() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme/1.0.0+r0")
        .with_header("cache-control", "public, max-age=31536000, immutable")
        .with_body(record("acme", "1.0.0"))
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let cache_dir = tempfile::tempdir().unwrap();
    let mut install = Install::new(&registry, true);
    install.meta_cache = InMemoryPackageMetaCache::for_preview();
    let picked = listed("acme", InstallV2Entry::External, &json!({}));
    let ctx = install.ctx(Some(cache_dir.path()), NetworkPolicy::default());
    with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
        .await
        .unwrap();
    mock.assert_async().await;
    assert!(
        cache_dir
            .path()
            .read_dir()
            .unwrap()
            .next()
            .is_none(),
    );
}

#[tokio::test]
async fn a_finished_caller_gated_record_is_kept_on_disk_for_its_caller() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme/1.0.0+r0")
        .with_header("cache-control", GATED_IMMUTABLE)
        .with_body(record("acme", "1.0.0"))
        .expect(1)
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let cache_dir = tempfile::tempdir().expect("cache dir");
    let first = Install::new(&registry, true);
    let picked = listed("acme", InstallV2Entry::External, &json!({}));
    let ctx = first.ctx(Some(cache_dir.path()), NetworkPolicy::default());
    with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
        .await
        .expect("fetched");

    // A later install that has checked read access with the registry serves
    // the gated record from disk; the registry is not asked again.
    let second = Install::new(&registry, true);
    let picked = listed("acme", InstallV2Entry::External, &json!({}));
    let ctx = second.ctx(Some(cache_dir.path()), NetworkPolicy::default());
    let picked =
        with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
            .await
            .expect("cached");
    assert_eq!(integrity_of(&picked).as_deref(), Some(INTEGRITY));

    // Offline, where no access check is possible, the saved copy serves too.
    let third = Install::new(&registry, true);
    let picked = listed("acme", InstallV2Entry::External, &json!({}));
    let ctx = third.ctx(Some(cache_dir.path()), NetworkPolicy::Offline);
    let picked = with_release_record(&ctx, &registry, picked, None, || AccessCheck::NotThisInstall)
        .await
        .expect("cached");
    assert_eq!(integrity_of(&picked).as_deref(), Some(INTEGRITY));
    mock.assert_async().await;
}

#[tokio::test]
async fn an_online_pick_without_an_access_check_does_not_reuse_a_gated_record() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme/1.0.0+r0")
        .with_header("cache-control", GATED_IMMUTABLE)
        .with_body(record("acme", "1.0.0"))
        .expect(2)
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let cache_dir = tempfile::tempdir().expect("cache dir");
    // First install: access checked, the gated record is persisted.
    let first = Install::new(&registry, true);
    let picked = listed("acme", InstallV2Entry::External, &json!({}));
    let ctx = first.ctx(Some(cache_dir.path()), NetworkPolicy::default());
    with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
        .await
        .expect("fetched");

    // A later online install whose package document came from the mirror
    // (no registry request, so no access check) must not reuse the saved
    // copy: the record is fetched again, and the registry's refusal reaches
    // the caller.
    let second = Install::new(&registry, true);
    let picked = listed("acme", InstallV2Entry::External, &json!({}));
    let ctx = second.ctx(Some(cache_dir.path()), NetworkPolicy::default());
    with_release_record(&ctx, &registry, picked, None, || AccessCheck::NotThisInstall)
        .await
        .expect("re-fetched");
    mock.assert_async().await;
}

#[tokio::test]
async fn an_unfinished_gated_record_is_not_kept_on_disk() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme/1.0.0+r0")
        .with_header("cache-control", "private, no-store")
        .with_body(record("acme", "1.0.0"))
        .expect(2)
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let cache_dir = tempfile::tempdir().expect("cache dir");
    // A gated record without `immutable` may still gain archive facts, so
    // two installs each read it from the registry.
    for _ in 0..2 {
        let install = Install::new(&registry, true);
        let picked = listed("acme", InstallV2Entry::External, &json!({}));
        let ctx = install.ctx(Some(cache_dir.path()), NetworkPolicy::default());
        with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
            .await
            .expect("fetched");
    }
    mock.assert_async().await;
}

/// A route hook whose every route is private to one caller descriptor.
struct PrivateScope;

impl pnpm_network::UpstreamRouteHook for PrivateScope {
    fn authorize(&self, _: &str, _: Option<&str>) -> Option<String> {
        None
    }

    fn metadata_scope(&self, _: &str, _: Option<&str>) -> pnpm_network::MetadataCacheScope {
        pnpm_network::MetadataCacheScope::Private { descriptor_id: "test-descriptor".to_string() }
    }
}

#[tokio::test]
async fn a_caller_gated_record_stays_in_the_callers_own_mirror_namespace() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme/1.0.0+r0")
        .with_header("cache-control", GATED_IMMUTABLE)
        .with_body(record("acme", "1.0.0"))
        .expect(1)
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let cache_dir = tempfile::tempdir().expect("cache dir");
    let mut install = Install::new(&registry, true);
    install.auth_headers = AuthHeaders::default().with_route_hook(Arc::new(PrivateScope));
    let picked = listed("acme", InstallV2Entry::External, &json!({}));
    let ctx = install.ctx(Some(cache_dir.path()), NetworkPolicy::default());
    with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
        .await
        .expect("fetched");

    let scope =
        pnpm_network::MetadataCacheScope::Private { descriptor_id: "test-descriptor".to_string() };
    let private_dir = crate::mirror::scoped_meta_dir(&scope, crate::mirror::RELEASE_RECORDS_DIR);
    let private_path = crate::mirror::release_record_path(
        cache_dir.path(),
        &private_dir,
        &registry,
        "acme",
        ("1.0.0", 0),
        crate::mirror::RecordKind::Gated,
    )
    .expect("path");
    assert!(private_path.is_file(), "kept under {private_path:?}");
    let public_dir = crate::mirror::scoped_meta_dir(
        &pnpm_network::MetadataCacheScope::Public,
        crate::mirror::RELEASE_RECORDS_DIR,
    );
    let public_path = crate::mirror::release_record_path(
        cache_dir.path(),
        &public_dir,
        &registry,
        "acme",
        ("1.0.0", 0),
        crate::mirror::RecordKind::Shared,
    )
    .expect("path");
    assert!(!public_path.exists(), "not in the shared mirror at {public_path:?}");
    mock.assert_async().await;
}

#[tokio::test]
async fn the_record_address_decides_the_revision() {
    let mut server = mockito::Server::new_async().await;
    let mut body: Value = serde_json::from_str(&record("acme", "1.0.0")).expect("record");
    body["revision"] = json!(5);
    let _mock = server
        .mock("GET", "/acme/1.0.0+r0")
        .with_body(body.to_string())
        .create_async()
        .await;
    let registry = format!("{}/", server.url());
    let install = Install::new(&registry, true);
    let ctx = install.ctx(None, NetworkPolicy::default());
    let picked = listed("acme", InstallV2Entry::External, &json!({}));
    let picked =
        with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
            .await
            .expect("read");
    assert_eq!(picked.dist.revision, None);
}

#[tokio::test]
async fn local_release_records_retry_transient_statuses_but_not_denials() {
    use std::{
        sync::atomic::Ordering,
        time::Duration,
    };

    for status in [503, 403] {
        let mut server = mockito::Server::new_async().await;
        let failed = server
            .mock("GET", "/acme/1.0.0+r0")
            .with_status(status)
            .expect(1)
            .create_async()
            .await;
        let retries = usize::from(status == 503);
        let succeeded = server
            .mock("GET", "/acme/1.0.0+r0")
            .with_body(record("acme", "1.0.0"))
            .expect(retries)
            .create_async()
            .await;
        let registry = format!("{}/", server.url());
        let mut install = Install::new(&registry, true);
        let hook = Arc::new(LocalRecord::default());
        install.auth_headers =
            AuthHeaders::default().with_route_hook(Arc::<LocalRecord>::clone(&hook));
        let mut ctx = install.ctx(None, NetworkPolicy::default());
        ctx.metadata.http.retry_opts = RetryOpts {
            retries: 1,
            factor: 1,
            min_timeout: Duration::ZERO,
            max_timeout: Duration::ZERO,
        };
        let picked = listed("acme", InstallV2Entry::External, &json!({}));
        let result =
            with_release_record(&ctx, &registry, picked, None, || AccessCheck::RegistryThisInstall)
                .await;
        assert_eq!(result.is_ok(), status == 503);
        assert_eq!(hook.calls.load(Ordering::SeqCst), 1 + retries);
        failed.assert_async().await;
        succeeded.assert_async().await;
    }
}

#[derive(Default)]
struct LocalRecord {
    calls: std::sync::atomic::AtomicUsize,
}

impl pnpm_network::UpstreamRouteHook for LocalRecord {
    fn authorize(&self, _: &str, _: Option<&str>) -> Option<String> {
        None
    }

    fn fetch_local(
        &self,
        url: &str,
        _: reqwest::header::HeaderMap,
    ) -> Option<pnpm_network::LocalResponse> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let url = url.to_string();
        Some(Box::pin(async move { reqwest::get(url).await.unwrap() }))
    }
}
