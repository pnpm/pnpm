#![expect(clippy::print_stdout, reason = "developer tool, not part of the pnpm binary")]

mod lockfile_verification;
mod tarball_matrix;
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
use pipe_trait::Pipe;
use pnpm_registry::Package;
use project_root::get_project_root;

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

    #[clap(flatten)]
    tarball_matrix_args: TarballMatrixArgs,
}

#[derive(Debug, clap::Args)]
struct TarballMatrixArgs {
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

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum PayloadPattern {
    Compressible,
    Incompressible,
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
    let args = CliArgs::parse();
    validate_args(&args)?;
    if args.full_workspace_resolution {
        workspace_resolution::run_full_workspace_resolution();
        return Ok(());
    }
    if args.tarball_matrix {
        run_tarball_matrix(&args);
        return Ok(());
    }
    if run_selected_benchmark(&args) {
        return Ok(());
    }
    run_default_benchmarks(&args);
    Ok(())
}

fn validate_args(args: &CliArgs) -> Result<(), String> {
    let matrix = &args.tarball_matrix_args;
    if matrix.tarball_counts
        .iter()
        .chain(&matrix.files_per_tarball)
        .chain(&matrix.bytes_per_file)
        .any(|value| *value == 0)
    {
        return Err(
            "tarball counts, file counts, and file sizes must be greater than zero".to_string()
        );
    }
    if args.tarball_matrix && matrix.benchmark_time_seconds == 0 {
        return Err("benchmark time must be greater than zero".to_string());
    }
    Ok(())
}

fn run_tarball_matrix(args: &CliArgs) {
    let mut criterion = configured_criterion(args);
    let matrix = &args.tarball_matrix_args;
    tarball_matrix::bench_tarball_matrix(
        &mut criterion,
        &matrix.tarball_counts,
        &matrix.files_per_tarball,
        &matrix.bytes_per_file,
        &matrix.payload_patterns,
        Duration::from_secs(matrix.benchmark_time_seconds),
    );
}

fn run_default_benchmarks(args: &CliArgs) {
    let mut criterion = configured_criterion(args);
    let mut server = mockito::Server::new();
    let root = get_project_root().unwrap();
    let fixtures_folder = root.join("pnpm/tasks/micro-benchmark/fixtures");

    let packument = fixtures_folder
        .join("lodash.json")
        .pipe(fs::read)
        .unwrap();
    let lockfile_dir = root.join("pnpm/tasks/integrated-benchmark/src/fixtures");

    tarball_matrix::bench_tarball(&mut criterion, &mut server, &fixtures_folder);
    tarball_matrix::bench_concurrent_tarballs(&mut criterion);
    bench_packument(&mut criterion, &packument);
    bench_lockfile(&mut criterion, &lockfile_dir);
    lockfile_verification::bench_local_containment(&mut criterion);
    version_pick::bench_version_pick(&mut criterion);
    workspace_resolution::bench_workspace_resolution(&mut criterion);
    workspace_sort::bench_workspace_sort(&mut criterion);
}

fn run_selected_benchmark(args: &CliArgs) -> bool {
    let mut criterion = configured_criterion(args);
    if args.trust_history {
        trust_history::bench_trust_history(&mut criterion);
        return true;
    }
    if args.version_pick {
        version_pick::bench_version_pick(&mut criterion);
        return true;
    }
    false
}

fn configured_criterion(args: &CliArgs) -> Criterion {
    let mut criterion = Criterion::default().without_plots();
    if let Some(baseline) = &args.save_baseline {
        criterion = criterion.save_baseline(baseline.clone());
    }
    if let Some(baseline) = &args.tarball_matrix_args.compare_baseline {
        criterion = criterion.retain_baseline(baseline.clone(), true);
    }
    criterion
}
