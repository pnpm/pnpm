#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]
#![expect(clippy::print_stderr, reason = "developer tool, not part of the pnpm binary")]
use command_extra::CommandExtra;

mod cli_args;
mod fixtures;
mod latency_proxy;
mod verify;
mod work_env;
mod workspace_manifest;

use cli_args::{
    RegistryMode,
    TargetKind,
};
use latency_proxy::{
    LatencyProxy,
    LinkProfile,
    mbps_to_bytes_per_sec,
};
use std::{
    net::{
        Ipv4Addr,
        SocketAddr,
    },
    time::Duration,
};

#[tokio::main]
async fn main() {
    let args: cli_args::CliArgs = clap::Parser::parse();

    let repository =
        std::fs::canonicalize(&args.build.repository).expect("get absolute path to repository");
    let pnpm_repository = args.build.pnpm_repository
        .as_ref()
        .map(std::fs::canonicalize)
        .map(|canonical| canonical.expect("get absolute path to pnpm repository"));
    let work_env = prepared_work_env(&args.work_env);
    let registry = RegistryLink::plan(&args);

    if !args.build.build_only {
        seed_scenario_fixture(args.selection.scenario, args.network.registry);
    }

    let verdaccio = benchmark_registry(&args, &registry, &work_env).await;
    let registry_proxy = registry_proxy(&args, &registry);

    verify_prerequisites(
        &args.selection.targets,
        &repository,
        pnpm_repository.as_deref(),
        args.selection.with_pnpm,
        args.network.registry,
        args.count_syscalls,
        // A build-only run never measures, so it needs no `time`.
        args.measure_memory && !args.build.build_only,
    );

    let build_only = args.build.build_only;
    let env = configured_work_env(args, registry, work_env, repository, pnpm_repository);
    if build_only {
        env.build();
    } else {
        env.run();
    }
    drop(registry_proxy);
    drop(verdaccio); // terminate verdaccio if exists
}

async fn benchmark_registry(
    args: &cli_args::CliArgs,
    registry: &RegistryLink,
    work_env: &std::path::Path,
) -> Option<pnpm_registry_mock::MockInstance> {
    if args.build.build_only {
        None
    } else {
        spawn_registry(SpawnRegistry {
            registry_mode: args.network.registry,
            registry: &registry.url,
            work_env,
            spawned_registry_port: registry.spawned_port,
            public_url: registry.proxied.then_some(registry.public_url.as_str()),
        })
        .await
    }
}

fn configured_work_env(
    args: cli_args::CliArgs,
    registry: RegistryLink,
    work_env: std::path::PathBuf,
    repository: std::path::PathBuf,
    pnpm_repository: Option<std::path::PathBuf>,
) -> work_env::WorkEnv {
    let mut options = args;
    options.work_env = work_env;
    options.build.repository = repository;
    options.build.pnpm_repository = pnpm_repository;
    options.network.registry_port = registry.spawned_port;
    work_env::WorkEnv {
        options,
        registry: work_env::RegistryEndpoints {
            client: registry.url,
            cache_populator: registry.cache_populator,
        },
    }
}

fn registry_proxy(args: &cli_args::CliArgs, registry: &RegistryLink) -> Option<LatencyProxy> {
    registry.proxied.then(|| {
        spawn_registry_proxy(
            args.network.registry_port,
            registry.spawned_port,
            LinkProfile {
                one_way: Duration::from_millis(args.network.registry_latency_ms) / 2,
                rate_limit: registry.rate_limit,
                slow_start: args.network.registry_slow_start,
            },
            args.network.registry_latency_ms,
            args.network.registry_bandwidth_mbps,
        )
    })
}

/// Where the clients are pointed, and the mock behind the latency proxy
/// when one fronts it.
struct RegistryLink {
    url: String,
    rate_limit: Option<u64>,
    /// A latency or bandwidth profile puts a proxy in front of the mock.
    proxied: bool,
    spawned_port: u16,
    cache_populator: String,
    public_url: String,
}

impl RegistryLink {
    fn plan(args: &cli_args::CliArgs) -> Self {
        let url = registry_url(args.network.registry, args.network.registry_port);
        let rate_limit = mbps_to_bytes_per_sec(args.network.registry_bandwidth_mbps);
        let proxied = !args.build.build_only
            && matches!(args.network.registry, RegistryMode::Verdaccio)
            && (args.network.registry_latency_ms > 0 || rate_limit.is_some());
        let (spawned_port, cache_populator) =
            upstream_registry(args.network.registry, proxied, args.network.registry_port, &url);
        let public_url = local_origin(args.network.registry_port);
        RegistryLink { url, rate_limit, proxied, spawned_port, cache_populator, public_url }
    }
}

/// What the mock registry needs to come up.
struct SpawnRegistry<'a> {
    registry_mode: RegistryMode,
    registry: &'a str,
    work_env: &'a std::path::Path,
    spawned_registry_port: u16,
    /// Set when a latency proxy fronts the registry, so the mock advertises
    /// the proxy's URL rather than its own.
    public_url: Option<&'a str>,
}

async fn spawn_registry(opts: SpawnRegistry<'_>) -> Option<pnpm_registry_mock::MockInstance> {
    use pipe_trait::Pipe;

    match opts.registry_mode {
        RegistryMode::Verdaccio => {
            verify::ensure_program("just")
                .with_arg("install")
                .pipe_mut(verify::executor("just install"));
            pnpm_registry_mock::MockInstanceOptions {
                client: &reqwest::Client::default(),
                port: opts.spawned_registry_port,
                public_url: opts.public_url,
                stdout: opts.work_env
                    .join("verdaccio.stdout.log")
                    .pipe(Some)
                    .as_deref(),
                stderr: opts.work_env
                    .join("verdaccio.stderr.log")
                    .pipe(Some)
                    .as_deref(),
                max_retries: 10,
                retry_delay: Duration::from_millis(500),
            }
            .spawn_if_necessary()
            .await
        }
        RegistryMode::Virtual => {
            verify::ensure_virtual_registry(opts.registry).await;
            None
        }
        RegistryMode::Npm => None,
    }
}

fn spawn_registry_proxy(
    listen_port: u16,
    upstream_port: u16,
    profile: LinkProfile,
    registry_latency_ms: u64,
    registry_bandwidth_mbps: f64,
) -> LatencyProxy {
    let upstream = SocketAddr::from((Ipv4Addr::LOCALHOST, upstream_port));
    let listen = SocketAddr::from((Ipv4Addr::LOCALHOST, listen_port));
    let proxy = LatencyProxy::spawn_on(listen, upstream, profile).expect("spawn registry proxy");
    let cap = if registry_bandwidth_mbps > 0.0 {
        format!("{registry_bandwidth_mbps} Mbit/s")
    } else {
        "no".to_string()
    };
    eprintln!(
        "Fronting the registry with {registry_latency_ms}ms round-trip latency + {cap} download cap (proxy at {})",
        proxy.addr,
    );
    proxy
}

/// Fail early on a missing repository, revision or program, before any
/// benchmark work starts.
fn verify_prerequisites(
    targets: &[cli_args::TargetSpec],
    repository: &std::path::Path,
    pnpm_repository: Option<&std::path::Path>,
    with_pnpm: bool,
    registry_mode: RegistryMode,
    count_syscalls: bool,
    measure_memory: bool,
) {
    let has_pacquet_target = targets
        .iter()
        .any(|target| target.kind == TargetKind::Pacquet);
    let has_pnpm_target = targets
        .iter()
        .any(|target| target.kind == TargetKind::Pnpm);
    // A pnpr target builds the `pacquet` + `pnpr` binaries from the same
    // monorepo clone a pacquet target uses, so it needs the pacquet repo
    // and cargo just like a pacquet target does.
    let has_pnpr_target = targets
        .iter()
        .any(|target| target.kind == TargetKind::Pnpr);
    let needs_pacquet_repo = has_pacquet_target || has_pnpr_target;
    if needs_pacquet_repo {
        verify::ensure_pacquet_git_repo(repository);
    }
    if has_pnpm_target {
        verify::ensure_pnpm_git_repo(pnpm_repository.unwrap_or(repository));
    }
    verify::validate_revision_list(targets.iter().map(|target| target.rev.as_str()));
    verify::ensure_program("bash");
    verify::ensure_program("git");
    verify::ensure_program("hyperfine");
    if count_syscalls {
        verify::ensure_program("strace");
    }
    // The benchmarks run on Linux, where GNU time lives; on other platforms
    // `--measure-memory` records nothing rather than failing.
    if measure_memory && cfg!(target_os = "linux") {
        verify::gnu_time();
    }
    if needs_pacquet_repo {
        verify::ensure_program("cargo");
    }
    // `pnpm` is needed by pnpm targets (build script invokes `pnpm install`
    // and `pnpm run compile`), by `--with-pnpm` (the system pnpm bench
    // target), and by the proxy-cache populator that runs whenever the
    // registry is verdaccio or virtual (its `install.bash` shells out to
    // `pnpm install` to warm the cache).
    let needs_pnpm = has_pnpm_target
        || with_pnpm
        || matches!(registry_mode, RegistryMode::Verdaccio | RegistryMode::Virtual);
    if needs_pnpm {
        verify::ensure_program("pnpm");
    }
    if has_pnpm_target {
        verify::ensure_program("node");
    }
}

/// A scenario with its own fixture packages seeds them into the shared mock
/// registry's storage before it comes up. A revision's own mock gets them
/// published through it once it is up instead.
fn seed_scenario_fixture(
    scenario: Option<cli_args::BenchmarkScenario>,
    registry_mode: RegistryMode,
) {
    let Some(scenario) = scenario else { return };
    let seeds_packages =
        scenario.uses_peer_heavy_fixture() || scenario.uses_workspace_heavy_fixture();
    if !seeds_packages {
        return;
    }
    assert!(
        matches!(registry_mode, RegistryMode::Verdaccio),
        "the generated-fixture benchmarks require --registry=verdaccio",
    );
    // Seed the fixtures first, so the scenario's packages go into the
    // database the shared mock serves.
    pnpm_registry_mock::seed_runtime_storage()
        .unwrap_or_else(|err| panic!("seed registry-mock fixtures into runtime storage: {err}"));
    if scenario.uses_peer_heavy_fixture() {
        work_env::seed_peer_heavy_registry(pnpm_registry_mock::runtime_metadata_path());
    }
    if scenario.uses_workspace_heavy_fixture() {
        work_env::seed_workspace_heavy_registry(pnpm_registry_mock::runtime_metadata_path());
    }
}

fn prepared_work_env(work_env: &std::path::Path) -> std::path::PathBuf {
    if !work_env.exists() {
        std::fs::create_dir_all(work_env).expect("create work env");
    }
    std::fs::canonicalize(work_env).expect("get absolute path to work env")
}

/// Where clients are pointed: the local mock (or the proxy in front of it),
/// or the public npm registry.
fn registry_url(registry_mode: RegistryMode, registry_port: u16) -> String {
    match registry_mode {
        RegistryMode::Verdaccio | RegistryMode::Virtual => {
            registry_mode.local_registry_url(&local_origin(registry_port))
        }
        RegistryMode::Npm => "https://registry.npmjs.org/".to_string(),
    }
}

/// Where the mock registry itself listens, and the URL the cache populator
/// talks to.
///
/// Behind a proxy the mock takes a port of its own and the proxy takes the
/// one clients are pointed at; the populator then talks to the mock
/// directly, since warming the cache through the delay is pure wait.
fn upstream_registry(
    registry_mode: RegistryMode,
    proxy_spawned_registry: bool,
    registry_port: u16,
    registry: &str,
) -> (u16, String) {
    if !proxy_spawned_registry {
        return (registry_port, registry.to_string());
    }
    let port = pnpm_registry_mock::pick_unused_port()
        .expect("pick an unused port for the registry upstream");
    (port, registry_mode.local_registry_url(&local_origin(port)))
}

/// The origin, without a trailing `/`, of a local server on `port`.
fn local_origin(port: u16) -> String {
    format!("http://localhost:{port}")
}
