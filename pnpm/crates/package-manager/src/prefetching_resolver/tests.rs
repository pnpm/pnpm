use super::PrefetchingResolver;
use crate::PrefetchContext;
use pnpm_config::Config;
use pnpm_lockfile::{
    DirectoryResolution,
    LockfileResolution,
    TarballResolution,
};
use pnpm_network::ThrottledClient;
use pnpm_reporter::SilentReporter;
use pnpm_resolving_default_resolver::DefaultResolver;
use pnpm_resolving_npm_resolver::MINIMUM_RELEASE_AGE_VIOLATION_CODE;
use pnpm_resolving_resolver_base::{
    LatestQuery,
    ResolutionPolicyViolation,
    ResolveFuture,
    ResolveLatestFuture,
    ResolveOptions,
    ResolveResult,
    Resolver,
    WantedDependency,
};
use pnpm_store_dir::{
    SharedVerifiedFilesCache,
    StoreIndexWriter,
};
use pnpm_tarball::{
    MemCache,
    SharedReportedProgressKeys,
    package_mem_cache_key,
};
use serde_json::json;
use std::{
    io::Write,
    path::Path,
    sync::Arc,
};
use tempfile::tempdir;

fn result_with_manifest(name: &str, manifest: serde_json::Value) -> ResolveResult {
    let id = format!("{name}@1.0.0");
    ResolveResult {
        id: id.clone().into(),
        resolution: LockfileResolution::Tarball(TarballResolution {
            integrity: None,
            tarball: "https://registry.example/not-compatible.tgz".to_string(),
            revision: None,
            git_hosted: None,
            path: None,
        }),
        resolved_via: "npm-registry".to_string(),
        normalized_bare_specifier: None,
        alias: None,
        policy_violation: None,
        package: pnpm_resolving_resolver_base::ResolvedPackageInfo {
            name_ver: Some(id.parse().unwrap()),
            latest: None,
            published_at: None,
            manifest: Some(Arc::new(manifest)),
            non_deprecated_alternative: None,
        },
    }
}

fn result_without_manifest(name: &str) -> ResolveResult {
    let mut result = result_with_manifest(name, json!({}));
    result.package.manifest = None;
    result
}

fn alias_tarball_result(alias: &str, manifest: serde_json::Value) -> ResolveResult {
    ResolveResult {
        id: "https://registry.example/not-compatible.tgz".into(),
        resolution: LockfileResolution::Tarball(TarballResolution {
            integrity: None,
            tarball: "https://registry.example/not-compatible.tgz".to_string(),
            revision: None,
            git_hosted: None,
            path: None,
        }),
        resolved_via: "tarball".to_string(),
        normalized_bare_specifier: None,
        alias: Some(alias.to_string()),
        policy_violation: None,
        package: pnpm_resolving_resolver_base::ResolvedPackageInfo {
            name_ver: None,
            latest: None,
            published_at: None,
            manifest: Some(Arc::new(manifest)),
            non_deprecated_alternative: None,
        },
    }
}

fn anonymous_tarball_result(manifest: serde_json::Value) -> ResolveResult {
    ResolveResult {
        id: "https://registry.example/not-compatible.tgz".into(),
        resolution: LockfileResolution::Tarball(TarballResolution {
            integrity: None,
            tarball: "https://registry.example/not-compatible.tgz".to_string(),
            revision: None,
            git_hosted: None,
            path: None,
        }),
        resolved_via: "tarball".to_string(),
        normalized_bare_specifier: None,
        alias: None,
        policy_violation: None,
        package: pnpm_resolving_resolver_base::ResolvedPackageInfo {
            name_ver: None,
            latest: None,
            published_at: None,
            manifest: Some(Arc::new(manifest)),
            non_deprecated_alternative: None,
        },
    }
}

#[derive(Clone)]
struct FixedResolver {
    result: ResolveResult,
}

#[derive(Clone)]
struct DualResolver {
    with_manifest: ResolveResult,
    without_manifest: ResolveResult,
}

impl Resolver for DualResolver {
    fn resolve<'a>(
        &'a self,
        wanted_dependency: &'a WantedDependency,
        _opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a> {
        let result = if wanted_dependency.alias.as_deref() == Some("needs-manifest") {
            self.without_manifest.clone()
        } else {
            self.with_manifest.clone()
        };
        Box::pin(async move { Ok(Some(result)) })
    }

    fn resolve_latest<'a>(
        &'a self,
        _query: &'a LatestQuery,
        _opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        Box::pin(async { Ok(None) })
    }
}

impl Resolver for FixedResolver {
    fn resolve<'a>(
        &'a self,
        _wanted_dependency: &'a WantedDependency,
        _opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a> {
        let result = self.result.clone();
        Box::pin(async move { Ok(Some(result)) })
    }

    fn resolve_latest<'a>(
        &'a self,
        _query: &'a LatestQuery,
        _opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        Box::pin(async { Ok(None) })
    }
}

fn resolver_with_inner(
    dir: &Path,
    inner: Box<dyn Resolver>,
) -> PrefetchingResolver<SilentReporter> {
    resolver_with_prefetch(dir, inner, true)
}

fn resolver_with_prefetch(
    dir: &Path,
    inner: Box<dyn Resolver>,
    prefetch_downloads: bool,
) -> PrefetchingResolver<SilentReporter> {
    resolver_with_mem_cache(dir, inner, prefetch_downloads).0
}

fn resolver_with_mem_cache(
    dir: &Path,
    inner: Box<dyn Resolver>,
    prefetch_downloads: bool,
) -> (PrefetchingResolver<SilentReporter>, Arc<MemCache>) {
    resolver_with_config(dir, inner, prefetch_downloads, Config::new())
}

fn resolver_with_config(
    dir: &Path,
    inner: Box<dyn Resolver>,
    prefetch_downloads: bool,
    mut config: Config,
) -> (PrefetchingResolver<SilentReporter>, Arc<MemCache>) {
    config.store_dir = dir.join("store").into();
    config.global_virtual_store_dir = config.store_dir.links();
    config.cache_dir = dir.join("cache");
    // A test that drives the fetch to a failure should report it, not
    // spend a minute backing off from a mock server.
    config.fetch_retries = 0;
    let config = Box::leak(Box::new(config));
    let http_client = Arc::new(ThrottledClient::default());
    let mem_cache = Arc::new(MemCache::default());
    let (store_index_writer, _writer_task) = StoreIndexWriter::spawn_disabled();
    let resolver = PrefetchingResolver::new(
        inner,
        PrefetchContext {
            http_client: &http_client,
            mem_cache: &mem_cache,
            config,
            requester: "/project",
            supported_architectures: None,
            progress_reported: &SharedReportedProgressKeys::default(),
            store: crate::PrefetchStoreRefs {
                index: None,
                index_writer: Some(&store_index_writer),
                verified_files_cache: &SharedVerifiedFilesCache::default(),
            },
            policy: crate::PrefetchPolicy {
                downloads: prefetch_downloads,
                custom_session: None,
                tracked: None,
            },
        },
    );
    (resolver, mem_cache)
}

fn resolver() -> PrefetchingResolver<SilentReporter> {
    let dir = tempdir().unwrap();
    resolver_with_inner(dir.path(), Box::new(DefaultResolver::new(Vec::new())))
}

fn minimal_tarball(name: &str, version: &str) -> Vec<u8> {
    let manifest = serde_json::json!({ "name": name, "version": version }).to_string();
    let manifest = manifest.as_bytes();

    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_path("package/package.json").expect("set tar entry path");
    header.set_size(manifest.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder.append(&header, manifest).expect("append package.json to tar");
    let tar_bytes = builder.into_inner().expect("finish tar");

    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&tar_bytes).expect("gzip tar");
    encoder.finish().expect("finish gzip")
}

#[tokio::test]
async fn skips_prefetch_for_unsupported_optional_manifest() {
    let resolver = resolver();
    let wanted = WantedDependency { optional: Some(true), ..WantedDependency::default() };
    let result = result_with_manifest(
        "@pnpm.e2e/not-compatible-with-any-os",
        json!({
            "name": "@pnpm.e2e/not-compatible-with-any-os",
            "version": "1.0.0",
            "os": ["this-os-does-not-exist"]
        }),
    );

    assert!(resolver.should_skip_prefetch(&wanted, &result));
}

#[tokio::test]
async fn skips_prefetch_for_platform_inferred_from_optional_name() {
    let resolver = resolver();
    let wanted = WantedDependency { optional: Some(true), ..WantedDependency::default() };
    let result = result_with_manifest(
        "@esbuild/openharmony-arm64",
        json!({
            "name": "@esbuild/openharmony-arm64",
            "version": "1.0.0"
        }),
    );

    assert!(resolver.should_skip_prefetch(&wanted, &result));
}

#[tokio::test]
async fn skips_prefetch_for_manifestless_platform_inferred_name() {
    let resolver = resolver();
    let wanted = WantedDependency { optional: Some(true), ..WantedDependency::default() };
    let result = result_without_manifest("@esbuild/openharmony-arm64");

    assert!(resolver.should_skip_prefetch(&wanted, &result));
}

#[tokio::test]
async fn skips_prefetch_using_alias_when_manifest_name_missing() {
    let resolver = resolver();
    let wanted = WantedDependency {
        alias: Some("@esbuild/openharmony-arm64".to_string()),
        optional: Some(true),
        ..WantedDependency::default()
    };
    let result = alias_tarball_result("@esbuild/openharmony-arm64", json!({ "version": "1.0.0" }));

    assert!(resolver.should_skip_prefetch(&wanted, &result));
}

#[tokio::test]
async fn skips_prefetch_for_anonymous_manifest_with_explicit_platform_constraint() {
    let resolver = resolver();
    let wanted = WantedDependency { optional: Some(true), ..WantedDependency::default() };
    let result = anonymous_tarball_result(json!({
        "version": "1.0.0",
        "os": ["this-os-does-not-exist"]
    }));

    assert!(resolver.should_skip_prefetch(&wanted, &result));
}

#[tokio::test]
async fn resolve_populates_integrity_before_skipping_optional_prefetch() {
    let dir = tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let tarball_path = "/not-compatible-1.0.0.tgz";
    let tarball_url = format!("{}{tarball_path}", server.url());
    let get_mock = server
        .mock("GET", tarball_path)
        .with_status(200)
        .with_body(minimal_tarball("not-compatible", "1.0.0"))
        .expect(1)
        .create_async()
        .await;
    let mut result = result_with_manifest(
        "not-compatible",
        json!({
            "name": "not-compatible",
            "version": "1.0.0",
            "os": ["this-os-does-not-exist"]
        }),
    );
    result.resolution = LockfileResolution::Tarball(TarballResolution {
        integrity: None,
        tarball: tarball_url,
        revision: None,
        git_hosted: None,
        path: None,
    });
    let resolver = resolver_with_inner(dir.path(), Box::new(FixedResolver { result }));
    let wanted = WantedDependency { optional: Some(true), ..WantedDependency::default() };

    let resolved = resolver
        .resolve(&wanted, &ResolveOptions::default())
        .await
        .expect("resolve succeeds")
        .expect("resolver returns a result");

    let LockfileResolution::Tarball(tarball) = resolved.resolution else {
        panic!("expected tarball resolution");
    };
    assert!(tarball.integrity.is_some(), "unsupported optional tarball still needs integrity");
    get_mock.assert_async().await;
}

#[tokio::test]
async fn keeps_prefetch_check_off_non_tarball_resolutions() {
    let resolver = resolver();
    let wanted = WantedDependency { optional: Some(true), ..WantedDependency::default() };
    let mut result = result_with_manifest(
        "@pnpm.e2e/not-compatible-with-any-os",
        json!({
            "name": "@pnpm.e2e/not-compatible-with-any-os",
            "version": "1.0.0",
            "os": ["this-os-does-not-exist"]
        }),
    );
    result.resolution = LockfileResolution::Directory(DirectoryResolution {
        directory: "../not-compatible".to_string(),
    });

    assert!(!resolver.should_skip_prefetch(&wanted, &result));
}

#[tokio::test]
async fn keeps_prefetch_for_required_manifest() {
    let resolver = resolver();
    let wanted = WantedDependency { optional: Some(false), ..WantedDependency::default() };
    let result = result_with_manifest(
        "@pnpm.e2e/not-compatible-with-any-os",
        json!({
            "name": "@pnpm.e2e/not-compatible-with-any-os",
            "version": "1.0.0",
            "os": ["this-os-does-not-exist"]
        }),
    );

    assert!(!resolver.should_skip_prefetch(&wanted, &result));
}

const PINNED_INTEGRITY: &str = "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";

fn integrity_pinned_result(tarball_url: &str) -> ResolveResult {
    let mut result =
        result_with_manifest("pinned", json!({ "name": "pinned", "version": "1.0.0" }));
    result.resolution = LockfileResolution::Tarball(TarballResolution {
        integrity: Some(PINNED_INTEGRITY.parse().unwrap()),
        tarball: tarball_url.to_string(),
        revision: None,
        git_hosted: None,
        path: None,
    });
    result
}

/// <https://github.com/pnpm/pnpm/issues/13547>
#[tokio::test]
async fn populates_integrity_with_prefetching_off() {
    let dir = tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let tarball_path = "/unpinned-1.0.0.tgz";
    let get_mock = server
        .mock("GET", tarball_path)
        .with_status(200)
        .with_body(minimal_tarball("unpinned", "1.0.0"))
        .expect(1)
        .create_async()
        .await;
    let mut result = result_with_manifest("unpinned", json!({}));
    result.resolution = LockfileResolution::Tarball(TarballResolution {
        integrity: None,
        tarball: format!("{}{tarball_path}", server.url()),
        revision: None,
        git_hosted: None,
        path: None,
    });
    let resolver = resolver_with_prefetch(dir.path(), Box::new(FixedResolver { result }), false);

    let resolved = resolver
        .resolve(&WantedDependency::default(), &ResolveOptions::default())
        .await
        .expect("resolve succeeds")
        .expect("resolver returns a result");

    let LockfileResolution::Tarball(tarball) = resolved.resolution else {
        panic!("expected tarball resolution");
    };
    assert!(tarball.integrity.is_some(), "an unpinned tarball still needs its integrity");
    get_mock.assert_async().await;
}

#[tokio::test]
async fn learns_the_integrity_of_a_tarball_whose_integrity_holds_no_hash() {
    let dir = tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let tarball_path = "/emptily-pinned-1.0.0.tgz";
    let get_mock = server
        .mock("GET", tarball_path)
        .with_status(200)
        .with_body(minimal_tarball("emptily-pinned", "1.0.0"))
        .expect(1)
        .create_async()
        .await;
    let mut result = result_with_manifest("emptily-pinned", json!({}));
    result.resolution = LockfileResolution::Tarball(TarballResolution {
        integrity: Some("".parse().unwrap()),
        tarball: format!("{}{tarball_path}", server.url()),
        revision: None,
        git_hosted: None,
        path: None,
    });
    let resolver = resolver_with_prefetch(dir.path(), Box::new(FixedResolver { result }), false);

    let resolved = resolver
        .resolve(&WantedDependency::default(), &ResolveOptions::default())
        .await
        .expect("resolve succeeds")
        .expect("resolver returns a result");

    assert!(
        resolved.resolution.checkable_integrity().is_some(),
        "a tarball whose integrity holds no hash still needs its integrity",
    );
    get_mock.assert_async().await;
}

#[tokio::test]
async fn skips_the_background_download_with_prefetching_off() {
    let dir = tempdir().unwrap();
    let tarball_url = "https://registry.example/pinned-1.0.0.tgz";
    let resolver = resolver_with_prefetch(
        dir.path(),
        Box::new(FixedResolver { result: integrity_pinned_result(tarball_url) }),
        false,
    );

    resolver
        .resolve(&WantedDependency::default(), &ResolveOptions::default())
        .await
        .expect("resolve succeeds")
        .expect("resolver returns a result");

    assert!(resolver.spawned_downloads.is_empty(), "no download may be claimed");
}

#[tokio::test]
async fn claims_the_background_download_with_prefetching_on() {
    let dir = tempdir().unwrap();
    let tarball_url = "https://registry.example/pinned-1.0.0.tgz";
    let resolver = resolver_with_inner(
        dir.path(),
        Box::new(FixedResolver { result: integrity_pinned_result(tarball_url) }),
    );

    resolver
        .resolve(&WantedDependency::default(), &ResolveOptions::default())
        .await
        .expect("resolve succeeds")
        .expect("resolver returns a result");

    assert!(
        resolver.spawned_downloads.contains(&package_mem_cache_key(
            tarball_url,
            Some(&PINNED_INTEGRITY.parse().expect("parse integrity")),
            false,
        )),
        "the download must be claimed",
    );
}

fn immature(mut result: ResolveResult) -> ResolveResult {
    result.policy_violation = Some(ResolutionPolicyViolation {
        name: "pinned".parse().expect("parse package name"),
        version: "1.0.0".to_string(),
        resolution: result.resolution.clone(),
        code: MINIMUM_RELEASE_AGE_VIOLATION_CODE,
        reason: "is too new".to_string(),
    });
    result
}

async fn claims_the_download_of_an_immature_pick(strict: bool) -> bool {
    let dir = tempdir().unwrap();
    let result = immature(integrity_pinned_result("https://registry.example/pinned-1.0.0.tgz"));
    let mut config = Config::new();
    config.minimum_release_age_strict = Some(strict);
    let (resolver, _) =
        resolver_with_config(dir.path(), Box::new(FixedResolver { result }), true, config);

    resolver
        .resolve(&WantedDependency::default(), &ResolveOptions::default())
        .await
        .expect("resolve succeeds")
        .expect("resolver returns a result");

    !resolver.spawned_downloads.is_empty()
}

/// <https://github.com/pnpm/pnpm/issues/19448>
#[tokio::test]
async fn skips_the_background_download_of_a_pick_the_strict_policy_may_refuse() {
    assert!(!claims_the_download_of_an_immature_pick(true).await);
}

#[tokio::test]
async fn claims_the_background_download_of_an_immature_pick_the_loose_policy_accepts() {
    assert!(claims_the_download_of_an_immature_pick(false).await);
}

#[tokio::test]
async fn a_tracked_run_holds_the_download_of_a_pick_the_strict_policy_may_refuse() {
    let dir = tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let tarball = minimal_tarball("pinned", "1.0.0");
    let mut result = immature(integrity_pinned_result(&format!("{}/pinned.tgz", server.url())));
    if let LockfileResolution::Tarball(resolution) = &mut result.resolution {
        resolution.integrity = Some(ssri::Integrity::from(&tarball));
    }
    let get_mock = server
        .mock("GET", "/pinned.tgz")
        .with_body(tarball)
        .expect(1)
        .create_async()
        .await;
    let mut config = Config::new();
    config.minimum_release_age_strict = Some(true);
    let (mut resolver, mem_cache) =
        resolver_with_config(dir.path(), Box::new(FixedResolver { result }), true, config);
    let downloads = Arc::new(crate::PrefetchDownloads::default());
    resolver.tracked = Some(Arc::clone(&downloads));

    resolver
        .resolve(&WantedDependency::default(), &ResolveOptions::default())
        .await
        .expect("resolve succeeds")
        .expect("resolver returns a result");
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(mem_cache.is_empty(), "the download must not start before the run waits for it");

    assert!(downloads.wait().await.is_empty(), "the held download succeeds");
    get_mock.assert_async().await;
}

fn tarball_with_a_dependency(name: &str) -> Vec<u8> {
    let manifest = serde_json::json!({
        "name": name,
        "version": "1.0.0",
        "dependencies": { "ms": "2.1.2" },
    })
    .to_string();
    let manifest = manifest.as_bytes();

    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_path("package/package.json").expect("set tar entry path");
    header.set_size(manifest.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder.append(&header, manifest).expect("append package.json to tar");
    let tar_bytes = builder.into_inner().expect("finish tar");

    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&tar_bytes).expect("gzip tar");
    encoder.finish().expect("finish gzip")
}

fn manifestless_tarball_result(tarball_url: &str, integrity: &str) -> ResolveResult {
    manifestless_tarball_result_with_revision(tarball_url, integrity, None)
}

fn manifestless_tarball_result_with_revision(
    tarball_url: &str,
    integrity: &str,
    revision: Option<u64>,
) -> ResolveResult {
    let mut result = result_without_manifest("pinned");
    result.resolution = LockfileResolution::Tarball(TarballResolution {
        integrity: Some(integrity.parse().expect("parse integrity")),
        tarball: tarball_url.to_string(),
        revision: revision
            .map(std::convert::TryInto::try_into)
            .map(|into| into.expect("build revision")),
        git_hosted: None,
        path: None,
    });
    result
}

/// A revision's protocol allows exactly one GET, so the read that
/// recovers the manifest has to be that GET and has to publish where the
/// install pass looks. <https://github.com/pnpm/pnpm/issues/15021>
#[tokio::test]
async fn reads_a_revision_addressed_tarball_under_its_own_network_policy() {
    let dir = tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let tarball_path = "/revision-1.0.0.tgz";
    let body = tarball_with_a_dependency("revision");
    // A revision pins its tar, whatever the response compresses it with.
    let mut tar = Vec::new();
    std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(body.as_slice()), &mut tar)
        .expect("gunzip the fixture");
    let integrity = ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha512)
        .chain(&tar)
        .result()
        .to_string();
    let tarball_url = format!("{}{tarball_path}", server.url());
    let get_mock = server
        .mock("GET", tarball_path)
        .with_status(200)
        .with_body(body)
        .expect(1)
        .create_async()
        .await;
    let result = manifestless_tarball_result_with_revision(&tarball_url, &integrity, Some(1));
    let resolver = resolver_with_inner(dir.path(), Box::new(FixedResolver { result }));

    let resolved = resolver
        .resolve(&WantedDependency::default(), &ResolveOptions::default())
        .await
        .expect("resolve succeeds")
        .expect("resolver returns a result");

    let manifest = resolved.package.manifest.expect("the bundled manifest fills the gap");
    assert_eq!(dbg!(&manifest)["dependencies"]["ms"], json!("2.1.2"));
    get_mock.assert_async().await;
    let cache_key =
        package_mem_cache_key(&tarball_url, Some(&integrity.parse().expect("integrity")), true);
    assert!(
        resolver.ctx.mem_cache.contains_key(&cache_key),
        "the read publishes under the revision-addressed identity",
    );
    assert!(
        resolver.spawned_downloads.contains(&cache_key),
        "and claims it, so the prefetch spends no second GET",
    );
}

/// <https://github.com/pnpm/pnpm/issues/15000>,
/// <https://github.com/pnpm/pnpm/issues/15021>
#[tokio::test]
async fn reads_the_manifest_of_a_pinned_tarball_the_resolver_left_without_one() {
    let dir = tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let tarball_path = "/pinned-1.0.0.tgz";
    let body = tarball_with_a_dependency("pinned");
    let integrity = ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha512)
        .chain(&body)
        .result()
        .to_string();
    let get_mock = server
        .mock("GET", tarball_path)
        .with_status(200)
        .with_body(body)
        .expect(1)
        .create_async()
        .await;
    let result =
        manifestless_tarball_result(&format!("{}{tarball_path}", server.url()), &integrity);
    let resolver = resolver_with_prefetch(dir.path(), Box::new(FixedResolver { result }), false);

    let resolved = resolver
        .resolve(&WantedDependency::default(), &ResolveOptions::default())
        .await
        .expect("resolve succeeds")
        .expect("resolver returns a result");

    let manifest = resolved.package.manifest.expect("the bundled manifest fills the gap");
    assert_eq!(dbg!(&manifest)["dependencies"]["ms"], json!("2.1.2"));
    get_mock.assert_async().await;
    let cache_key = package_mem_cache_key(
        &format!("{}{tarball_path}", server.url()),
        Some(&integrity.parse().expect("parse integrity")),
        false,
    );
    assert!(
        resolver.ctx.mem_cache.contains_key(&cache_key),
        "the read publishes its extraction under the archive's own hash",
    );
    assert!(resolver.spawned_downloads.contains(&cache_key), "and claims the download");
}

/// The failing read is also what shows the download is claimed before the
/// fetch is attempted: a concurrent edge needing no read of its own would
/// otherwise reach the prefetch while this fetch is in flight and spend a
/// second request on the archive. <https://github.com/pnpm/pnpm/issues/15021>
#[tokio::test]
async fn refuses_a_manifest_read_from_a_tarball_that_fails_its_integrity() {
    let dir = tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let tarball_path = "/tampered-1.0.0.tgz";
    let get_mock = server
        .mock("GET", tarball_path)
        .with_status(200)
        .with_body(tarball_with_a_dependency("tampered"))
        .create_async()
        .await;
    let result =
        manifestless_tarball_result(&format!("{}{tarball_path}", server.url()), PINNED_INTEGRITY);
    let resolver = resolver_with_prefetch(dir.path(), Box::new(FixedResolver { result }), false);

    let error = resolver
        .resolve(&WantedDependency::default(), &ResolveOptions::default())
        .await
        .expect_err("a tarball that fails its pinned hash must not supply a manifest");

    assert!(dbg!(error.to_string()).contains("Integrity check failed"), "got: {error}");
    get_mock.assert_async().await;
    assert!(
        resolver.spawned_downloads.contains(&package_mem_cache_key(
            &format!("{}{tarball_path}", server.url()),
            Some(&PINNED_INTEGRITY.parse().expect("parse integrity")),
            false,
        )),
        "the download is claimed before the fetch, not after it",
    );
}

/// A tarball URL may itself end in `:sha512-…`, so concatenating a URL and
/// an integrity is not enough to tell a pinned read from an unpinned one.
#[tokio::test]
async fn a_url_spelling_another_url_and_its_integrity_gets_its_own_cache_cell() {
    let dir = tempdir().unwrap();
    let integrity = "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
    let pinned = manifestless_tarball_result("https://registry.example/x.tgz", integrity);
    let mut unpinned = result_without_manifest("collider");
    unpinned.resolution = LockfileResolution::Tarball(TarballResolution {
        integrity: None,
        tarball: format!("https://registry.example/x.tgz:{integrity}"),
        revision: None,
        git_hosted: None,
        path: None,
    });
    let resolver =
        resolver_with_prefetch(dir.path(), Box::new(DefaultResolver::new(Vec::new())), false);

    let key = |result: &ResolveResult| {
        let LockfileResolution::Tarball(tarball) = &result.resolution else {
            panic!("expected tarball resolution");
        };
        resolver
            .tarball_metadata_cache_key(result, Some(tarball), "collider@1.0.0")
            .expect("build key")
    };

    assert_ne!(dbg!(key(&pinned)), dbg!(key(&unpinned)));
}

/// The read publishes its extraction under a key that names the network
/// policy, so two resolutions that share this cell would leave one of them
/// looking the archive up where nothing published it.
/// <https://github.com/pnpm/pnpm/issues/15021>
#[tokio::test]
async fn a_revision_addressed_resolution_gets_its_own_cache_cell() {
    let dir = tempdir().unwrap();
    let tarball_url = "https://registry.example/x.tgz";
    let direct = manifestless_tarball_result(tarball_url, PINNED_INTEGRITY);
    let revision =
        manifestless_tarball_result_with_revision(tarball_url, PINNED_INTEGRITY, Some(1));
    let resolver =
        resolver_with_prefetch(dir.path(), Box::new(DefaultResolver::new(Vec::new())), false);

    let key = |result: &ResolveResult| {
        let LockfileResolution::Tarball(tarball) = &result.resolution else {
            panic!("expected tarball resolution");
        };
        resolver
            .tarball_metadata_cache_key(result, Some(tarball), "pinned@1.0.0")
            .expect("build key")
    };

    assert_ne!(dbg!(key(&direct)), dbg!(key(&revision)));
}

/// <https://github.com/pnpm/pnpm/issues/15037>
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manifest_read_reuses_the_prefetch_already_in_flight() {
    let dir = tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let tarball_path = "/pinned-1.0.0.tgz";
    let body = tarball_with_a_dependency("pinned");
    let integrity = ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha512)
        .chain(&body)
        .result()
        .to_string();
    let tarball_url = format!("{}{tarball_path}", server.url());
    let get_mock = server
        .mock("GET", tarball_path)
        .with_status(200)
        .expect(1)
        .with_chunked_body({
            let body = body.clone();
            move |writer| {
                std::thread::sleep(std::time::Duration::from_millis(300));
                writer.write_all(&body)
            }
        })
        .create_async()
        .await;
    let mut with_manifest = integrity_pinned_result(&tarball_url);
    let pkg_integrity: ssri::Integrity = integrity.parse().expect("parse integrity");
    if let LockfileResolution::Tarball(tarball) = &mut with_manifest.resolution {
        tarball.integrity = Some(pkg_integrity.clone());
    }
    let without_manifest = manifestless_tarball_result(&tarball_url, &integrity);
    let (resolver, mem_cache) = resolver_with_mem_cache(
        dir.path(),
        Box::new(DualResolver { with_manifest, without_manifest }),
        true,
    );
    let cache_key = package_mem_cache_key(&tarball_url, Some(&pkg_integrity), false);

    let prefetched = resolver
        .resolve(&WantedDependency::default(), &ResolveOptions::default())
        .await
        .expect("prefetching resolve succeeds")
        .expect("resolver returns a result");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !mem_cache.contains_key(&cache_key) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("prefetch claimed the mem-cache slot");
    let read = resolver
        .resolve(
            &WantedDependency {
                alias: Some("needs-manifest".to_string()),
                ..WantedDependency::default()
            },
            &ResolveOptions::default(),
        )
        .await
        .expect("manifest read succeeds")
        .expect("resolver returns a result");

    assert!(prefetched.package.manifest.is_some(), "the prefetching edge keeps its manifest");
    let manifest = read.package.manifest.expect("the bundled manifest fills the gap");
    assert_eq!(dbg!(&manifest)["dependencies"]["ms"], json!("2.1.2"));
    get_mock.assert_async().await;
}

fn slow_first_attempt_body(
    body: Vec<u8>,
    request_started: Arc<tokio::sync::Notify>,
) -> impl Fn(&mut dyn std::io::Write) -> std::io::Result<()> + Send + Sync + 'static {
    let first_attempt = std::sync::atomic::AtomicBool::new(true);
    move |writer| {
        if first_attempt.swap(false, std::sync::atomic::Ordering::SeqCst) {
            request_started.notify_one();
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        writer.write_all(&body)
    }
}

async fn assert_waiter_cancellation_releases_download_claim(
    resolver: &Arc<PrefetchingResolver<SilentReporter>>,
    mem_cache: &MemCache,
    cache_key: &str,
) {
    mem_cache.insert(
        cache_key.to_owned(),
        Arc::new(tokio::sync::RwLock::new(pnpm_tarball::CacheValue::InProgress(Arc::new(
            tokio::sync::Notify::new(),
        )))),
    );
    let waiting_resolve = {
        let resolver = Arc::clone(resolver);
        tokio::spawn(async move {
            resolver.resolve(&WantedDependency::default(), &ResolveOptions::default()).await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !resolver.spawned_downloads.contains(cache_key) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("waiting manifest read claimed download");
    waiting_resolve.abort();
    let _ = waiting_resolve.await;
    assert!(!resolver.spawned_downloads.contains(cache_key));
    mem_cache.remove(cache_key);
}

/// <https://github.com/zkochan/pnpm-tasks/issues/23>
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_manifest_read_releases_slot_and_download_claim() {
    let dir = tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let tarball_path = "/pinned-cancel-1.0.0.tgz";
    let body = tarball_with_a_dependency("pinned");
    let integrity = ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha512)
        .chain(&body)
        .result()
        .to_string();
    let tarball_url = format!("{}{tarball_path}", server.url());
    let request_started = Arc::new(tokio::sync::Notify::new());
    let get_mock = server
        .mock("GET", tarball_path)
        .with_status(200)
        .expect(2)
        .with_chunked_body(slow_first_attempt_body(body, Arc::clone(&request_started)))
        .create_async()
        .await;
    let pkg_integrity: ssri::Integrity = integrity.parse().expect("parse integrity");
    let without_manifest = manifestless_tarball_result(&tarball_url, &integrity);
    let (resolver, mem_cache) = resolver_with_mem_cache(
        dir.path(),
        Box::new(FixedResolver { result: without_manifest }),
        true,
    );
    let resolver = Arc::new(resolver);
    let cache_key = package_mem_cache_key(&tarball_url, Some(&pkg_integrity), false);

    let first_resolve = {
        let resolver = Arc::clone(&resolver);
        tokio::spawn(async move {
            resolver.resolve(&WantedDependency::default(), &ResolveOptions::default()).await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !mem_cache.contains_key(&cache_key) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("first manifest read claimed the mem-cache slot");
    request_started.notified().await;
    first_resolve.abort();
    let _ = first_resolve.await;
    assert!(!resolver.spawned_downloads.contains(&cache_key));
    assert!(!mem_cache.contains_key(&cache_key));
    assert_waiter_cancellation_releases_download_claim(&resolver, &mem_cache, &cache_key).await;

    let read = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        resolver.resolve(&WantedDependency::default(), &ResolveOptions::default()),
    )
    .await
    .expect("second manifest read must not hang after first was cancelled")
    .expect("second manifest read succeeds")
    .expect("resolver returns a result");
    let manifest = read.package.manifest.expect("bundled manifest recovered");
    assert_eq!(manifest["dependencies"]["ms"], json!("2.1.2"));
    get_mock.assert_async().await;
}

mod custom_archives;
