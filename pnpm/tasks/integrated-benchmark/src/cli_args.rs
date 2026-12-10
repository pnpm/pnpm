pub use benchmark_scenario::{
    BenchmarkScenario,
    Cleanup,
    ColdPnprCache,
};

mod benchmark_scenario;

use clap::{
    Args,
    Parser,
    ValueEnum,
};
use std::{
    path::PathBuf,
    process::Command,
    str::FromStr,
};

#[derive(Debug, Parser)]
pub struct CliArgs {
    /// Flags to pass to `hyperfine`.
    #[clap(flatten)]
    pub hyperfine_options: HyperfineOptions,
    /// Path to the work environment.
    #[clap(long, short, default_value = "bench-work-env")]
    pub work_env: PathBuf,
    /// Diagnostic: run every `pnpr` mock/server with
    /// `RUST_LOG=pnpr::serve_timing=debug` so each serve emits per-phase timing
    /// (upstream fetch vs cache read) into its log. Isolates server-side serve
    /// cost from the client's filesystem/link noise, useful for cold-store perf
    /// questions. Adds logging overhead, so it skews the measured means; enable
    /// only for a diagnostic run, not a baseline.
    #[clap(long)]
    pub serve_timing: bool,
    /// After the timed runs, run every benchmarked install twice more,
    /// untimed, under `strace --follow-forks --summary-only`, starting from
    /// the state a timed run starts from. Each run's per-syscall counts land
    /// in `<target>/SYSCALL_COUNTS.<round>.txt`, so a comparison can gate on
    /// filesystem work that wall time is too noisy to show.
    #[clap(long)]
    pub count_syscalls: bool,
    /// After the timed runs, run every benchmarked install once more,
    /// untimed, under GNU `time -v` (Linux only), starting from the state a
    /// timed run starts from. Each target's peak RSS lands in the benchmark
    /// diagnostics as `peak_rss_bytes`. Record-only: nothing gates on it
    /// yet, the noise profile of peak RSS needs a baseline first.
    #[clap(long)]
    pub measure_memory: bool,
    #[clap(flatten)]
    pub selection: crate::cli_args::BenchmarkSelection,
    #[clap(flatten)]
    pub build: crate::cli_args::BuildOptions,
    #[clap(flatten)]
    pub network: crate::cli_args::NetworkOptions,
}

#[derive(Debug, Args)]
pub struct BenchmarkSelection {
    /// Task to benchmark.
    #[clap(long, short, required_unless_present = "build_only", conflicts_with = "build_only")]
    pub scenario: Option<BenchmarkScenario>,
    /// Override default `package.json` and `pnpm-lock.yaml` by specifying the directory containing them.
    #[clap(long, short = 'D')]
    pub fixture_dir: Option<PathBuf>,
    /// Also benchmark the system-installed pnpm.
    #[clap(long)]
    pub with_pnpm: bool,
    /// Targets to benchmark. Each is `pacquet@<rev>`, `pnpm@<rev>`, or
    /// `pnpr@<rev>` (a pacquet client driven through a pnpr server).
    #[clap(required = true)]
    pub targets: Vec<TargetSpec>,
}

#[derive(Debug, Args)]
pub struct BuildOptions {
    /// Path to the git repository of pacquet.
    #[clap(long, short = 'R', default_value = ".")]
    pub repository: PathBuf,
    /// Path to pnpm's git repository. Only set this if pnpm and pacquet
    /// live in separate clones; defaults to `--repository`, which is
    /// correct for the `pnpm/pnpm` monorepo (where both live together).
    #[clap(long)]
    pub pnpm_repository: Option<PathBuf>,
    /// Build each target without running the benchmark.
    #[clap(long)]
    pub build_only: bool,
    /// Skip cloning + building a target whose output binary is already
    /// present, e.g. restored from a per-commit CI cache. A `pnpr@<rev>`
    /// build also yields the `pacquet` client binary, so a same-revision
    /// `pacquet@<rev>` reuses it rather than recompiling the commit.
    #[clap(long)]
    pub reuse_prebuilt_binaries: bool,
}

#[derive(Debug, Args)]
pub struct NetworkOptions {
    /// Port of the local virtual registry. Ignored when `--registry=npm`.
    #[clap(long, short = 'p', default_value_t = 4873)]
    pub registry_port: u16,
    /// Which registry the benchmarked installs hit.
    #[clap(long, value_enum, default_value_t = RegistryMode::Virtual)]
    pub registry: RegistryMode,
    /// Round-trip latency, in milliseconds, to inject between the pacquet
    /// client and the pnpr server, so `pnpr@<rev>` targets are measured
    /// as the remote service pnpr is in production rather than a loopback
    /// peer. Applied as half the value in each direction. `0` disables
    /// injection; non-pnpr targets are unaffected.
    #[clap(long, default_value_t = 0)]
    pub pnpr_latency_ms: u64,
    /// Round-trip latency, in milliseconds, to inject on the client link
    /// to the registry. Direct `pacquet@<rev>` / `pnpm@<rev>` installs and
    /// pnpr clients' tarball fetches use this link. The pnpr server's own
    /// resolution uses `--pnpr-server-registry-latency-ms` instead, so a
    /// benchmark can model a co-located warm server resolving quickly while
    /// remote clients still fetch tarballs across the slower registry link.
    /// `0` disables injection; ignored with `--registry=npm` (already
    /// remote).
    #[clap(long, default_value_t = 0)]
    pub registry_latency_ms: u64,
    /// Round-trip latency, in milliseconds, to inject between each
    /// `pnpr@<rev>` server and the registry it uses for resolution. Keep
    /// this low (often `0`) when modeling production, where pnpr sits near
    /// its registry/cache backend; otherwise the server resolves too slowly
    /// and the benchmark under-represents the client's cold materialization
    /// batch. Direct installs and pnpr clients' tarball fetches are
    /// unaffected; they use `--registry-latency-ms`.
    #[clap(long, default_value_t = 0)]
    pub pnpr_server_registry_latency_ms: u64,
    /// Download-bandwidth cap, in **megabits per second**, on the link to
    /// the client-facing registry, applied to direct installs and pnpr
    /// clients' tarball fetches, so tarballs take the time they would over
    /// a real connection instead of being free on loopback. Loopback serves
    /// at ~GB/s; the public npm registry measured ~190 Mbit/s (~24 MB/s)
    /// peak on a fast link, and typical home/CI links are 50-200 Mbit/s.
    /// Pairs with `--registry-latency-ms` (latency dominates small
    /// packages, bandwidth dominates large ones). `0` leaves the registry
    /// at loopback speed; ignored with
    /// `--registry=npm` (already remote).
    #[clap(long, default_value_t = 0.0)]
    pub registry_bandwidth_mbps: f64,
    /// Model TCP slow start on the client↔registry link: each
    /// connection ramps from a ~14.6 KB initial window toward
    /// `--registry-bandwidth-mbps`, doubling per round trip, instead
    /// of transmitting at the full cap from its first byte. Small and
    /// mid-size tarballs then take the several round trips they cost
    /// over a real link. Requires both `--registry-latency-ms` and
    /// `--registry-bandwidth-mbps` to be set; no effect otherwise.
    #[clap(long)]
    pub registry_slow_start: bool,
}

/// A benchmark target, a specific revision of pacquet or pnpm to build
/// and measure.
#[derive(Debug, Clone)]
pub struct TargetSpec {
    pub kind: TargetKind,
    pub rev: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    Pacquet,
    Pnpm,
    /// A pacquet client driven through a pnpr resolver server.
    /// Builds both the `pacquet` and `pnpr` binaries from the revision's
    /// monorepo clone, boots a per-target pnpr server with an isolated
    /// store, and points the client at it via `PNPR_SERVER`.
    Pnpr,
}

impl FromStr for TargetSpec {
    type Err = String;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let (prefix, rev) = input
            .split_once('@')
            .ok_or_else(|| {
                format!("target {input:?}: must be `pacquet@<rev>`, `pnpm@<rev>`, or `pnpr@<rev>`")
            })?;
        let kind = match prefix {
            "pacquet" => TargetKind::Pacquet,
            "pnpm" => TargetKind::Pnpm,
            "pnpr" => TargetKind::Pnpr,
            other => {
                return Err(format!(
                    "target {input:?}: unknown kind {other:?} \
                     (expected `pacquet`, `pnpm`, or `pnpr`)",
                ));
            }
        };
        if rev.is_empty() {
            return Err(format!("target {input:?}: <rev> must not be empty"));
        }
        Ok(TargetSpec { kind, rev: rev.to_string() })
    }
}

/// Where the installs fetch packages from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum RegistryMode {
    /// Spawn or attach to a local verdaccio proxy of npmjs.com.
    Verdaccio,
    /// Hit `registry.npmjs.org` directly. No proxy.
    Npm,
    /// Assume an external mock registry on `--registry-port`.
    Virtual,
}

impl RegistryMode {
    /// The npm registry URL, with a trailing `/`, of the local registry at
    /// `origin`. The spawned mock is a pnpr server, which serves npm under
    /// its own path; an external registry serves npm at its root.
    #[must_use]
    pub fn local_registry_url(self, origin: &str) -> String {
        match self {
            RegistryMode::Verdaccio => pnpm_registry_mock::npm_registry_url(origin),
            RegistryMode::Virtual => format!("{}/", origin.trim_end_matches('/')),
            RegistryMode::Npm => panic!("--registry=npm has no local registry"),
        }
    }
}

#[derive(Debug, Args)]
pub struct HyperfineOptions {
    /// Number of warmup runs to perform before the actual measured benchmark.
    #[clap(long, default_value_t = 1)]
    pub warmup: u8,

    /// Minimum number of runs for each command.
    #[clap(long)]
    pub min_runs: Option<u8>,

    /// Maximum number of runs for each command.
    #[clap(long)]
    pub max_runs: Option<u8>,

    /// Exact number of runs for each command.
    #[clap(long)]
    pub runs: Option<u8>,

    /// Print stdout and stderr of the benchmarked program instead of suppressing it
    #[clap(long)]
    show_output: bool,

    /// Ignore non-zero exit codes of the benchmarked program.
    #[clap(long)]
    pub ignore_failure: bool,
}

impl HyperfineOptions {
    pub fn append_to(&self, hyperfine_command: &mut Command) {
        let &HyperfineOptions {
            show_output,
            warmup,
            min_runs,
            max_runs,
            runs,
            ignore_failure,
        } = self;
        hyperfine_command.arg("--warmup").arg(warmup.to_string());
        if let Some(min_runs) = min_runs {
            hyperfine_command.arg("--min-runs").arg(min_runs.to_string());
        }
        if let Some(max_runs) = max_runs {
            hyperfine_command.arg("--max-runs").arg(max_runs.to_string());
        }
        if let Some(runs) = runs {
            hyperfine_command.arg("--runs").arg(runs.to_string());
        }
        if show_output {
            hyperfine_command.arg("--show-output");
        }
        if ignore_failure {
            hyperfine_command.arg("--ignore-failure");
        }
    }
}

#[cfg(test)]
mod tests;
