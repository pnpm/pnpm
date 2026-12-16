#![expect(clippy::print_stdout, reason = "developer tool, not part of the pnpm binary")]

mod lockfile_verification;
mod trust_history;
mod version_pick;
mod versioning_plan;
mod workspace_resolution;
mod workspace_sort;

use std::{
    fs,
    hint::black_box,
    path::Path,
    time::Duration,
};

use clap::{
    ArgAction,
    Args,
    Command,
    FromArgMatches,
    Parser,
    error::ErrorKind,
};
use criterion::{
    Criterion,
    Throughput,
};
use flate2::{
    Compression,
    write::GzEncoder,
};
use futures_util::future;
use mockito::ServerGuard;
use pipe_trait::Pipe;
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
};
use pnpm_registry::Package;
use pnpm_store_dir::StoreDir;
use pnpm_tarball::{
    ArchiveStoreProjection,
    IngestTarballToStore,
    RetryOpts,
};
use project_root::get_project_root;
use ssri::Integrity;
use tar::{
    Builder,
    Header,
};
use tempfile::tempdir;

const BATCH_TARBALL_COUNT: usize = 256;
const BATCH_FILES_PER_TARBALL: usize = 64;

#[derive(Debug, Parser)]
struct CliArgs {
    #[clap(long, conflicts_with = "full_workspace_resolution")]
    save_baseline: Option<String>,

    /// Run each full-size workspace resolution shape once and print its
    /// timing instead of running the criterion suite. This size models a
    /// 331-importer workspace and has no statistical harness, so it takes
    /// no baseline: a regressed run can take minutes and several GiB.
    #[clap(long)]
    full_workspace_resolution: bool,

    #[clap(flatten)]
    selected: SelectedBenchmark,

    /// Compare against a baseline saved by `--save-baseline` without overwriting it.
    #[clap(long, conflicts_with_all = ["full_workspace_resolution", "save_baseline"])]
    compare_baseline: Option<String>,
}

#[derive(Debug, Clone, Copy)]
enum BenchmarkSuite {
    TrustHistory,
    VersionPick,
    LockfileVerification,
    VersioningPlan,
}

impl BenchmarkSuite {
    const ALL: [Self; 4] =
        [Self::TrustHistory, Self::VersionPick, Self::LockfileVerification, Self::VersioningPlan];

    const fn id(self) -> &'static str {
        match self {
            BenchmarkSuite::TrustHistory => "trust_history",
            BenchmarkSuite::VersionPick => "version_pick",
            BenchmarkSuite::LockfileVerification => "lockfile_verification",
            BenchmarkSuite::VersioningPlan => "versioning_plan",
        }
    }

    const fn flag(self) -> &'static str {
        match self {
            BenchmarkSuite::TrustHistory => "trust-history",
            BenchmarkSuite::VersionPick => "version-pick",
            BenchmarkSuite::LockfileVerification => "lockfile-verification",
            BenchmarkSuite::VersioningPlan => "versioning-plan",
        }
    }

    const fn help(self) -> &'static str {
        match self {
            BenchmarkSuite::TrustHistory => {
                "Measure compact and full trust-history scans over 1,000 releases."
            }
            BenchmarkSuite::VersionPick => "Measure only the registry version-pick benchmarks.",
            BenchmarkSuite::LockfileVerification => {
                "Measure only the lockfile-verification benchmarks."
            }
            BenchmarkSuite::VersioningPlan => {
                "Measure only the versioning release-plan benchmarks."
            }
        }
    }

    fn into_arg(self) -> clap::Arg {
        let mut conflicts = vec!["full_workspace_resolution"];
        conflicts.extend(
            Self::ALL
                .into_iter()
                .filter(|other| other.id() != self.id())
                .map(Self::id),
        );
        clap::Arg::new(self.id())
            .long(self.flag())
            .action(ArgAction::SetTrue)
            .conflicts_with_all(conflicts)
            .help(self.help())
    }
}

#[derive(Debug)]
struct SelectedBenchmark(Option<BenchmarkSuite>);

impl Args for SelectedBenchmark {
    fn augment_args(cmd: Command) -> Command {
        BenchmarkSuite::ALL
            .into_iter()
            .fold(cmd, |cmd, suite| cmd.arg(suite.into_arg()))
    }

    fn augment_args_for_update(cmd: Command) -> Command {
        Self::augment_args(cmd)
    }
}

impl FromArgMatches for SelectedBenchmark {
    fn from_arg_matches(matches: &clap::ArgMatches) -> Result<Self, clap::Error> {
        let suite = BenchmarkSuite::ALL
            .into_iter()
            .find(|candidate| matches.get_flag(candidate.id()));
        Ok(Self(suite))
    }

    fn update_from_arg_matches(&mut self, matches: &clap::ArgMatches) -> Result<(), clap::Error> {
        *self = Self::from_arg_matches(matches)
            .map_err(|err| clap::Error::raw(ErrorKind::ValueValidation, err.to_string()))?;
        Ok(())
    }
}

fn bench_tarball(criterion: &mut Criterion, server: &mut ServerGuard, fixtures_folder: &Path) {
    let mut group = criterion.benchmark_group("tarball");
    let file = fs::read(fixtures_folder.join("@fastify+error-3.3.0.tgz")).unwrap();
    server
        .mock("GET", "/@fastify+error-3.3.0.tgz")
        .with_status(201)
        .with_body(&file)
        .create();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    let url = &format!("{0}/@fastify+error-3.3.0.tgz", server.url());
    let package_integrity: Integrity = "sha512-dj7vjIn1Ar8sVXj2yAXiMNCJDmS9MQ9XMlIecX2dIzzhjSHCyKo4DdXjXMs7wKW2kj6yvVRSpuQjOZ3YLrh56w==".parse().expect("parse integrity string");

    let package = BatchPackage {
        id: "fast-querystring@1.0.0".to_string(),
        integrity: package_integrity,
        unpacked_size: 16697,
        url: url.clone(),
        file_count: None,
    };
    group.throughput(Throughput::Bytes(file.len() as u64));
    // An install builds one client per process, so its construction stays out
    // of the measured download.
    let http_client = ThrottledClient::new_for_installs();
    group.bench_function("download_dependency", |bencher| {
        bencher
            .to_async(&rt)
            .iter(|| async {
                // NOTE: the tempdir is being leaked, meaning the cleanup would be postponed until the end of the benchmark
                let dir = tempdir().unwrap();
                let store_dir = dir
                    .path()
                    .to_path_buf()
                    .pipe(StoreDir::from)
                    .pipe(Box::new)
                    .pipe(Box::leak);

                let cas_map = ingest_benchmark_package(&package, &http_client, store_dir)
                    .await
                    .unwrap();
                cas_map.len()
            });
    });

    group.finish();
}

fn bench_concurrent_tarballs(criterion: &mut Criterion, server: &mut ServerGuard) {
    let packages = mock_batch_packages(server);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut group = criterion.benchmark_group("tarball_batch");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(20));
    group.throughput(Throughput::Elements(
        u64::try_from(BATCH_TARBALL_COUNT * BATCH_FILES_PER_TARBALL)
            .expect("benchmark file count fits u64"),
    ));
    let http_client = ThrottledClient::new_for_installs();
    group.bench_function("cold_store_many_medium_tarballs", |bencher| {
        bencher
            .to_async(&rt)
            .iter(|| async {
                let dir = tempdir().unwrap();
                let store_dir = dir
                    .path()
                    .to_path_buf()
                    .pipe(StoreDir::from)
                    .pipe(Box::new)
                    .pipe(Box::leak);
                future::try_join_all(
                    packages
                        .iter()
                        .map(|package| async {
                            ingest_benchmark_package(package, &http_client, store_dir).await
                        }),
                )
                .await
                .unwrap()
                .iter()
                .map(std::collections::HashMap::len)
                .sum::<usize>()
            });
    });
    group.finish();
}

fn mock_batch_packages(server: &mut ServerGuard) -> Vec<BatchPackage> {
    (0..BATCH_TARBALL_COUNT)
        .map(|package_index| {
            let tarball = create_benchmark_tarball(package_index);
            let path = format!("/batch-package-{package_index}.tgz");
            server
                .mock("GET", path.as_str())
                .with_status(200)
                .with_body(tarball.clone())
                .create();
            BatchPackage {
                id: format!("batch-package-{package_index}@1.0.0"),
                integrity: Integrity::from(tarball.as_slice()),
                unpacked_size: BATCH_FILES_PER_TARBALL * benchmark_file(package_index, 0).len(),
                url: format!("{}{path}", server.url()),
                file_count: Some(BATCH_FILES_PER_TARBALL),
            }
        })
        .collect::<Vec<_>>()
}

async fn ingest_benchmark_package(
    package: &BatchPackage,
    http_client: &ThrottledClient,
    store_dir: &'static StoreDir,
) -> Result<pnpm_store_dir::FilesMap, pnpm_tarball::TarballError> {
    let auth_headers = AuthHeaders::default();
    IngestTarballToStore {
        fetching: pnpm_tarball::ArchiveFetchOptions {
            http_client,
            retry_opts: RetryOpts::default(),
            auth_headers: &auth_headers,
            offline: false,
            tar_limits: pnpm_tarball::TarLimits::default(),
        },
        store: pnpm_tarball::ArchiveStoreContext {
            dir: std::borrow::Cow::Borrowed(store_dir),
            index: None,
            index_writer: None,
            verify_integrity: true,
            strict_pkg_content_check: true,
            verified_files_cache: pnpm_store_dir::SharedVerifiedFilesCache::default(),
            prefetched_cas_paths: None,
        },
        package: pnpm_tarball::TarballPackage {
            integrity_kind: pnpm_tarball::IntegrityKind::Resource,
            integrity: pnpm_checkable_integrity::CheckableIntegrity::new(&package.integrity),
            unpacked_size: Some(package.unpacked_size),
            file_count: package.file_count,
            url: &package.url,
            id: &package.id,
        },
        requester: "",
        ignore_file_pattern: None,
        progress_reported: None,
        store_projection: ArchiveStoreProjection::Package { append_manifest: None },
    }
    .run_without_mem_cache::<pnpm_reporter::SilentReporter>()
    .await
}

struct BatchPackage {
    file_count: Option<usize>,
    id: String,
    integrity: Integrity,
    unpacked_size: usize,
    url: String,
}

fn create_benchmark_tarball(package_index: usize) -> Vec<u8> {
    let encoder = GzEncoder::new(Vec::new(), Compression::fast());
    let mut archive = Builder::new(encoder);
    for file_index in 0..BATCH_FILES_PER_TARBALL {
        let content = benchmark_file(package_index, file_index);
        let mut header = Header::new_gnu();
        header
            .set_path(format!("package/files/file-{file_index}.txt"))
            .unwrap();
        header.set_size(u64::try_from(content.len()).expect("benchmark file size fits u64"));
        header.set_mode(0o644);
        header.set_cksum();
        archive.append(&header, content.as_slice()).unwrap();
    }
    let encoder = archive.into_inner().unwrap();
    encoder.finish().unwrap()
}

fn benchmark_file(package_index: usize, file_index: usize) -> Vec<u8> {
    let prefix = format!("package={package_index};file={file_index};").into_bytes();
    let mut content =
        vec![u8::try_from((package_index + file_index) % 251).expect("value is below 251"); 128];
    content[..prefix.len()].copy_from_slice(&prefix);
    content
}

/// Isolate pacquet's resolve-time metadata parse: deserialize a registry
/// packument into [`Package`], then pick and hydrate a version, the CPU
/// `Package::fetch_from_registry` pays on the resolve hot path, minus the
/// network. `PackageVersions` captures each version as a raw fragment and
/// hydrates lazily, so this also guards that optimization: a regression that
/// eagerly hydrates every version would surface here as a parse blowup.
fn bench_packument(criterion: &mut Criterion, bytes: &[u8]) {
    let mut group = criterion.benchmark_group("packument");
    group.throughput(Throughput::Bytes(bytes.len() as u64));
    group.bench_function("parse", |bencher| {
        bencher.iter(|| {
            let package: Package = serde_json::from_slice(black_box(bytes)).unwrap();
            let latest = package.dist_tag("latest").expect("lodash lists a `latest` dist-tag");
            let manifest = package.versions.get(latest).expect("the `latest` manifest hydrates");
            black_box(manifest)
        });
    });
    group.finish();
}

/// Isolate the lockfile-parse sink
/// ([`pnpm_lockfile::Lockfile::load_wanted_from_dir`], `serde-saphyr`). The
/// per-iteration file read is page-cache-warm after the first pass, so the
/// 12k-line YAML parse dominates the measurement.
fn bench_lockfile(criterion: &mut Criterion, dir: &Path) {
    assert!(
        pnpm_lockfile::Lockfile::load_wanted_from_dir(dir).unwrap().is_some(),
        "fixture lockfile must parse to Some, else the bench measures nothing",
    );
    let bytes = fs::metadata(dir.join(pnpm_lockfile::Lockfile::FILE_NAME)).unwrap().len();
    let mut group = criterion.benchmark_group("lockfile");
    group.throughput(Throughput::Bytes(bytes));
    group.bench_function("parse_pnpm_lock", |bencher| {
        bencher.iter(|| {
            let lockfile = pnpm_lockfile::Lockfile::load_wanted_from_dir(black_box(dir)).unwrap();
            black_box(lockfile.is_some())
        });
    });
    group.finish();
}

fn main() {
    let CliArgs {
        save_baseline,
        full_workspace_resolution,
        selected,
        compare_baseline,
    } = CliArgs::parse();
    if full_workspace_resolution {
        workspace_resolution::run_full_workspace_resolution();
        return;
    }
    let mut criterion = Criterion::default().without_plots();
    if let Some(baseline) = compare_baseline {
        criterion = criterion.retain_baseline(baseline, true);
    }
    if let Some(baseline) = save_baseline {
        criterion = criterion.save_baseline(baseline);
    }
    if run_selected_benchmark(&mut criterion, &selected) {
        return;
    }
    let mut server = mockito::Server::new();
    let root = get_project_root().unwrap();
    let fixtures_folder = root.join("pnpm/tasks/micro-benchmark/fixtures");

    let packument = fixtures_folder
        .join("lodash.json")
        .pipe(fs::read)
        .unwrap();
    let lockfile_dir = root.join("pnpm/tasks/integrated-benchmark/src/fixtures");

    bench_tarball(&mut criterion, &mut server, &fixtures_folder);
    bench_concurrent_tarballs(&mut criterion, &mut server);
    bench_packument(&mut criterion, &packument);
    bench_lockfile(&mut criterion, &lockfile_dir);
    lockfile_verification::bench_local_containment(&mut criterion);
    version_pick::bench_version_pick(&mut criterion);
    versioning_plan::bench_versioning_plan(&mut criterion);
    workspace_resolution::bench_workspace_resolution(&mut criterion);
    workspace_sort::bench_workspace_sort(&mut criterion);
}

fn run_selected_benchmark(criterion: &mut Criterion, selected: &SelectedBenchmark) -> bool {
    let Some(suite) = selected.0 else {
        return false;
    };
    match suite {
        BenchmarkSuite::TrustHistory => trust_history::bench_trust_history(criterion),
        BenchmarkSuite::VersionPick => version_pick::bench_version_pick(criterion),
        BenchmarkSuite::LockfileVerification => {
            lockfile_verification::bench_local_containment(criterion);
        }
        BenchmarkSuite::VersioningPlan => versioning_plan::bench_versioning_plan(criterion),
    }
    true
}
