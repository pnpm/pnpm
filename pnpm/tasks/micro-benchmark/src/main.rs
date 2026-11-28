#![expect(clippy::print_stdout, reason = "developer tool, not part of the pnpm binary")]

mod lockfile_verification;
mod trust_history;
mod version_pick;
mod workspace_resolution;
mod workspace_sort;

use std::{
    fs,
    hint::black_box,
    path::Path,
    time::Duration,
};

use clap::Parser;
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

    /// Measure compact and full trust-history scans over 1,000 releases.
    #[clap(long, conflicts_with = "full_workspace_resolution")]
    trust_history: bool,

    /// Measure only the registry version-pick benchmarks.
    #[clap(long, conflicts_with_all = ["full_workspace_resolution", "trust_history"])]
    version_pick: bool,

    #[clap(long, help = "Measure concurrent tarball extraction for the selected workload matrix", conflicts_with_all = ["full_workspace_resolution", "trust_history", "version_pick"])]
    tarball_matrix: bool,

    #[clap(long, value_delimiter = ',', default_value = "1,8,32,128,256")]
    tarball_counts: Vec<usize>,

    #[clap(long, value_delimiter = ',', default_value = "8,32,64,256,2048")]
    files_per_tarball: Vec<usize>,

    #[clap(long, value_delimiter = ',', default_value = "128,1024")]
    bytes_per_file: Vec<usize>,

    #[clap(long, value_enum, value_delimiter = ',', default_values = ["compressible", "incompressible"])]
    payload_patterns: Vec<PayloadPattern>,

    #[clap(long, default_value_t = 20)]
    benchmark_time_seconds: u64,

    /// Compare against a baseline saved by `--save-baseline` without overwriting it.
    #[clap(long, conflicts_with_all = ["full_workspace_resolution", "save_baseline"])]
    compare_baseline: Option<String>,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum PayloadPattern {
    Compressible,
    Incompressible,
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

fn bench_concurrent_tarballs(criterion: &mut Criterion) {
    bench_tarball_matrix(
        criterion,
        &[BATCH_TARBALL_COUNT],
        &[BATCH_FILES_PER_TARBALL],
        &[128],
        &[PayloadPattern::Compressible],
        Duration::from_secs(20),
    );
}

fn bench_tarball_matrix(
    criterion: &mut Criterion,
    tarball_counts: &[usize],
    file_counts: &[usize],
    file_sizes: &[usize],
    payload_patterns: &[PayloadPattern],
    measurement_time: Duration,
) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut group = criterion.benchmark_group("tarball_batch");
    group.sample_size(10);
    group.measurement_time(measurement_time);
    let http_client = ThrottledClient::new_for_installs();
    for &tarball_count in tarball_counts {
        for &file_count in file_counts {
            for &file_size in file_sizes {
                for &payload_pattern in payload_patterns {
                    let mut server = mockito::Server::new();
                    let packages = mock_batch_packages(
                        &mut server,
                        tarball_count,
                        file_count,
                        file_size,
                        payload_pattern,
                    );
                    group.throughput(Throughput::Elements(
                        u64::try_from(
                            tarball_count
                                .checked_mul(file_count)
                                .expect("benchmark file count does not overflow usize"),
                        )
                        .expect("benchmark file count fits u64"),
                    ));
                    group.bench_function(
                        format!(
                            "{tarball_count}_tarballs_{file_count}_files_{file_size}_bytes_{payload_pattern:?}"
                        ),
                        |bencher| {
                            bencher
                                .to_async(&rt)
                                .iter(|| async {
                                    let dir = tempdir().unwrap();
                                    let store_dir = StoreDir::from(dir.path().to_path_buf());
                                    future::try_join_all(packages.iter().map(|package| async {
                                        ingest_benchmark_package(
                                            package,
                                            &http_client,
                                            &store_dir,
                                        )
                                        .await
                                    }))
                                    .await
                                    .unwrap()
                                    .iter()
                                    .map(std::collections::HashMap::len)
                                    .sum::<usize>()
                                });
                        },
                    );
                }
            }
        }
    }
    group.finish();
}

fn mock_batch_packages(
    server: &mut ServerGuard,
    tarball_count: usize,
    file_count: usize,
    file_size: usize,
    payload_pattern: PayloadPattern,
) -> Vec<BatchPackage> {
    (0..tarball_count)
        .map(|package_index| {
            let tarball =
                create_benchmark_tarball(package_index, file_count, file_size, payload_pattern);
            let path = format!("/batch-package-{package_index}.tgz");
            server
                .mock("GET", path.as_str())
                .with_status(200)
                .with_body(tarball.clone())
                .create();
            BatchPackage {
                id: format!("batch-package-{package_index}@1.0.0"),
                integrity: Integrity::from(tarball.as_slice()),
                unpacked_size: file_count * file_size,
                url: format!("{}{path}", server.url()),
                file_count: Some(file_count),
            }
        })
        .collect::<Vec<_>>()
}

async fn ingest_benchmark_package(
    package: &BatchPackage,
    http_client: &ThrottledClient,
    store_dir: &StoreDir,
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
            integrity: Some(&package.integrity),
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

fn create_benchmark_tarball(
    package_index: usize,
    file_count: usize,
    file_size: usize,
    payload_pattern: PayloadPattern,
) -> Vec<u8> {
    let encoder = GzEncoder::new(Vec::new(), Compression::fast());
    let mut archive = Builder::new(encoder);
    for file_index in 0..file_count {
        let content = benchmark_file(package_index, file_index, file_size, payload_pattern);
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

fn benchmark_file(
    package_index: usize,
    file_index: usize,
    file_size: usize,
    payload_pattern: PayloadPattern,
) -> Vec<u8> {
    let prefix = format!("package={package_index};file={file_index};").into_bytes();
    let mut content = match payload_pattern {
        PayloadPattern::Compressible => vec![
            u8::try_from((package_index + file_index) % 251)
                .expect("value is below 251");
            file_size
        ],
        PayloadPattern::Incompressible => (0..file_size)
            .scan(((package_index as u64) << 32 | file_index as u64) | 1, |state, _| {
                *state ^= *state << 13;
                *state ^= *state >> 7;
                *state ^= *state << 17;
                Some(*state as u8)
            })
            .collect(),
    };
    let prefix_length = prefix.len().min(content.len());
    content[..prefix_length].copy_from_slice(&prefix[..prefix_length]);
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

pub fn main() -> Result<(), String> {
    let CliArgs {
        save_baseline,
        full_workspace_resolution,
        trust_history,
        version_pick: version_pick_only,
        tarball_matrix,
        tarball_counts,
        files_per_tarball,
        bytes_per_file,
        payload_patterns,
        benchmark_time_seconds,
        compare_baseline,
    } = CliArgs::parse();
    if tarball_counts
        .iter()
        .chain(&files_per_tarball)
        .chain(&bytes_per_file)
        .any(|value| *value == 0)
    {
        return Err(
            "tarball counts, file counts, and file sizes must be greater than zero".to_string()
        );
    }
    if tarball_matrix && benchmark_time_seconds == 0 {
        return Err("benchmark time must be greater than zero".to_string());
    }
    if full_workspace_resolution {
        workspace_resolution::run_full_workspace_resolution();
        return Ok(());
    }
    if tarball_matrix {
        let mut criterion = Criterion::default().without_plots();
        if let Some(baseline) = save_baseline {
            criterion = criterion.save_baseline(baseline);
        }
        if let Some(baseline) = compare_baseline {
            criterion = criterion.retain_baseline(baseline, true);
        }
        bench_tarball_matrix(
            &mut criterion,
            &tarball_counts,
            &files_per_tarball,
            &bytes_per_file,
            &payload_patterns,
            Duration::from_secs(benchmark_time_seconds),
        );
        return Ok(());
    }
    let mut criterion = Criterion::default().without_plots();
    if let Some(baseline) = compare_baseline {
        criterion = criterion.retain_baseline(baseline, true);
    }
    if let Some(baseline) = save_baseline {
        criterion = criterion.save_baseline(baseline);
    }
    if run_selected_benchmark(&mut criterion, trust_history, version_pick_only) {
        return Ok(());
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
    bench_concurrent_tarballs(&mut criterion);
    bench_packument(&mut criterion, &packument);
    bench_lockfile(&mut criterion, &lockfile_dir);
    lockfile_verification::bench_local_containment(&mut criterion);
    version_pick::bench_version_pick(&mut criterion);
    workspace_resolution::bench_workspace_resolution(&mut criterion);
    workspace_sort::bench_workspace_sort(&mut criterion);

    Ok(())
}

fn run_selected_benchmark(
    criterion: &mut Criterion,
    trust_history_only: bool,
    version_pick_only: bool,
) -> bool {
    if trust_history_only {
        trust_history::bench_trust_history(criterion);
        return true;
    }
    if version_pick_only {
        version_pick::bench_version_pick(criterion);
        return true;
    }
    false
}
