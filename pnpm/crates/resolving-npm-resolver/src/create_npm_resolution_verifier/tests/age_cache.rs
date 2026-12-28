use super::{
    super::create_npm_resolution_verifier,
    ScopeHook,
    ctx,
    default_opts,
    min_age_packument_json,
    now_at,
    registry_resolution,
};
use crate::CreateNpmResolutionVerifierOptions;
use pnpm_lockfile::{
    LockfileResolution,
    PkgName,
    RegistryResolution,
};
use pnpm_network::{
    AuthHeaders,
    MetadataCacheScope,
};
use pnpm_resolving_resolver_base::{
    ResolutionVerification,
    ResolutionVerifier,
};
use pretty_assertions::assert_eq;
use std::sync::Arc;
use tempfile::TempDir;

fn options(registry: &str, cache: &TempDir) -> CreateNpmResolutionVerifierOptions {
    let mut opts = default_opts(registry);
    opts.metadata.cache_dir = Some(cache.path().to_owned());
    opts.release_age.minimum_minutes = Some(1440);
    opts.now = Some(now_at("2025-12-01T00:00:00Z"));
    opts
}

async fn check(
    opts: CreateNpmResolutionVerifierOptions,
    resolution: &LockfileResolution,
) -> ResolutionVerification {
    let verifier = create_npm_resolution_verifier(opts);
    let name: PkgName = "acme".parse().unwrap();
    let result = verifier.verify(resolution, ctx(&name, "1.0.0")).await;
    if result == ResolutionVerification::Ok {
        verifier.record_verified_fetches();
    }
    result
}

#[tokio::test]
async fn cached_age_needs_the_same_integrity_and_a_sufficiently_old_timestamp() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let cache = TempDir::new().unwrap();
    let release = min_age_packument_json("acme", "1.0.0", "2025-11-28T12:00:00Z");
    let requests = server
        .mock("GET", "/acme")
        .with_header("content-type", "application/vnd.npm.install-v1+json")
        .with_body(release.to_string())
        .expect(3)
        .create_async()
        .await;
    let pin = registry_resolution();
    assert_eq!(check(options(&registry, &cache), &pin).await, ResolutionVerification::Ok);
    let mut older = options(&registry, &cache);
    older.release_age.minimum_minutes = Some(2 * 1440);
    assert_eq!(check(older, &pin).await, ResolutionVerification::Ok);
    let changed = LockfileResolution::Registry(RegistryResolution {
        integrity: ssri::Integrity::from(b"another tarball".as_slice()),
        revision: None,
    });
    assert_eq!(check(options(&registry, &cache), &changed).await, ResolutionVerification::Ok);
    let mut strict = options(&registry, &cache);
    strict.release_age.minimum_minutes = Some(3 * 1440);
    let result = check(strict, &pin).await;
    assert!(
        matches!(result, ResolutionVerification::Err { code: "MINIMUM_RELEASE_AGE_VIOLATION", .. }),
        "{result:?}",
    );
    requests.assert_async().await;
}

#[tokio::test]
async fn a_private_route_cannot_reuse_a_public_age_check() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let cache = TempDir::new().unwrap();
    let pin = registry_resolution();
    let public = server
        .mock("GET", "/acme")
        .with_header("content-type", "application/vnd.npm.install-v1+json")
        .with_body(min_age_packument_json("acme", "1.0.0", "2020-01-01T00:00:00Z").to_string())
        .create_async()
        .await;
    assert_eq!(check(options(&registry, &cache), &pin).await, ResolutionVerification::Ok);
    public.remove_async().await;
    let private = server
        .mock("GET", "/acme")
        .with_header("content-type", "application/vnd.npm.install-v1+json")
        .with_body(min_age_packument_json("acme", "1.0.0", "2025-11-30T12:00:00Z").to_string())
        .create_async()
        .await;
    let mut opts = options(&registry, &cache);
    let hook = ScopeHook { scope: MetadataCacheScope::Private { descriptor_id: "private".into() } };
    opts.metadata.auth_headers = Arc::new(AuthHeaders::default().with_route_hook(Arc::new(hook)));
    let result = check(opts, &pin).await;
    assert!(
        matches!(result, ResolutionVerification::Err { code: "MINIMUM_RELEASE_AGE_VIOLATION", .. }),
        "{result:?}",
    );
    private.assert_async().await;
}

#[tokio::test]
async fn head_bound_requires_a_successful_download_and_missing_time_tolerance() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let cache = TempDir::new().unwrap();
    let pin = registry_resolution();
    let heads = server
        .mock("HEAD", "/acme")
        .with_header("last-modified", "Mon, 01 Jan 2024 00:00:00 GMT")
        .expect(2)
        .create_async()
        .await;
    let metadata = server
        .mock("GET", "/acme")
        .with_header("content-type", "application/vnd.npm.install-v1+json")
        .with_body(min_age_packument_json("acme", "1.0.0", "2025-11-30T12:00:00Z").to_string())
        .expect(1)
        .create_async()
        .await;
    let planned = pnpm_resolving_resolver_base::PlannedCanonicalFetches::default();
    planned
        .set(std::collections::HashSet::from([("acme".to_owned(), "1.0.0".to_owned(), None)]))
        .unwrap();
    let planned_install = || {
        let mut opts = options(&registry, &cache);
        opts.metadata.ignore_missing_time_field = true;
        opts.artifacts.canonical_fetches = Some(Arc::clone(&planned));
        create_npm_resolution_verifier(opts)
    };
    let name: PkgName = "acme".parse().unwrap();
    let context = ctx(&name, "1.0.0");
    let abandoned = planned_install();
    assert_eq!(abandoned.verify(&pin, context).await, ResolutionVerification::Ok);
    drop(abandoned);
    let completed = planned_install();
    assert_eq!(completed.verify(&pin, context).await, ResolutionVerification::Ok);
    completed.record_verified_fetches();
    let mut warm = options(&registry, &cache);
    warm.metadata.ignore_missing_time_field = true;
    assert_eq!(check(warm, &pin).await, ResolutionVerification::Ok);
    let result = check(options(&registry, &cache), &pin).await;
    assert!(
        matches!(result, ResolutionVerification::Err { code: "MINIMUM_RELEASE_AGE_VIOLATION", .. }),
        "{result:?}",
    );
    heads.assert_async().await;
    metadata.assert_async().await;
}
