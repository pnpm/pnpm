use super::{
    ServerMetrics,
    StripedLocks,
    package_responses::processing::PackumentProcessing,
    publishing::retry::ReplayStorage,
    rate_limit::LoginRateLimiter,
    registry_graph::{
        RoutingSnapshot,
        UpstreamGuardContext,
        build_snapshot,
    },
    singleflight::Singleflight,
    workers::Workers,
};
use pnpr_auth::AuthState;
use pnpr_config::{
    Config,
    GraphSource,
    RoutingConfig,
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_route::RouteContext;
use pnpr_storage::Storage;
use std::sync::{
    Arc,
    RwLock,
};

const MAX_CONCURRENT_ARCHIVE_CHECKS: usize = 4;

#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "server inner state groups core subsystems"
    )
)]
pub(crate) struct AppInner {
    pub(super) storage: Storage,
    /// The server configuration. Its `routing` holds only
    /// `routes.allowedPrivateNetworks`: the registry graph lives in
    /// [`Self::routing`].
    pub(crate) config: Config,
    /// The registry graph requests route by. Read it through
    /// [`super::AppState::routing`].
    pub(super) routing: RwLock<Arc<RoutingSnapshot>>,
    /// How many snapshots [`Self::routing`] has replaced. See
    /// [`RoutingSnapshot::epoch`].
    pub(super) routing_epochs: std::sync::atomic::AtomicU64,
    pub(super) upstream_guard_context: UpstreamGuardContext,
    /// The resolver state every routing snapshot's engine shares. Built on the
    /// first resolve, so servers that never receive one pay nothing.
    pub(super) resolver_shared: std::sync::OnceLock<crate::resolver::ResolverShared>,
    /// Local OSV index, loaded before the server accepts requests when
    /// `osv.enabled` is set and a mounted surface consults it.
    pub(super) osv_index: Option<Arc<pnpr_osv::OsvIndex>>,
    pub(super) builds: BuildServices,
    pub(super) proxy: ProxyState,
    pub(super) packuments: PackumentProcessing,
    /// Checks of published crates and Python distributions, each of which
    /// decompresses a whole archive.
    pub(super) archive_checks: Workers,
    pub(super) parsed_documents: Arc<super::documents::ParsedDocuments>,
    pub(super) locks: MutationLocks,
    pub(super) identity: IdentityServices,
    pub(crate) metrics: Arc<ServerMetrics>,
    pub(super) shutting_down: std::sync::atomic::AtomicBool,
}

type PackumentSingleflight = Singleflight<
    (String, CanonicalPackageName, super::upstream_packuments::PackumentFlightKind),
    Result<Option<Arc<super::upstream_packuments::AdmittedPackument>>, Arc<RegistryError>>,
>;
pub(super) struct BuildServices {
    pub(super) artifacts: Option<pnpr_shared_artifacts::SharedArtifactStore>,
    pub(super) compiler_cache_uploads: tokio::sync::Semaphore,
    pub(super) pipeline_runs: Option<pnpr_pipeline_runs::PipelineRunStore>,
}

pub(super) struct ProxyState {
    pub(super) packument_singleflight: PackumentSingleflight,
    pub(super) tar: TarWork,
    pub(super) integrity_backfill: super::upstream_integrity::BackgroundIntegrity,
    pub(super) dists: TarballDistCaches,
    pub(super) packument_refetches: super::upstream_packuments::PackumentRefetches,
    pub(super) packument_writes: super::upstream_packuments::PackumentWriteOrder,
    pub(super) manifest_fetches: super::files::ManifestFetches,
}

/// The work of serving and scanning tar variants of `.tgz` tarballs.
pub(super) struct TarWork {
    pub(super) variants: super::tar_variants::TarVariantQueue,
    /// Permits for tar responses and publishes that decode a `.tgz`. See
    /// [`super::MAX_CONCURRENT_TAR_DECODES`](super::tar_responses::MAX_CONCURRENT_TAR_DECODES).
    pub(super) decodes: Arc<tokio::sync::Semaphore>,
    pub(super) background_scans: Arc<super::upstream_tarballs::BackgroundTarScans>,
}

/// The dists upstream tarball requests were bound to, so a repeated request
/// reads no packument.
#[derive(Default)]
pub(super) struct TarballDistCaches {
    pub(super) version_tgzs: super::version_tarballs::VersionTgzCache,
    pub(super) tarball_dists: super::upstream_tarballs::BoundTarballDists,
}

pub(super) struct MutationLocks {
    /// Serializes the read-modify-write packument flows per package so
    /// two concurrent writers to the same package on this instance can't
    /// lose each other's changes.
    pub(super) packages: StripedLocks,
    pub(super) referrer_migrations: StripedLocks,
    pub(super) publish_concurrency: tokio::sync::Semaphore,
    pub(super) publish_replays: ReplayStorage,
    /// Release archives being received for staging, each buffered whole. See
    /// [`super::staged_archives::MAX_CONCURRENT_STAGED_UPLOADS`].
    pub(super) staged_archive_uploads: tokio::sync::Semaphore,
    /// The same, per principal, so one account cannot hold every upload
    /// permit.
    pub(super) staged_archive_uploads_by_principal: super::KeyedSemaphores,
    pub(super) logs: super::release_record_logs::LogIntegrationState,
}

pub(super) struct IdentityServices {
    pub(super) auth: AuthState,
    pub(super) last_used: pnpr_auth::LastUsedWriter,
    pub(super) oidc: pnpr_auth::oidc::OidcState,
    pub(super) managed: super::managed_state::ManagedState,
    pub(super) login_rate_limiter: LoginRateLimiter,
    pub(super) login_concurrency: tokio::sync::Semaphore,
}

impl AppInner {
    pub(super) fn new(
        mut config: Config,
        auth: AuthState,
        osv_index: Option<Arc<pnpr_osv::OsvIndex>>,
    ) -> pnpr_error::Result<Self> {
        let storage = Storage::from_config(&config.storage)?;
        let builds = BuildServices::new(&config, &storage)?;
        let routing = std::mem::take(&mut config.routing);
        config.routing.route_policy.allowed_private_networks.clone_from(
            &routing.route_policy.allowed_private_networks,
        );
        let identity = IdentityServices::new(&config, &routing, auth)?;
        let publish_replays = ReplayStorage::new(&config.storage.cache_dir);
        let upstream_guard_context: UpstreamGuardContext = Arc::new(RwLock::new(Arc::new(
            RouteContext::from_routing(&routing, &config.http.public_url()),
        )));
        let snapshot = build_snapshot(&config, routing, None, &upstream_guard_context);
        Ok(Self {
            storage,
            config,
            routing: RwLock::new(Arc::new(snapshot)),
            routing_epochs: std::sync::atomic::AtomicU64::new(0),
            upstream_guard_context,
            resolver_shared: std::sync::OnceLock::new(),
            osv_index,
            builds,
            proxy: ProxyState::new(),
            packuments: PackumentProcessing::default(),
            archive_checks: Workers::new(MAX_CONCURRENT_ARCHIVE_CHECKS),
            parsed_documents: Arc::default(),
            locks: MutationLocks::new(publish_replays),
            identity,
            metrics: Arc::new(ServerMetrics::new()),
            shutting_down: std::sync::atomic::AtomicBool::new(false),
        })
    }
}

impl MutationLocks {
    fn new(publish_replays: ReplayStorage) -> Self {
        Self {
            packages: StripedLocks::new(),
            referrer_migrations: StripedLocks::new(),
            publish_concurrency: tokio::sync::Semaphore::new(16),
            publish_replays,
            staged_archive_uploads: tokio::sync::Semaphore::new(
                super::staged_archives::MAX_CONCURRENT_STAGED_UPLOADS,
            ),
            staged_archive_uploads_by_principal: super::KeyedSemaphores::new(
                super::staged_archives::MAX_CONCURRENT_STAGED_UPLOADS_PER_PRINCIPAL,
            ),
            logs: super::release_record_logs::LogIntegrationState::default(),
        }
    }
}

impl BuildServices {
    fn new(config: &Config, storage: &Storage) -> pnpr_error::Result<Self> {
        Ok(Self {
            artifacts: artifact_store(config, config.features.artifacts.enabled)?,
            compiler_cache_uploads: tokio::sync::Semaphore::new(2),
            pipeline_runs: config.features.pipeline.enabled.then(|| {
                pnpr_pipeline_runs::PipelineRunStore::new(storage.clone())
            }),
        })
    }
}

impl ProxyState {
    fn new() -> Self {
        Self {
            packument_singleflight: Singleflight::new(),
            tar: TarWork {
                variants: super::tar_variants::TarVariantQueue::new(),
                decodes: Arc::new(tokio::sync::Semaphore::new(
                    super::tar_responses::MAX_CONCURRENT_TAR_DECODES,
                )),
                background_scans: super::upstream_tarballs::BackgroundTarScans::new(),
            },
            integrity_backfill: super::upstream_integrity::BackgroundIntegrity::default(),
            dists: TarballDistCaches::default(),
            packument_refetches: super::upstream_packuments::PackumentRefetches::default(),
            packument_writes: super::upstream_packuments::PackumentWriteOrder::default(),
            manifest_fetches: super::files::ManifestFetches::default(),
        }
    }
}

impl IdentityServices {
    fn new(config: &Config, routing: &RoutingConfig, auth: AuthState) -> pnpr_error::Result<Self> {
        super::scim::validate_oidc(config)?;
        // A stored graph is checked against these when it loads and when it
        // changes; see `registry_graph::check_file_references`.
        if config.graph_source == GraphSource::Supplied {
            super::oidc::validate_workloads(config, routing)?;
        }
        let oidc =
            pnpr_auth::oidc::OidcState::new(&config.identity.auth.oidc, &config.http.public_url())?;
        Ok(Self {
            last_used: pnpr_auth::LastUsedWriter::new(Arc::clone(&auth.tokens)),
            auth,
            oidc,
            managed: super::managed_state::ManagedState::new(config),
            login_rate_limiter: LoginRateLimiter::default(),
            login_concurrency: tokio::sync::Semaphore::new(8),
        })
    }
}

/// The compression and access-log layers every response passes through.
fn artifact_store(
    config: &Config,
    enabled: bool,
) -> pnpr_error::Result<Option<pnpr_shared_artifacts::SharedArtifactStore>> {
    enabled
        .then(|| {
            pnpr_shared_artifacts::SharedArtifactStore::new(
                &config.storage.hosted_backend,
                &config.storage.cache_dir,
            )
            .map(|store| store.with_quota(config.features.artifacts.quota))
        })
        .transpose()
}
