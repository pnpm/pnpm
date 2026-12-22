use std::{
    collections::HashMap,
    hint::black_box,
    sync::Arc,
};

use criterion::{
    Criterion,
    Throughput,
};
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
    ProjectSnapshot,
};
use pnpm_lockfile_verification::{
    VerifyLockfileResolutionsOptions,
    collect_resolution_policy_violations,
    verify_lockfile_local_resolutions,
    verify_lockfile_resolutions,
};
use pnpm_network::{
    AuthHeaders,
    RetryOpts,
    ThrottledClient,
};
use pnpm_reporter::SilentReporter;
use pnpm_resolving_npm_resolver::{
    CreateNpmResolutionVerifierOptions,
    VerificationArtifacts,
    VerificationMetadataClient,
    VerificationReleaseAgeOptions,
    VerificationTrustOptions,
    create_npm_resolution_verifier,
};
use pnpm_resolving_resolver_base::{
    ResolutionVerification,
    ResolutionVerifier,
    VerifyCtx,
    VerifyFuture,
};
use serde_json::json;

const IMPORTERS: usize = 13_800;
const PACKAGES: usize = 256;
const VERIFY_PACKAGES: usize = 5_000;

struct AllMatchOk {
    policy: serde_json::Map<String, serde_json::Value>,
}

impl ResolutionVerifier for AllMatchOk {
    fn verify<'a>(
        &'a self,
        _resolution: &'a LockfileResolution,
        _ctx: VerifyCtx<'a>,
    ) -> VerifyFuture<'a> {
        Box::pin(async { ResolutionVerification::Ok })
    }

    fn policy(&self) -> &serde_json::Map<String, serde_json::Value> {
        &self.policy
    }

    fn can_trust_past_check(&self, _cached: &serde_json::Map<String, serde_json::Value>) -> bool {
        true
    }
}

fn many_registry_packages() -> Lockfile {
    let mut document = json!({
        "lockfileVersion": "9.0",
        "importers": { ".": { "dependencies": {
            "pkg-0": { "specifier": "1.0.0", "version": "1.0.0" }
        } } },
        "packages": {},
        "snapshots": {}
    });
    for index in 0..VERIFY_PACKAGES {
        let key = format!("pkg-{index}@1.0.0");
        document["packages"][&key] = json!({
            "resolution": {
                "integrity": "sha512-TIE61hcgbI/SlJh/0c1sT1SZbBlpg7WiZcs65WPJhoIZQPhH1SCpcGA7LgrVXT15lwN3HV4GQM/MJ9aKEn3Qfg=="
            }
        });
        document["snapshots"][&key] = json!({});
    }
    serde_json::from_value(document).unwrap()
}

fn default_npm_verifier() -> Arc<dyn ResolutionVerifier> {
    let verifier = create_npm_resolution_verifier(CreateNpmResolutionVerifierOptions {
        registries: HashMap::from([(
            "default".to_string(),
            "https://registry.npmjs.org/".to_string(),
        )]),
        registries_by_prefix: HashMap::new(),
        registry_options_by_url: None,
        now: None,
        release_age: VerificationReleaseAgeOptions {
            minimum_minutes: None,
            exclude: None,
            exclude_patterns: Vec::new(),
        },
        trust: VerificationTrustOptions {
            policy: None,
            exclude: None,
            exclude_patterns: Vec::new(),
            ignore_after: None,
        },
        metadata: VerificationMetadataClient {
            ignore_missing_time_field: false,
            http_client: Arc::new(ThrottledClient::default()),
            auth_headers: Arc::new(AuthHeaders::default()),
            cache_dir: None,
            meta_cache: None,
            offline: false,
            retry_opts: RetryOpts { retries: 0, ..RetryOpts::default() },
        },
        artifacts: VerificationArtifacts {
            observed_stats: None,
            canonical_fetches: None,
            lookups: None,
            published_tarball_mapper: None,
            reverse_routed_tarball_url: None,
        },
    });
    Arc::new(verifier)
}

/// A workspace link activates containment. Its per-importer walk should prune
/// the shared registry chain because none of those snapshots references a local package.
fn many_importers() -> Lockfile {
    let mut document = json!({
        "lockfileVersion": "9.0",
        "importers": { ".": { "dependencies": {
            "project-0": { "specifier": "workspace:*", "version": "link:projects/project-0" }
        } } },
        "packages": {},
        "snapshots": {}
    });
    for index in 0..PACKAGES {
        let key = format!("dep-{index}@1.0.0");
        document["packages"][&key] = json!({ "resolution": { "integrity": "sha512-deadbeef" } });
        document["snapshots"][&key] = if index + 1 == PACKAGES {
            json!({})
        } else {
            json!({ "dependencies": { format!("dep-{}", index + 1): "1.0.0" } })
        };
    }
    let mut lockfile: Lockfile = serde_json::from_value(document).unwrap();
    let importer: ProjectSnapshot = serde_json::from_value(json!({
        "dependencies": { "dep-0": { "specifier": "1.0.0", "version": "1.0.0" } }
    }))
    .unwrap();
    lockfile.importers.extend((0..IMPORTERS).map(|index| {
        (format!("projects/project-{index}"), importer.clone())
    }));
    lockfile
}

pub fn bench_local_containment(criterion: &mut Criterion) {
    let lockfile = many_importers();
    let mut group = criterion.benchmark_group("lockfile_verification");
    group.throughput(Throughput::Elements(lockfile.importers.len() as u64));
    group.bench_function("overlapping_importers", |bencher| {
        bencher.iter(|| verify_lockfile_local_resolutions(black_box(&lockfile), None).unwrap());
    });
    group.finish();
    bench_resolution_verification(criterion);
}

fn bench_resolution_verification(criterion: &mut Criterion) {
    let lockfile = many_registry_packages();
    let npm_verifier = default_npm_verifier();
    let matching_verifier: Arc<dyn ResolutionVerifier> =
        Arc::new(AllMatchOk { policy: serde_json::Map::new() });
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut group = criterion.benchmark_group("lockfile_resolution_verification");
    group.throughput(Throughput::Elements(VERIFY_PACKAGES as u64));
    bench_verify_variant(&mut group, &rt, "verify_no_active_policy_5k", &lockfile, &npm_verifier);
    group.bench_function("collect_no_active_policy_5k", |bencher| {
        bencher.iter(|| {
            let violations = rt
                .block_on(collect_resolution_policy_violations(
                    black_box(&lockfile),
                    std::slice::from_ref(&npm_verifier),
                    None,
                ))
                .unwrap();
            black_box(violations)
        });
    });
    bench_verify_variant(
        &mut group,
        &rt,
        "verify_matching_policy_5k",
        &lockfile,
        &matching_verifier,
    );
    group.finish();
}

fn bench_verify_variant(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
    rt: &tokio::runtime::Runtime,
    name: &str,
    lockfile: &Lockfile,
    verifier: &Arc<dyn ResolutionVerifier>,
) {
    let opts = VerifyLockfileResolutionsOptions::default();
    group.bench_function(name, |bencher| {
        bencher.iter(|| {
            rt.block_on(verify_lockfile_resolutions::<SilentReporter>(
                black_box(lockfile),
                std::slice::from_ref(verifier),
                &opts,
            ))
            .unwrap();
        });
    });
}
