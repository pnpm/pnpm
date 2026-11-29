use std::{
    fs,
    path::Path,
    time::Duration,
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
use pnpm_store_dir::StoreDir;
use pnpm_tarball::{
    ArchiveStoreProjection,
    IngestTarballToStore,
    RetryOpts,
};
use ssri::Integrity;
use tar::{
    Builder,
    Header,
};
use tempfile::tempdir;

use super::PayloadPattern;

const BATCH_TARBALL_COUNT: usize = 256;
const BATCH_FILES_PER_TARBALL: usize = 64;

pub(super) fn bench_tarball(
    criterion: &mut Criterion,
    server: &mut ServerGuard,
    fixtures_folder: &Path,
) {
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

pub(super) fn bench_concurrent_tarballs(criterion: &mut Criterion) {
    bench_tarball_matrix(
        criterion,
        &[BATCH_TARBALL_COUNT],
        &[BATCH_FILES_PER_TARBALL],
        &[128],
        &[PayloadPattern::Compressible],
        Duration::from_secs(20),
    );
}

pub(super) fn bench_tarball_matrix(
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
    let options =
        TarballWorkloadOptions { tarball_counts, file_counts, file_sizes, payload_patterns };
    for workload_index in 0..options.len() {
        bench_tarball_workload(&mut group, &rt, &http_client, options.get(workload_index));
    }
    group.finish();
}

struct TarballWorkloadOptions<'a> {
    tarball_counts: &'a [usize],
    file_counts: &'a [usize],
    file_sizes: &'a [usize],
    payload_patterns: &'a [PayloadPattern],
}

impl TarballWorkloadOptions<'_> {
    fn len(&self) -> usize {
        self.tarball_counts
            .len()
            .checked_mul(self.file_counts.len())
            .and_then(|count| count.checked_mul(self.file_sizes.len()))
            .and_then(|count| count.checked_mul(self.payload_patterns.len()))
            .expect("benchmark workload count does not overflow usize")
    }

    fn get(&self, index: usize) -> TarballWorkload {
        let payload_pattern =
            self.payload_patterns[index % self.payload_patterns.len()];
        let index = index / self.payload_patterns.len();
        let file_size = self.file_sizes[index % self.file_sizes.len()];
        let index = index / self.file_sizes.len();
        let file_count = self.file_counts[index % self.file_counts.len()];
        let tarball_count = self.tarball_counts[index / self.file_counts.len()];
        TarballWorkload { tarball_count, file_count, file_size, payload_pattern }
    }
}

#[derive(Clone, Copy)]
struct TarballWorkload {
    tarball_count: usize,
    file_count: usize,
    file_size: usize,
    payload_pattern: PayloadPattern,
}

fn bench_tarball_workload(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
    rt: &tokio::runtime::Runtime,
    http_client: &ThrottledClient,
    workload: TarballWorkload,
) {
    let TarballWorkload {
        tarball_count,
        file_count,
        file_size,
        payload_pattern,
    } = workload;
    let mut server = mockito::Server::new();
    let packages =
        mock_batch_packages(&mut server, tarball_count, file_count, file_size, payload_pattern);
    let total_files = tarball_count
        .checked_mul(file_count)
        .expect("benchmark file count does not overflow usize");
    group.throughput(Throughput::Elements(
        u64::try_from(total_files).expect("benchmark file count fits u64"),
    ));
    group.bench_function(
        format!(
            "{tarball_count}_tarballs_{file_count}_files_{file_size}_bytes_{payload_pattern:?}",
        ),
        |bencher| {
            bencher
                .to_async(rt)
                .iter(|| async {
                    let dir = tempdir().unwrap();
                    let store_dir = StoreDir::from(dir.path().to_path_buf());
                    future::try_join_all(
                        packages
                            .iter()
                            .map(|package| async {
                                ingest_benchmark_package(package, http_client, &store_dir).await
                            }),
                    )
                    .await
                    .unwrap()
                    .iter()
                    .map(std::collections::HashMap::len)
                    .sum::<usize>()
                });
        },
    );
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
