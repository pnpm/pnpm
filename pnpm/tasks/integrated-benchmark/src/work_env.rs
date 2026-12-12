#![allow(clippy::disallowed_methods, reason = "a development tool runs its own commands")]
pub(crate) use peer_heavy::seed_peer_heavy_registry;
pub(crate) use workspace_heavy::seed_workspace_heavy_registry;

use command_extra::CommandExtra;

mod scripts;
use scripts::{
    build_cleanup_command,
    create_install_script,
    may_create_lockfile,
    remove_dir_all_with_retry,
    sync_bench_repo,
    wipe_bench_dir,
};

mod fixtures;
mod peer_heavy;
mod workspace_heavy;

use fixtures::{
    create_generated_projects,
    create_npmrc,
    create_package_json,
    create_pnpm_workspace,
    save_pristine_copies,
};

mod cargo_workspace;
mod injected_workspace;
mod linked_workspace;
mod unlocked_deps;

mod registries_home;
mod revision_auth;
mod revision_mock;
mod server_config;
use server_config::{
    PnprResolverServer,
    PnprServer,
    PnprServerPaths,
    RevisionMockRegistry,
    append_pnpr_auth_to_npmrc,
    cold_revision_mock_command,
    distinct_public_route_registries,
    mint_pnpr_token,
    pnpr_cache_dir,
    serves_npm_under_base_path,
    wait_for_pnpr_ready,
    write_pnpr_benchmark_config,
};

mod measurements;
use measurements::{
    BenchmarkCommand,
    BenchmarkDiagnostics,
    BenchmarkTargetDiagnostics,
    check_peer_heavy_speedup,
    collect_pnpr_direct_ratios,
    non_trivial_cold_batch,
    read_benchmark_diagnostics,
    read_benchmark_report,
    read_phase_events,
    render_diagnostics_markdown,
    requires_fresh_pnpr_cold_batch_metrics,
    summarize_phase_events,
    write_benchmark_report,
};

mod diagnostics;

mod memory;

mod mock_home;
mod pnpr_restart;
use pnpr_restart::PnprRestartListener;
mod servers;

mod build;

use crate::{
    cli_args::{
        BenchmarkScenario,
        RegistryMode,
        TargetKind,
        TargetSpec,
    },
    verify::executor,
};
use os_display::Quotable;
use pipe_trait::Pipe;
use std::{
    collections::HashMap,
    fmt,
    fs::{
        self,
    },
    path::{
        Path,
        PathBuf,
    },
    process::Command,
};

const BENCHMARK_OUTPUT_LOG: &str = "BENCHMARK_OUTPUT.ndjson";
const PREWARM_SCRIPT: &str = "prewarm.bash";
// `pacquet::install::phase` is the target revisions built before the rename
// emit. Keep both so a comparison can read phase events from either revision.
const PHASE_TRACE_TARGETS: [&str; 2] = ["pnpm::install::phase", "pacquet::install::phase"];
const BENCHMARK_REPORT_JSON: &str = "BENCHMARK_REPORT.json";
const HYPERFINE_EXPORT_JSON: &str = "HYPERFINE_EXPORT.json";
const BENCHMARK_DIAGNOSTICS_JSON: &str = "BENCHMARK_DIAGNOSTICS.json";
const BENCHMARK_DIAGNOSTICS_MD: &str = "BENCHMARK_DIAGNOSTICS.md";
// Two traced runs per target let the comparison tell a count that moved
// between revisions from one that moves between identical runs.
const SYSCALL_COUNT_ROUNDS: usize = 2;
const PNPR_DIRECT_RATIO_MAX: f64 = 1.05;
// Absolute slack for the pnpr-vs-direct gate: the repeat-install
// scenarios finish in tens of milliseconds, where run-to-run noise
// alone can exceed 5% of the mean. A pnpr arm within this many seconds
// of the direct arm passes regardless of the ratio.
const PNPR_DIRECT_ABS_SLACK_SECONDS: f64 = 0.015;
// A pacquet peer-resolution blowup lands *below* 1x on this DAG, so the floor
// only has to clear measurement noise, not encode how far ahead pacquet is.
// The TypeScript resolver's own hot-cache cost moves independently (offline
// resolution of this fixture dropped from ~34s to ~3s in pnpm/pnpm#13504) and
// a floor tracking that headroom would fail on every TypeScript perf win.
// Compared on each target's fastest run: see `benchmark_target_min`.
const PACQUET_PNPM_SPEEDUP_MIN: f64 = 1.25;
const PNPR_SERVER_REGISTRY_ENV: &str = "PACQUET_BENCHMARK_PNPR_SERVER_REGISTRY";
const PNPR_TARBALL_REWRITE_FROM_ENV: &str = "PACQUET_BENCHMARK_PNPR_TARBALL_REWRITE_FROM";
const PNPR_BENCHMARK_USERNAME: &str = "pnpr-benchmark";
const PNPR_BENCHMARK_PASSWORD: &str = "password123";
const PNPR_BENCHMARK_HTPASSWD: &str =
    "pnpr-benchmark:$2y$04$MpoezfOJSlhn9S4iiOJihue1IMZTZfYclKbajdz.Dt2pvAoBLNAay\n";
const PEER_HEAVY_DEPTH: usize = 5;
const PEER_HEAVY_WIDTH: usize = 80;
const PEER_HEAVY_PROVIDER: &str = "@pnpmtest/peer-benchmark-provider";
const PEER_HEAVY_VERSION: &str = "1.0.0";
// 7 x 32 projects with a shared peer provider, so the generated workspace
// holds 225 importers joined by 6,369 `workspace:*` edges. Sized to keep
// fixture generation instant while leaving a walk that re-traverses shared
// subgraphs per importer ~100x more edges to visit than one that does not.
const LINKED_WORKSPACE_DEPTH: usize = 7;
const LINKED_WORKSPACE_WIDTH: usize = 32;
const LINKED_WORKSPACE_VERSION: &str = "1.0.0";
const PNPM_BUNDLE_PATHS: [&str; 4] = [
    "pnpm11/pnpm/dist/pnpm.mjs",
    "pnpm11/pnpm/dist/pnpm.cjs",
    "pnpm/dist/pnpm.mjs",
    "pnpm/dist/pnpm.cjs",
];

#[derive(Debug)]
pub struct WorkEnv {
    pub options: crate::cli_args::CliArgs,
    pub registry: RegistryEndpoints,
}

#[derive(Debug)]
pub struct RegistryEndpoints {
    pub client: String,
    pub cache_populator: String,
}

#[derive(Debug, Clone, Copy)]
enum BenchId<'a> {
    PacquetRevision(&'a str),
    PnpmRevision(&'a str),
    PnprRevision(&'a str),
    Static(&'a str),
}

impl<'a> From<&'a TargetSpec> for BenchId<'a> {
    fn from(spec: &'a TargetSpec) -> Self {
        match spec.kind {
            TargetKind::Pacquet => BenchId::PacquetRevision(&spec.rev),
            TargetKind::Pnpm => BenchId::PnpmRevision(&spec.rev),
            TargetKind::Pnpr => BenchId::PnprRevision(&spec.rev),
        }
    }
}

/// Static bench id of the proxy-cache populator, the one id that warms
/// the registry's on-disk cache rather than being benchmarked.
const INIT_PROXY_CACHE_ID: &str = ".init-proxy-cache";

impl BenchId<'_> {
    /// Whether this bench id drives the client through a pnpr server.
    fn is_pnpr(self) -> bool {
        matches!(self, BenchId::PnprRevision(_))
    }

    /// Whether this bench id runs the Rust pacquet client, either
    /// directly or through a pnpr server.
    fn is_pacquet_like(self) -> bool {
        matches!(self, BenchId::PacquetRevision(_) | BenchId::PnprRevision(_))
    }

    /// Whether this is the proxy-cache populator (untimed setup that
    /// warms the registry cache), which always uses the real registry.
    fn is_proxy_cache_populator(self) -> bool {
        matches!(self, BenchId::Static(name) if name == INIT_PROXY_CACHE_ID)
    }

    /// The revision this bench id targets, for the revision-keyed kinds
    /// (`pacquet@<rev>` / `pnpr@<rev>`). `None` for static ids and pnpm
    /// targets, which never route to a per-revision mock.
    fn revision(&self) -> Option<&str> {
        match *self {
            BenchId::PacquetRevision(rev) | BenchId::PnprRevision(rev) => Some(rev),
            BenchId::PnpmRevision(_) | BenchId::Static(_) => None,
        }
    }
}

impl fmt::Display for BenchId<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BenchId::PacquetRevision(revision) => write!(f, "pacquet@{revision}"),
            BenchId::PnpmRevision(revision) => write!(f, "pnpm@{revision}"),
            BenchId::PnprRevision(revision) => write!(f, "pnpr@{revision}"),
            BenchId::Static(name) => write!(f, "{name}"),
        }
    }
}

impl WorkEnv {
    const INIT_PROXY_CACHE: BenchId<'static> = BenchId::Static(INIT_PROXY_CACHE_ID);
    const SYSTEM_PNPM: BenchId<'static> = BenchId::Static("pnpm");

    fn root(&self) -> &'_ Path {
        &self.options.work_env
    }

    fn target_ids(&self) -> impl Iterator<Item = BenchId<'_>> + '_ {
        self.options.selection.targets.iter().map(BenchId::from)
    }

    /// Every bench dir the run will touch; every target plus, when
    /// requested, the system-pnpm sibling.
    fn benchmarked_ids(&self) -> impl Iterator<Item = BenchId<'_>> + '_ {
        self.target_ids()
            .chain(self.options.selection.with_pnpm.then_some(WorkEnv::SYSTEM_PNPM))
    }

    fn repository(&self) -> &'_ Path {
        &self.options.build.repository
    }

    /// Repository to fetch pnpm revisions from. Falls back to the
    /// pacquet repo when the caller didn't override it, useful when
    /// the same monorepo checkout contains both code bases.
    fn pnpm_repository(&self) -> &'_ Path {
        self.options.build.pnpm_repository.as_deref().unwrap_or_else(|| self.repository())
    }

    fn bench_dir(&self, id: BenchId) -> PathBuf {
        self.root().join(id.to_string())
    }

    fn script_path(&self, id: BenchId) -> PathBuf {
        self.bench_dir(id).join("install.bash")
    }

    /// Path of one traced run's `strace --summary-only` table.
    fn syscall_counts_path(&self, id: BenchId, round: usize) -> PathBuf {
        self.bench_dir(id)
            .join(format!("SYSCALL_COUNTS.{round}.txt"))
    }

    /// Path of the untimed online priming script, written only for
    /// scenarios with [`crate::cli_args::BenchmarkScenario::prewarm_install_args`].
    fn prewarm_script_path(&self, id: BenchId) -> PathBuf {
        self.bench_dir(id).join(PREWARM_SCRIPT)
    }

    fn bash_command(&self, id: BenchId) -> String {
        // Hyperfine splits the command into words the way a shell does, so
        // the script path needs to survive that.
        format!("bash {}", self.script_path(id).maybe_quote())
    }

    /// Shell command (with arguments) that runs the install for `id`,
    /// embedded into the per-target `install.bash` script. The result
    /// is intentionally `String` because pnpm targets prefix `node` in
    /// front of a runtime-resolved bundle path.
    ///
    /// The script `cd`s into the bench dir before exec-ing this, so
    /// every path here is relative to the bench dir, that lets the
    /// pnpm-target branch defer `pnpm.mjs` vs `pnpm.cjs` resolution
    /// to script runtime (after `build()` has produced the bundle),
    /// and also avoids embedding absolute paths that might contain
    /// shell metacharacters from a user-supplied `--work-env`.
    fn install_command(id: BenchId) -> String {
        match id {
            // A pnpr target runs the same pacquet client binary; the
            // pnpr server it talks to is started separately at benchmark
            // time and reached via the `PNPM_CONFIG_PNPR_SERVER` env var
            // that `install.bash` sources from `.pnpr-env`.
            BenchId::PacquetRevision(_) | BenchId::PnprRevision(_) => {
                // Revisions disagree on the client bin name (`pnpm` on
                // current checkouts, `pacquet` on older ones); resolve
                // whichever this revision's build produced at script
                // runtime, the same way the pnpm branch below resolves
                // its bundle path.
                let candidates =
                    ["./pacquet/target/release/pnpm", "./pacquet/target/release/pacquet"].join(" ");
                format!(
                    r#""$(for f in {candidates}; do if [ -f "$f" ]; then echo "$f"; break; fi; done)""#,
                )
            }
            BenchId::PnpmRevision(_) => {
                // Take the first bundle that exists: `pnpm.mjs` over
                // `pnpm.cjs`, and the `pnpm11/` layout (where the
                // TypeScript CLI lives) over the pre-move root layout
                // (still produced by revisions that predate the move,
                // e.g. a `pnpm@v10` target).
                let candidates = PNPM_BUNDLE_PATHS
                    .map(|path| format!("./pnpm-source/{path}"))
                    .join(" ");
                format!(
                    r#"node "$(for f in {candidates}; do if [ -f "$f" ]; then echo "$f"; break; fi; done)""#,
                )
            }
            BenchId::Static(_) => "pnpm".to_string(),
        }
    }

    fn init(&self, direct_registry: &str, revision_mocks: &HashMap<String, RevisionMockRegistry>) {
        let scenario =
            self.options.selection.scenario.expect("scenario set when init() is reached");
        eprintln!("Initializing...");
        // The proxy-cache populator only runs against a local
        // verdaccio/virtual registry to warm its on-disk cache. With
        // `--registry=npm`, no proxy exists. A generated fixture needs no
        // population pass either: the peer-heavy one is already seeded into
        // hosted storage, and the linked-workspace one names no registry
        // package at all.
        let populate_proxy_cache = matches!(
            self.options.network.registry,
            RegistryMode::Verdaccio | RegistryMode::Virtual,
        ) && !scenario.uses_generated_fixture();
        let id_list = self
            .target_ids()
            .chain(populate_proxy_cache.then_some(WorkEnv::INIT_PROXY_CACHE))
            .chain(self.options.selection.with_pnpm.then_some(WorkEnv::SYSTEM_PNPM));
        for id in id_list {
            eprintln!("ID: {id}");
            let dir = self.bench_dir(id);
            let registry = self.registry_for(id, direct_registry, revision_mocks);
            fs::create_dir_all(&dir).expect("create directory for the revision");
            create_package_json(&dir, self.options.selection.fixture_dir.as_deref(), scenario);
            create_generated_projects(&dir, scenario);
            self.write_registry_config(&dir, registry);
            create_install_script(&dir, scenario, &WorkEnv::install_command(id), id);
            may_create_lockfile(&dir, scenario, self.options.selection.fixture_dir.as_deref());
            save_pristine_copies(&dir);
        }

        if populate_proxy_cache {
            eprintln!("Populating proxy registry cache...");
            Command::new("bash")
                .with_arg(self.script_path(WorkEnv::INIT_PROXY_CACHE))
                .pipe_mut(executor("install.bash"));
        }
    }

    /// Write the `pnpm-workspace.yaml` and `.npmrc` that point a bench dir at
    /// `registry`.
    fn write_registry_config(&self, dir: &Path, registry: &str) {
        let scenario = self.options.selection.scenario.expect("scenario set before writing config");
        create_pnpm_workspace(
            dir,
            self.options.selection.fixture_dir.as_deref(),
            registry.to_owned(),
            scenario,
        );
        create_npmrc(dir, registry, scenario);
    }

    fn benchmark(
        &self,
        pnpr_server_registry: &str,
        revision_mocks: HashMap<String, RevisionMockRegistry>,
    ) {
        let scenario =
            self.options.selection.scenario.expect("scenario set when benchmark() is reached");

        // The hot-cache scenario's per-iteration `--prepare` intentionally
        // preserves `store-dir` / `cache-dir` so subsequent iterations can
        // reuse them, which means whatever a previous run / scenario /
        // partial invocation left behind would otherwise carry into the
        // warmup, and the warmup wouldn't actually be what primes them.
        // Wiping once upfront makes the warmup the priming run no matter
        // what state the work-env was in. For cold-cache scenarios this is
        // redundant with the per-iteration wipe but harmless (Copilot
        // review on <https://github.com/pnpm/pacquet/pull/296>).
        // `pnpr-storage` is the per-target pnpr server's
        // store + cache (only present for `pnpr@<rev>` targets), wiping it
        // upfront makes the hyperfine warmup the run that primes the server,
        // so timed runs measure a warm long-running server even while the
        // client is cold. Only `ColdPnprCache::Resolution` empties the
        // server's cache per iteration, by restarting it. `cold-mock-storage`
        // (only the cold-pnpr scenario) is wiped before the mock starts; timed
        // iterations clear only its cache so its database stays open.
        for dir in self
            .benchmarked_ids()
            .map(|id| self.bench_dir(id))
        {
            wipe_bench_dir(&dir);
        }

        // Done after `build()` produced the
        // per-revision binaries and after `init()` warmed the shared storage
        // they serve from.
        let _revision_mocks = self.start_revision_mocks(revision_mocks);

        // Spawned before the GVS pre-warm below so a pnpr target
        // would have its server up if a scenario ever combines the two.
        let mut pnpr_servers = self.start_pnpr_servers(pnpr_server_registry);

        if scenario.enables_gvs() || scenario.prewarms_node_modules() {
            self.prewarm_install_state();
        }

        // hyperfine runs `--prepare` before *each* timed invocation, so
        // cleanup must cover every bench dir we're about to measure.
        let cleanup = scenario.cleanup();
        let cleanup_command =
            build_cleanup_command(&cleanup, self.benchmarked_ids(), |id| self.bench_dir(id));

        if scenario.prewarm_install_args().is_some() {
            self.prewarm_caches(&cleanup_command);
        }

        self.run_timed_iterations(scenario, &cleanup_command, &mut pnpr_servers);
        if scenario.uses_peer_heavy_fixture() {
            self.install_for_lockfile_comparison(&cleanup_command);
        }
        self.write_benchmark_diagnostics();
        if self.options.measure_memory {
            self.run_peak_rss_measurement(scenario, &cleanup_command, &mut pnpr_servers);
        }
        // After the diagnostics are written: the traced runs append their
        // events to `BENCHMARK_OUTPUT.ndjson` like the timed runs, and only
        // the timed runs' events may reach the diagnostics.
        if self.options.count_syscalls {
            self.count_syscalls(
                &cleanup_command,
                pnpr_restart::resolution_cold_servers(scenario, &mut pnpr_servers),
            );
        }
        // The untimed passes' cleanup removed the lockfiles the parity check
        // reads, so write them again.
        let ran_untimed_pass = self.options.measure_memory || self.options.count_syscalls;
        if ran_untimed_pass && scenario.uses_peer_heavy_fixture() {
            self.install_for_lockfile_comparison(&cleanup_command);
        }
    }

    /// Run hyperfine, restarting the pnpr servers before every iteration when
    /// the scenario empties their resolution cache.
    fn run_timed_iterations(
        &self,
        scenario: BenchmarkScenario,
        cleanup_command: &str,
        pnpr_servers: &mut [PnprResolverServer],
    ) {
        let cold_servers = pnpr_restart::resolution_cold_servers(scenario, pnpr_servers);
        if cold_servers.is_empty() {
            self.run_hyperfine(&[cleanup_command.to_string()]);
        } else {
            self.run_hyperfine_restarting_pnpr_servers(cleanup_command, cold_servers);
        }
    }

    /// Run hyperfine with each `pnpr@<rev>` command's own server restarted with
    /// an empty cache before every iteration of that command. `servers` holds
    /// one entry per pnpr target, in [`Self::benchmarked_ids`] order.
    fn run_hyperfine_restarting_pnpr_servers(
        &self,
        cleanup_command: &str,
        servers: &mut [PnprResolverServer],
    ) {
        let listener = PnprRestartListener::bind();
        let mut pnpr_targets = 0;
        let prepare_commands: Vec<String> = self
            .benchmarked_ids()
            .map(|id| {
                if !id.is_pnpr() {
                    return cleanup_command.to_string();
                }
                let restart = listener.prepare_command(pnpr_targets);
                pnpr_targets += 1;
                format!("{restart} && {cleanup_command}")
            })
            .collect();
        listener.serve_during(
            |server| {
                let Some(resolver) = servers.get_mut(server) else { return false };
                self.restart_pnpr_server_with_empty_cache(resolver);
                true
            },
            || self.run_hyperfine(&prepare_commands),
        );
    }

    /// `prepare_commands` holds either one step for every command or one step
    /// per command, in [`Self::benchmarked_ids`] order.
    fn run_hyperfine(&self, prepare_commands: &[String]) {
        let mut command = Command::new("hyperfine").with_current_dir(self.root());
        for prepare in prepare_commands {
            command = command.with_arg("--prepare").with_arg(prepare);
        }

        self.options.hyperfine_options.append_to(&mut command);
        command = command.with_arg("--metrics").with_arg("time");

        for id in self.benchmarked_ids() {
            command = command
                .with_arg("--command-name")
                .with_arg(id.to_string())
                .with_arg(self.bash_command(id));
        }

        let export_path = self.root().join(HYPERFINE_EXPORT_JSON);
        command = command
            .with_arg("--export-json")
            .with_arg(&export_path)
            .with_arg("--export-markdown")
            .with_arg(self.root().join("BENCHMARK_REPORT.md"));

        executor("hyperfine")(&mut command);
        write_benchmark_report(&export_path, &self.root().join(BENCHMARK_REPORT_JSON));
    }

    /// Trace every benchmarked install from the state a timed run starts
    /// from. Each round traces every target once, so drift across rounds
    /// reaches both revisions alike. A `pnpr@*` target's server was started
    /// before the trace, so its counts cover the client only.
    /// `cold_servers` holds the pnpr servers to restart with an empty cache
    /// before their target's trace, as in [`Self::run_timed_iterations`].
    fn count_syscalls(&self, cleanup_command: &str, cold_servers: &mut [PnprResolverServer]) {
        for round in 0..SYSCALL_COUNT_ROUNDS {
            let mut cold_servers = cold_servers.iter_mut();
            for id in self.benchmarked_ids() {
                if id.is_pnpr()
                    && let Some(server) = cold_servers.next()
                {
                    self.restart_pnpr_server_with_empty_cache(server);
                }
                Command::new("bash")
                    .with_current_dir(self.root())
                    .with_arg("-c")
                    .with_arg(cleanup_command)
                    .pipe_mut(executor("syscall count cleanup"));
                eprintln!("Counting syscalls for {id}, round {round}...");
                Command::new("strace")
                    .with_current_dir(self.root())
                    .with_arg("--follow-forks")
                    .with_arg("--summary-only")
                    .with_arg("--output")
                    .with_arg(self.syscall_counts_path(id, round))
                    .with_arg("bash")
                    .with_arg(self.script_path(id))
                    .pipe_mut(executor("strace install"));
            }
        }
    }

    /// Prime the install state for the scenarios whose contract is "GVS
    /// already populated" / "`node_modules` already up to date": hyperfine's
    /// `--warmup` would otherwise time-from-empty for the first run, since
    /// the pre-benchmark wipe just emptied `store-dir` and `node_modules`.
    fn prewarm_install_state(&self) {
        for id in self.benchmarked_ids() {
            eprintln!("Pre-warming the install state for {id}...");
            Command::new("bash")
                .with_arg(self.script_path(id))
                .pipe_mut(executor("install.bash"));
        }
    }

    /// Offline scenarios can't let hyperfine's warmup prime the caches (the
    /// measured `--offline` command fails against the mirror the
    /// pre-benchmark wipe just emptied) so the online priming script runs
    /// once per target first.
    ///
    /// The per-iteration cleanup runs before the priming too: a reused
    /// work-env can carry a lockfile or `node_modules` from a previous
    /// scenario, and either would let the priming install skip the full
    /// resolution that populates the metadata mirror (a locked install
    /// fetches tarballs, not packuments; an up-to-date `node_modules`
    /// short-circuits the install outright).
    fn prewarm_caches(&self, cleanup_command: &str) {
        let scenario =
            self.options.selection.scenario.expect("scenario set when prewarm_caches() is reached");
        Command::new("bash")
            .with_current_dir(self.root())
            .with_arg("-c")
            .with_arg(cleanup_command)
            .pipe_mut(executor("prewarm cleanup"));
        for id in self.benchmarked_ids() {
            if scenario.uses_cargo_workspace_fixture() {
                cargo_workspace::seed_store(&self.bench_dir(id));
            }
            eprintln!("Pre-warming caches for {id}...");
            Command::new("bash")
                .with_arg(self.prewarm_script_path(id))
                .pipe_mut(executor(PREWARM_SCRIPT));
            if scenario.uses_cargo_workspace_fixture() {
                cargo_workspace::verify_materialized_crates(&self.bench_dir(id));
            }
        }
    }

    /// Re-run every target's install from a clean state so the lockfiles they
    /// write can be compared.
    fn install_for_lockfile_comparison(&self, cleanup_command: &str) {
        eprintln!("Verifying peer-heavy lockfile parity...");
        Command::new("bash")
            .with_current_dir(self.root())
            .with_arg("-c")
            .with_arg(cleanup_command)
            .pipe_mut(executor("lockfile comparison cleanup"));
        for id in self.target_ids() {
            Command::new("bash")
                .with_arg(self.script_path(id))
                .pipe_mut(executor("lockfile comparison install"));
        }
    }
}
impl WorkEnv {
    pub fn run(&self) {
        let registry_proxy = self.start_client_registry_proxy();
        let client_registry = match &registry_proxy {
            Some(proxy) => self.proxied_registry_url(proxy),
            None => self.registry.client.clone(),
        };
        let pnpr_server_registry_proxy = self.start_pnpr_server_registry_proxy();
        let pnpr_server_registry = match &pnpr_server_registry_proxy {
            Some(proxy) => self.proxied_registry_url(proxy),
            None => self.registry.cache_populator.clone(),
        };

        let revision_mocks = self.plan_revision_mocks();
        self.init(&client_registry, &revision_mocks);
        self.build();
        self.benchmark(&pnpr_server_registry, revision_mocks);
        drop(pnpr_server_registry_proxy);
        drop(registry_proxy);
        self.verify_pnpr_targets_were_routed();
        self.verify_benchmark_diagnostics();
    }
}

#[cfg(test)]
mod tests;
