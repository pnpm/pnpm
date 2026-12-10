//! What an install is allowed to put on disk: the host its constraints
//! are checked against, the set of snapshots it must not materialize,
//! and the engine name its store slots are keyed by.
//!
//! Shared by both install paths. They agree on every step here, the
//! skip set decides what lands in `node_modules`, so the two paths
//! producing it differently would be a correctness bug rather than a
//! stylistic difference. The two places they legitimately differ are
//! parameters: [`SkipSetInputs::seed`] and
//! [`SkipSetInputs::exclude_optional`].

use crate::{
    InstallabilityHost,
    NodeVersionSource,
    SkippedSnapshots,
    add_direct_runtime_skips,
    compute_skipped_snapshots,
    extend_skipped_with_dependency_closure,
    find_root_runtime_node_version,
    install_frozen_lockfile::{
        find_runtime_node_major,
        parse_major_from_version,
    },
};
use pnpm_config::Config;
use pnpm_lockfile::{
    LockfileEntries,
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    ProjectSnapshot,
    SnapshotEntry,
};
use pnpm_package_is_installable::{
    InstallabilityError,
    SupportedArchitectures,
};
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        OnceLock,
    },
};

/// What a project's target Node.js version decides. [`target_node_version`]
/// applies the order for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetNodeUse {
    /// `engines.node` and installability checks: the `nodeVersion` setting,
    /// then the root project's runtime pin, then the host.
    Compatibility,
    /// Global virtual store directory names and the side-effects cache key:
    /// the root project's runtime pin, then the host. `nodeVersion` does not
    /// apply, because dependency build scripts run on the pinned runtime or
    /// the host.
    Execution,
}

/// The Node.js version a project targets for `use_kind`.
#[must_use]
pub fn target_node_version<'a>(
    use_kind: TargetNodeUse,
    config_node_version: Option<&'a str>,
    runtime_pin: Option<&'a str>,
    host_node_version: Option<&'a str>,
) -> Option<&'a str> {
    match use_kind {
        TargetNodeUse::Compatibility => config_node_version.or(runtime_pin).or(host_node_version),
        TargetNodeUse::Execution => runtime_pin.or(host_node_version),
    }
}

/// The major of [`target_node_version`].
#[must_use]
pub fn target_node_major(
    use_kind: TargetNodeUse,
    config_node_version: Option<&str>,
    runtime_pin: Option<&str>,
    host_node_version: Option<&str>,
) -> Option<u32> {
    target_node_version(use_kind, config_node_version, runtime_pin, host_node_version)
        .and_then(parse_major_from_version)
}

/// The engine name an installed lockfile's store slots key on, by
/// [`TargetNodeUse::Execution`]: the lockfile's root runtime pin, else the
/// probed host. See [`crate::SideEffectsCacheKey::engine_name`] for a
/// project that leaves the Node.js major out.
#[must_use]
pub fn lockfile_engine_name(
    config: &Config,
    importers: &HashMap<String, ProjectSnapshot>,
) -> Option<String> {
    crate::SideEffectsCacheKey::from_config(config)
        .engine_name(|| {
            let runtime_pin = find_root_runtime_node_version(importers);
            target_node_major(TargetNodeUse::Execution, None, runtime_pin.as_deref(), None)
                .or_else(pnpm_graph_hasher::detect_node_major)
        })
}

/// The host Node that keys store slots under [`TargetNodeUse::Execution`].
/// `None` unless `node --version` produced the host's version, so a
/// `nodeVersion` setting or a runtime pin pnpm does not download leaves
/// [`resolve_engine_name`] to probe the real host.
#[must_use]
pub fn execution_host_node(host: Option<&InstallabilityHost>) -> Option<HostNode> {
    host.filter(|host| match host.node_source {
        NodeVersionSource::Probed => true,
        NodeVersionSource::Override | NodeVersionSource::Synthetic => false,
    })
    .map(HostNode::from)
}

/// The host Node, reduced to what the phases after the installability
/// check still need.
#[derive(Debug, Clone)]
pub struct HostNode {
    pub version: String,
    /// `false` when detection fell back to the synthetic host. A
    /// synthetic version must not key the store: it would poison both
    /// the side-effects cache and the global-virtual-store hash.
    pub detected: bool,
}

impl From<&InstallabilityHost> for HostNode {
    fn from(host: &InstallabilityHost) -> Self {
        HostNode {
            version: host.node_version.clone(),
            detected: match host.node_source {
                NodeVersionSource::Probed | NodeVersionSource::Override => true,
                NodeVersionSource::Synthetic => false,
            },
        }
    }
}

/// A host detection that is either done or still probing on a spawned
/// task. The frozen install path spawns the detection early and only
/// resolves it once the skip set needs the host, so the `node
/// --version` inside overlaps the store-side warm-cache prefetch
/// instead of serializing before it.
pub enum HostDetection {
    Resolved(Option<InstallabilityHost>),
    Pending {
        task: tokio::task::JoinHandle<Option<InstallabilityHost>>,
        /// `false` when an override replaces the `node --version` probe.
        probes_node: bool,
        /// Carried so a joined-task failure can synthesize the same
        /// fallback host [`detect_installability_host`] would have,
        /// CLI-merged `supportedArchitectures` accept lists included.
        engine_strict: bool,
        supported_architectures: Option<SupportedArchitectures>,
    },
}

impl HostDetection {
    /// Spawn the detection so it runs under whatever the caller does
    /// next. The earlier this is called, the more of the probe's `node`
    /// startup hides, the install entry point spawns one right after
    /// the wanted lockfile parses, when the lockfile carries a
    /// constraint that will need the host.
    #[must_use]
    pub fn spawn(
        engine_strict: bool,
        node_version: Option<String>,
        supported_architectures: Option<SupportedArchitectures>,
    ) -> Self {
        HostDetection::Pending {
            probes_node: node_version.is_none(),
            task: tokio::spawn({
                let supported_architectures = supported_architectures.clone();
                async move {
                    detect_installability_host(
                        true,
                        engine_strict,
                        node_version,
                        supported_architectures.as_ref(),
                    )
                    .await
                }
            }),
            engine_strict,
            supported_architectures,
        }
    }

    /// Wait for the detection. A joined-task failure degrades to the
    /// synthetic fallback host, so the installability checks still run,
    /// the same degradation [`detect_installability_host`] applies
    /// when its own probe task fails.
    pub async fn resolve(self) -> Option<InstallabilityHost> {
        match self {
            HostDetection::Resolved(host) => host,
            HostDetection::Pending {
                task,
                engine_strict,
                supported_architectures,
                ..
            } => task.await.unwrap_or_else(|error| {
                tracing::warn!(
                    target: "pnpm::install",
                    ?error,
                    "host detection task failed; falling back to the synthetic host",
                );
                let mut host = synthetic_installability_host(engine_strict);
                host.supported_architectures = supported_architectures;
                Some(host)
            }),
        }
    }
}

/// The stand-in host used when `node --version` cannot be probed. Its
/// [`NodeVersionSource::Synthetic`] keeps the bogus version out of the store keys
/// (see [`engine_name_from_host`]) while the `os` / `cpu` / `libc`
/// platform checks still run against the real host triple.
fn synthetic_installability_host(engine_strict: bool) -> InstallabilityHost {
    InstallabilityHost {
        node_version: "99999.0.0".to_string(),
        node_source: NodeVersionSource::Synthetic,
        os: pnpm_graph_hasher::host_platform(),
        cpu: pnpm_graph_hasher::host_arch(),
        libc: pnpm_graph_hasher::host_libc(),
        supported_architectures: None,
        engine_strict,
    }
}

/// Detect the host an install's `os` / `cpu` / `libc` / `engines`
/// constraints are checked against.
///
/// Whether detection is `needed` stays with the caller: the two install
/// paths qualify it differently, and getting it wrong is not obvious
/// from here. Passing `false` returns `None`, which is what keeps `node
/// --version` off the critical path of the common unconstrained install,
/// the probe would otherwise serialize against the extraction that
/// dominates a cold install.
pub async fn detect_installability_host(
    needed: bool,
    engine_strict: bool,
    node_version: Option<String>,
    supported_architectures: Option<&SupportedArchitectures>,
) -> Option<InstallabilityHost> {
    if !needed {
        return None;
    }

    let mut host = match node_version {
        // An explicit `nodeVersion` needs no `node --version` probe, so
        // build the host directly off the reactor thread.
        node_version @ Some(_) => InstallabilityHost::detect_with(engine_strict, node_version),
        None => spawn_node_probe(move || InstallabilityHost::detect_with(engine_strict, None))
            .await
            .unwrap_or_else(|_| synthetic_installability_host(engine_strict)),
    };
    // Plant the CLI-merged `supportedArchitectures` (yaml +
    // `--cpu`/`--os`/`--libc`) onto the host so `check_platform`'s
    // `dedupe_current` substitution picks up user-supplied accept lists
    // rather than only the host triple.
    if let Some(supported) = supported_architectures {
        host.supported_architectures = Some(supported.clone());
    }
    Some(host)
}

pub struct SkipSetInputs<'a> {
    pub closure: crate::SkipSetClosure<'a>,
    pub entries: pnpm_lockfile::LockfileEntries<'a>,
    pub requester: &'a str,
    /// Importers the installability pass evaluates against.
    pub importers: &'a HashMap<String, ProjectSnapshot>,
    /// `None` when installability checks are bypassed; see
    /// [`detect_installability_host`].
    pub installability_host: Option<&'a InstallabilityHost>,
    /// Skips carried in from the previous install's
    /// `.modules.yaml.skipped`, so a package already known to be
    /// incompatible is not re-checked and does not re-emit
    /// `pnpm:skipped-optional-dependency`.
    ///
    /// The frozen path seeds this; the fresh path starts empty, because
    /// it has just re-resolved the graph and cannot assume the previous
    /// run's verdicts still apply.
    pub seed: SkippedSnapshots,
    /// Whether to drop every `optional: true` snapshot.
    ///
    /// Both paths mean `--no-optional` by this, but they qualify it
    /// differently: only a *full* install's dependency groups carry that
    /// intent, so the fresh path additionally requires
    /// `is_full_install`. Deciding it in the caller keeps that
    /// distinction visible where the reason for it lives.
    pub exclude_optional: bool,
    pub skip_runtimes: bool,
    /// See [`crate::FrozenPlatformOptions::ignore_local_packages`].
    pub ignore_local_packages: bool,
}

/// Compute the snapshots this install must not materialize: the
/// installability skips, the `--no-optional` exclusions, the
/// `--no-runtime` direct-runtime skips, the reachability closure
/// over all of them, and the local directory skips of `pnpm fetch`.
///
/// The closure runs last and is not optional: every downstream consumer
/// (`CreateVirtualStore`, the hoist pass, the symlink and bin passes)
/// reads the finished set, and a skip that is not closed over leaves
/// dangling links to a package that was never placed.
pub fn compute_skip_set<Reporter: pnpm_reporter::Reporter>(
    inputs: SkipSetInputs<'_>,
) -> Result<SkippedSnapshots, Box<InstallabilityError>> {
    let mut skipped =
        match (inputs.entries.snapshots, inputs.entries.packages, inputs.installability_host) {
            (Some(snapshots), Some(packages), Some(host)) => compute_skipped_snapshots::<Reporter>(
                inputs.importers,
                snapshots,
                packages,
                host,
                inputs.requester,
                inputs.seed,
            )?,
            // Constraint-free lockfile: keep the seed verbatim, so a
            // snapshot recorded as skipped previously survives the
            // constraint having since been removed from the lockfile.
            _ => inputs.seed,
        };

    // The lockfile's `optional` flag is set only when a snapshot is
    // reachable *exclusively* through optional edges, so a dependency
    // that is both optional and required still survives this filter.
    // These land in the transient `optional_excluded` subset: excluded
    // from materialization, but kept out of `.modules.yaml.skipped` so a
    // later install without the flag brings them back.
    if inputs.exclude_optional
        && let Some(snapshots) = inputs.entries.snapshots
    {
        for (key, snapshot) in snapshots {
            if snapshot.optional {
                skipped.add_optional_excluded(key.clone());
            }
        }
    }

    if inputs.skip_runtimes
        && let Some(packages) = inputs.entries.packages
    {
        add_direct_runtime_skips(&mut skipped, inputs.importers, packages);
    }

    extend_skipped_with_dependency_closure(
        &mut skipped,
        inputs.closure.lockfile,
        inputs.closure.root,
        inputs.closure.importer_ids,
        inputs.closure.groups,
    );

    if inputs.ignore_local_packages
        && let LockfileEntries {
            snapshots: Some(snapshots),
            packages: Some(packages),
        } = inputs.entries
    {
        add_local_directory_skips::<Reporter>(&mut skipped, snapshots, packages, inputs.requester);
    }

    Ok(skipped)
}

/// Skip every snapshot with a `directory` resolution, see
/// [`SkippedSnapshots::add_local_directory`].
fn add_local_directory_skips<Reporter: pnpm_reporter::Reporter>(
    skipped: &mut SkippedSnapshots,
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
    packages: &HashMap<PackageKey, PackageMetadata>,
    lockfile_dir: &str,
) {
    let mut keys = snapshots
        .keys()
        .filter(|key| {
            !skipped.contains(key)
                && packages
                    .get(&key.without_peer())
                    .is_some_and(|metadata| {
                        matches!(metadata.resolution, LockfileResolution::Directory(_))
                    })
        })
        .collect::<Vec<_>>();
    keys.sort_by_cached_key(ToString::to_string);
    for key in keys {
        Reporter::emit(&LogEvent::Pnpm(PnpmLog {
            level: LogLevel::Info,
            message: format!("Skipping local dependency {} (file: protocol)", key.without_peer()),
            prefix: lockfile_dir.to_owned(),
        }));
        skipped.add_local_directory(key.clone());
    }
}

/// `host` with its Node.js version set by [`TargetNodeUse::Compatibility`].
/// A configured `nodeVersion` is already the host's version, normalized by
/// [`InstallabilityHost::detect_with`].
#[must_use]
pub fn with_locked_runtime_node(
    host: Option<&InstallabilityHost>,
    config: &Config,
    importers: &HashMap<String, ProjectSnapshot>,
) -> Option<InstallabilityHost> {
    let host = host?.clone();
    let runtime_pin = find_root_runtime_node_version(importers);
    let configured = config.node_version.is_some().then_some(host.node_version.as_str());
    let node_version = target_node_version(
        TargetNodeUse::Compatibility,
        configured,
        runtime_pin.as_deref(),
        Some(&host.node_version),
    )
    .unwrap_or(&host.node_version)
    .to_owned();
    Some(InstallabilityHost { node_version, ..host })
}

/// A `node --version` probe still in flight or skipped at planning time.
/// See [`resolve_engine_name`] for when one is spawned.
///
/// The result is delivered twice when running: [`Self::resolve_for_build`]
/// for the async consumer (the side-effects-cache key in the build phase,
/// awaited after linking), and a shared slot for a synchronous consumer that
/// needs the name from a worker thread before the handle is awaited,
/// the directory-clone cache's lazily built layout (see
/// [`crate::DirCloneCache`]).
pub enum DeferredEngineName {
    Running {
        handle: tokio::sync::oneshot::Receiver<Option<String>>,
        shared: Arc<OnceLock<Option<String>>>,
    },
    /// The upfront `node --version` probe was skipped because planning
    /// hints indicated no snapshot needed it. If materialization discovers
    /// a snapshot that requires a build, [`Self::resolve_for_build`] runs
    /// the probe on demand.
    Skipped,
}

impl DeferredEngineName {
    fn spawn() -> Self {
        /// Fills the slot with `None` when dropped: a synchronous
        /// consumer blocked in [`OnceLock::wait`] would otherwise sleep
        /// forever if the probe panicked, or never ran at all, which
        /// is why the guard is captured by the closure rather than
        /// created inside it: a thread that fails to spawn drops the
        /// closure, and the guard with it.
        struct FillOnDrop(Arc<OnceLock<Option<String>>>);
        impl Drop for FillOnDrop {
            fn drop(&mut self) {
                let _ = self.0.set(None);
            }
        }

        let shared = Arc::new(OnceLock::new());
        let handle = spawn_node_probe({
            let guard = FillOnDrop(Arc::clone(&shared));
            let shared = Arc::clone(&shared);
            move || {
                let name = probe_engine_name();
                let _ = shared.set(name.clone());
                drop(guard);
                name
            }
        });
        DeferredEngineName::Running { handle, shared }
    }

    /// The slot the probe fills on completion. Blocking on it via
    /// [`OnceLock::wait`] must happen off the async reactor.
    #[must_use]
    pub fn shared(&self) -> Option<Arc<OnceLock<Option<String>>>> {
        match self {
            DeferredEngineName::Running { shared, .. } => Some(Arc::clone(shared)),
            DeferredEngineName::Skipped => None,
        }
    }

    /// Settle the engine name for the build phase, running the probe on
    /// demand if it was skipped upfront and materialization discovered a
    /// snapshot that requires a build.
    pub async fn resolve_for_build(
        self,
        ignore_scripts: bool,
        requires_build_by_snapshot: &crate::RequiresBuildBySnapshot,
    ) -> Option<String> {
        match self {
            DeferredEngineName::Running { handle, .. } => handle.await.ok().flatten(),
            DeferredEngineName::Skipped
                if !ignore_scripts
                    && requires_build_by_snapshot
                        .values()
                        .any(|&requires_build| requires_build) =>
            {
                tokio::task::spawn_blocking(probe_engine_name).await.ok().flatten()
            }
            DeferredEngineName::Skipped => None,
        }
    }
}

#[cfg(not(target_family = "wasm"))]
fn spawn_node_probe<Output: Send + 'static>(
    work: impl FnOnce() -> Output + Send + 'static,
) -> tokio::sync::oneshot::Receiver<Output> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let _ = std::thread::Builder::new()
        .name("pnpm-node-probe".to_string())
        .spawn(move || {
            let _ = sender.send(work());
        });
    receiver
}

#[cfg(target_family = "wasm")]
fn spawn_node_probe<Output: Send + 'static>(
    work: impl FnOnce() -> Output + Send + 'static,
) -> tokio::sync::oneshot::Receiver<Output> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    tokio::task::spawn_blocking(move || {
        let _ = sender.send(work());
    });
    receiver
}

/// The host's Node.js engine name for keying global-virtual-store slots and
/// side-effects caches when no `node@runtime:` pin overrides it.
#[must_use]
pub fn probe_engine_name() -> Option<String> {
    pnpm_graph_hasher::detect_node_major()
        .map(|major| pnpm_graph_hasher::engine_name(major, None, None))
}

/// The engine name a detected host implies. `None` for the synthetic
/// fallback host: a bogus `99999.0.0`-derived key must not poison the
/// side-effects cache or the GVS hash.
#[must_use]
pub fn engine_name_from_host(host_node: &HostNode) -> Option<String> {
    if !host_node.detected {
        return None;
    }
    parse_major_from_version(&host_node.version)
        .map(|major| pnpm_graph_hasher::engine_name(major, None, None))
}

/// The engine name the root project's `node@runtime:` pin implies, when one is
/// present. Both engine-resolution paths ([`resolve_engine_name`] and
/// the frozen path's deferred-host branch) apply this one rule, so
/// they can't drift apart on how a pin keys the store.
#[must_use]
pub fn engine_name_from_runtime_pin(
    importers: &HashMap<String, ProjectSnapshot>,
) -> Option<String> {
    find_runtime_node_major(importers)
        .map(|major| pnpm_graph_hasher::engine_name(major, None, None))
}

/// Resolve the engine name that keys the install's store slots and the
/// side-effects-cache prefix, by [`TargetNodeUse::Execution`].
///
/// The root project's `node@runtime:` pin wins outright, so pinned and
/// non-pinned installs on the same host share one store rather than
/// splitting it under whatever `node --version` the shell reports. Then
/// the already-detected host (see [`execution_host_node`]), then a probe.
///
/// The probe comes back as a still-running [`DeferredEngineName`] so it
/// overlaps the virtual-store I/O, except under the global virtual
/// store, whose layout needs the name synchronously, or when
/// `needs_deferred_probe` is `false` (see [`needs_deferred_engine_probe`]).
///
/// A project that sets `sideEffectsCache.key.excludeNodeVersion` gets the
/// host part without the Node.js major, and no probe.
pub async fn resolve_engine_name(
    config: &Config,
    importers: &HashMap<String, ProjectSnapshot>,
    host_node: Option<&HostNode>,
    needs_deferred_probe: bool,
) -> (Option<String>, Option<DeferredEngineName>) {
    if let Some(name) = engine_name_without_node(config) {
        return (Some(name), None);
    }
    let enable_global_virtual_store = config.enable_global_virtual_store;
    if let Some(name) = engine_name_from_runtime_pin(importers) {
        return (Some(name), None);
    }
    match host_node {
        Some(host_node @ HostNode { detected: true, .. }) => {
            (engine_name_from_host(host_node), None)
        }
        Some(HostNode { detected: false, .. }) => (None, None),
        None if enable_global_virtual_store => {
            (tokio::task::spawn_blocking(probe_engine_name).await.ok().flatten(), None)
        }
        None if !needs_deferred_probe => (None, Some(DeferredEngineName::Skipped)),
        None => (None, Some(DeferredEngineName::spawn())),
    }
}

/// The host part of a project that sets
/// `sideEffectsCache.key.excludeNodeVersion`, which needs no Node.js
/// detection. `None` for any other project.
#[must_use]
pub fn engine_name_without_node(config: &Config) -> Option<String> {
    config
        .side_effects_cache_exclude_node_version()
        .then(|| pnpm_graph_hasher::engine_name_without_node(None, None))
}

/// Whether a GVS-off install needs the deferred `node --version` probe.
///
/// The deferred probe feeds `BuildModules` (which keys the side-effects cache
/// for snapshots that require a build) and [`crate::DirCloneCache`] (whose
/// canonical GVS layout hashes the engine into snapshots gated by
/// `allowBuilds`). When `known_requires_build` proves every snapshot in the
/// lockfile has `requires_build == false` and no `DirCloneCache`-eligible
/// snapshot is gated by `allowBuilds`, neither consumer reads the engine name
/// and the `node --version` subprocess can be skipped.
#[must_use]
pub fn needs_deferred_engine_probe(
    config: &Config,
    node_linker: pnpm_config::NodeLinker,
    allow_build_policy: &crate::AllowBuildPolicy,
    snapshots: Option<&HashMap<pnpm_lockfile::PackageKey, pnpm_lockfile::SnapshotEntry>>,
    known_requires_build: Option<&crate::RequiresBuildBySnapshot>,
) -> bool {
    let Some(snapshots) = snapshots else {
        return false;
    };
    if snapshots.is_empty() {
        return false;
    }
    let Some(known) = known_requires_build else {
        return true;
    };
    let dir_clone_eligible = crate::DirCloneCache::eligible(config, node_linker);
    snapshots
        .keys()
        .any(|key| {
            crate::lookup_known_requires_build(Some(known), key).unwrap_or(true)
                || (dir_clone_eligible
                    && allow_build_policy
                        .check(&key.without_peer().to_string())
                        .unwrap_or(false))
        })
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests;
