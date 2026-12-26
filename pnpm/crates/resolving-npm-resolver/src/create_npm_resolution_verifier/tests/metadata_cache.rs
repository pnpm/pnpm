use super::{
    super::create_npm_resolution_verifier,
    FAKE_INTEGRITY,
    ScopeHook,
    ctx,
    default_opts,
    fake_integrity,
    now_at,
    registry_resolution,
    stable_trust_packument,
};
use crate::{
    InMemoryPackageMetaCache,
    PackageMetaCache,
    mirror::{
        ABBREVIATED_META_DIR,
        get_pkg_mirror_path,
        load_meta,
    },
    persist_meta_to_mirror,
};
use pnpm_lockfile::{
    LockfileResolution,
    PkgName,
    TarballResolution,
};
use pnpm_network::{
    AuthHeaders,
    MetadataCacheScope,
    UpstreamRouteHook,
};
use pnpm_registry::Package;
use pnpm_resolving_resolver_base::{
    ResolutionVerification,
    ResolutionVerifier,
    TrustPolicy,
};
use pretty_assertions::assert_eq;
use std::sync::Arc;
use tempfile::TempDir;

#[tokio::test]
async fn private_scope_verifier_ignores_public_mirror_and_writes_private_mirror() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let server_url = server.url();
    let public_tarball = format!("{server_url}/acme/-/acme-1.0.0.tgz");
    let private_tarball = format!("{server_url}/acme/-/acme-private-1.0.0.tgz");
    let public_packument = serde_json::json!({
        "name": "acme",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "acme",
                "version": "1.0.0",
                "dist": {
                    "integrity": FAKE_INTEGRITY,
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": public_tarball,
                }
            }
        }
    });
    let private_packument = serde_json::json!({
        "name": "acme",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "acme",
                "version": "1.0.0",
                "dist": {
                    "integrity": FAKE_INTEGRITY,
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": private_tarball,
                }
            }
        }
    });
    let _meta_mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_body(private_packument.to_string())
        .expect(1)
        .create_async()
        .await;
    let cache = TempDir::new().expect("tempdir");
    let public_meta: Package = serde_json::from_value(public_packument).expect("package parses");
    persist_meta_to_mirror(cache.path(), ABBREVIATED_META_DIR, &registry, &public_meta)
        .expect("warm public mirror");

    let mut opts = default_opts(&registry);
    opts.metadata.cache_dir = Some(cache.path().to_path_buf());
    opts.metadata.auth_headers = Arc::new(
        AuthHeaders::default()
            .with_route_hook(Arc::new(ScopeHook {
                scope: MetadataCacheScope::Private { descriptor_id: "private-scope".to_string() },
            }) as Arc<dyn UpstreamRouteHook>),
    );
    let verifier = create_npm_resolution_verifier(opts);
    let resolution = LockfileResolution::Tarball(TarballResolution {
        tarball: public_tarball.clone(),
        integrity: Some(fake_integrity()),
        revision: None,
        git_hosted: None,
        path: None,
    });
    let name: PkgName = "acme".parse().expect("parse");
    let result = verifier.verify(&resolution, ctx(&name, "1.0.0")).await;

    let ResolutionVerification::Err { code, .. } = result else {
        panic!("expected private metadata mismatch, got {result:?}");
    };
    assert_eq!(code, "TARBALL_URL_MISMATCH");

    let private_path = get_pkg_mirror_path(
        cache.path(),
        "v12/metadata-private/private-scope/metadata",
        &registry,
        "acme",
    )
    .expect("private mirror path");
    let private_meta = load_meta(&private_path).expect("private mirror written");
    let private_version = private_meta.versions.get("1.0.0").expect("private version");
    assert_eq!(private_version.dist.tarball, private_tarball);

    let public_path =
        get_pkg_mirror_path(cache.path(), ABBREVIATED_META_DIR, &registry, "acme").expect("path");
    let public_meta = load_meta(&public_path).expect("public mirror remains readable");
    let public_version = public_meta.versions.get("1.0.0").expect("public version");
    assert_eq!(public_version.dist.tarball, public_tarball);
}

#[tokio::test]
async fn registry_resolution_with_no_active_policy_skips_metadata_lookup() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let _meta_mock = server
        .mock("GET", "/acme")
        .expect(0)
        .create_async()
        .await;

    let opts = default_opts(&registry);
    let verifier = create_npm_resolution_verifier(opts);
    let name: PkgName = "acme".parse().expect("parse");
    assert!(!verifier.might_verify(&registry_resolution(), ctx(&name, "1.0.0")));
    let result = verifier.verify(&registry_resolution(), ctx(&name, "1.0.0")).await;

    assert_eq!(result, ResolutionVerification::Ok);
}

#[tokio::test]
async fn planned_fetch_head_shortcut_skips_the_metadata_body() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let _head_mock = server
        .mock("HEAD", "/acme")
        .with_status(200)
        .with_header("last-modified", "Mon, 01 Jan 2024 00:00:00 GMT")
        .expect(1)
        .create_async()
        .await;
    // The whole point: no metadata body is fetched for a planned entry
    // whose package-level Last-Modified is older than the cutoff.
    let _meta_mock = server
        .mock("GET", "/acme")
        .expect(0)
        .create_async()
        .await;
    let mut opts = default_opts(&registry);
    opts.metadata.ignore_missing_time_field = true;
    opts.release_age.minimum_minutes = Some(60 * 24);
    opts.now = Some(now_at("2025-12-01T00:00:00Z"));
    let planned = pnpm_resolving_resolver_base::PlannedCanonicalFetches::default();
    planned
        .set(std::collections::HashSet::from([("acme".to_string(), "1.0.0".to_string(), None)]))
        .expect("first fill");
    opts.artifacts.canonical_fetches = Some(std::sync::Arc::clone(&planned));
    let verifier = create_npm_resolution_verifier(opts);
    let result = verifier.verify(
        &registry_resolution(),
        ctx(&"acme".parse::<PkgName>().expect("parse"), "1.0.0"),
    )
    .await;
    assert_eq!(result, ResolutionVerification::Ok);
}

#[tokio::test]
async fn planned_fetch_head_shortcut_declines_the_latest_representable_date() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let _head_mock = server
        .mock("HEAD", "/acme")
        .with_status(200)
        .with_header("last-modified", "Thu, 30 Dec 9999 22:00:00 GMT")
        .expect(1)
        .create_async()
        .await;
    let _meta_mock = server
        .mock("GET", "/acme")
        .with_status(403)
        .expect(1)
        .create_async()
        .await;
    let mut opts = default_opts(&registry);
    opts.metadata.ignore_missing_time_field = true;
    opts.release_age.minimum_minutes = Some(60 * 24);
    opts.now = Some(now_at("2025-12-01T00:00:00Z"));
    let planned = pnpm_resolving_resolver_base::PlannedCanonicalFetches::default();
    planned
        .set(std::collections::HashSet::from([("acme".to_string(), "1.0.0".to_string(), None)]))
        .expect("first fill");
    opts.artifacts.canonical_fetches = Some(std::sync::Arc::clone(&planned));
    let verifier = create_npm_resolution_verifier(opts);
    let result = verifier.verify(
        &registry_resolution(),
        ctx(&"acme".parse::<PkgName>().expect("parse"), "1.0.0"),
    )
    .await;
    dbg!(&result);
    assert!(matches!(result, ResolutionVerification::FetchFailed { .. }));
}

/// A 403 on the metadata fetch (e.g. a CI token that is authenticated but not
/// authorized to read a private package) must not be reported as a lockfile
/// tarball-URL mismatch: the lockfile is correct, the fetch is the problem. The
/// verifier propagates the registry's own fetch error so the install aborts.
#[tokio::test]
async fn propagates_metadata_fetch_failure_instead_of_a_tampering_mismatch() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let server_url = server.url();
    let _meta_mock = server
        .mock("GET", "/private-pkg")
        .with_status(403)
        .with_body(r#"{"error":"Forbidden"}"#)
        .create_async()
        .await;

    let opts = default_opts(&registry);
    let verifier = create_npm_resolution_verifier(opts);
    let resolution = LockfileResolution::Tarball(TarballResolution {
        tarball: format!("{server_url}/private-pkg/-/private-pkg-1.0.0.tgz"),
        integrity: Some(fake_integrity()),
        revision: None,
        git_hosted: None,
        path: None,
    });
    let name: PkgName = "private-pkg".parse().expect("parse");
    let result = verifier.verify(&resolution, ctx(&name, "1.0.0")).await;

    // A transport failure aborts via FetchFailed, never a tampering-style
    // TARBALL_URL_MISMATCH.
    let ResolutionVerification::FetchFailed { message } = result else {
        panic!("expected FetchFailed, got {result:?}");
    };
    assert!(message.contains("403"), "message: {message}");
}

/// The resolver's shared packument lives for the whole install, so a
/// verifier that hydrated every manifest of it would keep them all.
#[tokio::test]
async fn policy_checks_read_the_shared_packument_without_hydrating_it() {
    let registry = "http://nonexistent.example.invalid/";
    let mut packument = stable_trust_packument("acme");
    packument["modified"] = serde_json::json!("2025-02-01T00:00:00.000Z");
    let shared: Arc<Package> = Arc::new(serde_json::from_value(packument).expect("package parses"));
    let cache = InMemoryPackageMetaCache::default();
    cache.set(format!("{registry}\x00acme:full"), Arc::clone(&shared));
    let mut opts = default_opts(registry);
    opts.metadata.meta_cache = Some(Arc::new(cache));
    opts.release_age.minimum_minutes = Some(60 * 24);
    opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    opts.now = Some(now_at("2025-12-01T00:00:00Z"));
    let verifier = create_npm_resolution_verifier(opts);
    let name: PkgName = "acme".parse().expect("parse");

    let result = verifier.verify(&registry_resolution(), ctx(&name, "1.1.0")).await;

    assert_eq!(result, ResolutionVerification::Ok);
    for version in shared.versions.keys() {
        assert!(!shared.versions.is_hydrated(version), "{version} was hydrated");
    }
}

#[tokio::test]
async fn pnpr_registry_reuses_abbreviated_cache_entry_for_trust_check() {
    let registry = "http://nonexistent.example.invalid/";
    let mut packument = stable_trust_packument("acme");
    packument["modified"] = serde_json::json!("2025-02-01T00:00:00.000Z");
    let shared: Arc<Package> = Arc::new(serde_json::from_value(packument).expect("package parses"));
    let cache = InMemoryPackageMetaCache::default();
    cache.set(format!("{registry}\x00acme"), Arc::clone(&shared));
    let mut opts = default_opts(registry);
    opts.metadata.meta_cache = Some(Arc::new(cache));
    opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    opts.registry_options_by_url = Some(std::collections::BTreeMap::from([(
        registry.to_string(),
        pnpm_lockfile::RegistryOptions {
            server_type: Some(pnpm_lockfile::RegistryServerType::Pnpr),
            ..Default::default()
        },
    )]));
    let verifier = create_npm_resolution_verifier(opts);
    let name: PkgName = "acme".parse().expect("parse");

    let result = verifier.verify(&registry_resolution(), ctx(&name, "1.1.0")).await;

    assert_eq!(result, ResolutionVerification::Ok);
}

#[tokio::test]
async fn pnpr_registry_frozen_lockfile_fetches_abbreviated_metadata_for_age_and_trust() {
    let mut server = mockito::Server::new_async().await;
    let mut packument = stable_trust_packument("acme");
    // `modified` is newer than the cutoff so the age check must read per-version `time`
    // from the abbreviated response rather than passing on `modified` alone. The check
    // runs at the current time: a fixed time that lags it widens the window the pnpr
    // document has to cover.
    packument["modified"] = serde_json::json!(
        (jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1)).to_string()
    );
    let abbrev_mock = server
        .mock("GET", "/acme")
        .match_header("accept", crate::fetch_full_metadata::ACCEPT_PNPR_DOC)
        .with_status(200)
        .with_body(packument.to_string())
        .expect_at_least(1)
        .create_async()
        .await;
    let full_mock = server
        .mock("GET", "/acme")
        .match_header("accept", "application/json; q=1.0, */*")
        .with_status(500)
        .expect(0)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let mut opts = default_opts(&registry);
    opts.release_age.minimum_minutes = Some(60 * 24);
    opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    opts.registry_options_by_url = Some(std::collections::BTreeMap::from([(
        registry,
        pnpm_lockfile::RegistryOptions {
            server_type: Some(pnpm_lockfile::RegistryServerType::Pnpr),
            ..Default::default()
        },
    )]));
    let verifier = create_npm_resolution_verifier(opts);
    let name: PkgName = "acme".parse().expect("parse");

    let result = verifier.verify(&registry_resolution(), ctx(&name, "1.1.0")).await;

    assert_eq!(result, ResolutionVerification::Ok);
    abbrev_mock.assert_async().await;
    full_mock.assert_async().await;
}

#[tokio::test]
async fn pnpr_registry_offline_falls_back_to_full_mirror_when_abbreviated_mirror_is_missing() {
    let registry = "http://nonexistent.example.invalid/";
    let cache_dir = TempDir::new().expect("tempdir");
    let packument: Package =
        serde_json::from_value(stable_trust_packument("acme")).expect("package parses");
    persist_meta_to_mirror(cache_dir.path(), crate::mirror::FULL_META_DIR, registry, &packument)
        .expect("persist full mirror");

    let mut opts = default_opts(registry);
    opts.metadata.cache_dir = Some(cache_dir.path().to_path_buf());
    opts.metadata.offline = true;
    opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    opts.registry_options_by_url = Some(std::collections::BTreeMap::from([(
        registry.to_string(),
        pnpm_lockfile::RegistryOptions {
            server_type: Some(pnpm_lockfile::RegistryServerType::Pnpr),
            ..Default::default()
        },
    )]));
    let verifier = create_npm_resolution_verifier(opts);
    let name: PkgName = "acme".parse().expect("parse");

    let result = verifier.verify(&registry_resolution(), ctx(&name, "1.1.0")).await;

    assert_eq!(result, ResolutionVerification::Ok);
}

#[tokio::test]
async fn shared_trust_lookups_separate_reference_time_windows() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let full = stable_trust_packument("acme");
    let mut clamped = full.clone();
    clamped["time"]["1.1.0"] = serde_json::json!("2025-03-01T00:00:00.000Z");
    let cache: Arc<dyn PackageMetaCache> = Arc::new(InMemoryPackageMetaCache::default());
    cache.set(format!("{registry}\x00acme"), Arc::new(serde_json::from_value(clamped).unwrap()));
    let full_fetch = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_body(full.to_string())
        .expect(1)
        .create_async()
        .await;
    let lookups = crate::VerifierLookups::default();
    let verifier_at = |now| {
        let mut opts = default_opts(&registry);
        opts.now = Some(now);
        opts.trust.policy = Some(TrustPolicy::NoDowngrade);
        opts.trust.ignore_after = Some(1440);
        opts.metadata.meta_cache = Some(Arc::clone(&cache));
        opts.artifacts.lookups = Some(lookups.clone());
        opts.registry_options_by_url = Some(std::collections::BTreeMap::from([(
            registry.clone(),
            pnpm_lockfile::RegistryOptions {
                server_type: Some(pnpm_lockfile::RegistryServerType::Pnpr),
                ..Default::default()
            },
        )]));
        create_npm_resolution_verifier(opts)
    };
    let now = jiff::Timestamp::now();
    let recent = verifier_at(now);
    let earlier = verifier_at(now - jiff::SignedDuration::from_hours(31 * 24));
    let name: PkgName = "acme".parse().unwrap();
    let recent_meta = recent.fetch_full_meta_for_trust(&registry, &name).await.unwrap();
    assert_eq!(recent_meta.time.as_ref().unwrap()["1.1.0"], "2025-03-01T00:00:00.000Z");
    let earlier_meta = earlier.fetch_full_meta_for_trust(&registry, &name).await.unwrap();
    assert_eq!(earlier_meta.time.as_ref().unwrap()["1.1.0"], "2025-02-01T00:00:00.000Z");
    let repeated = earlier.fetch_full_meta_for_trust(&registry, &name).await.unwrap();
    assert_eq!(repeated.time, earlier_meta.time);
    full_fetch.assert_async().await;
}
