use crate::install_frozen_lockfile::LockfileVerificationOverride;
use pnpm_config::{
    Config,
    NodeLinker,
};
use pnpm_lockfile::{
    Lockfile,
    LockfileEntries,
};
use pnpm_network::ThrottledClient;
use pnpm_package_manifest::DependencyGroup;
use pnpm_resolving_resolver_base::ResolutionVerifier;
use pnpm_tarball::MemCache;
use std::{
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

#[derive(Clone, Copy)]
pub struct FrozenInstallDrivers<'a> {
    pub config: &'a Config,
    pub http_client: &'a ThrottledClient,
    pub pnpmfile_hook: Option<&'a Arc<dyn pnpm_hooks::PnpmfileHooks>>,

    /// Install-scoped shared in-flight tarball cache, threaded down to
    /// [`crate::CreateVirtualStore`]'s cold-batch downloads. `Some` on
    /// the pnpr client path so the materialization reuses
    /// the package manager's `TarballPrefetcher` background downloads instead of
    /// re-fetching every tarball; `None` for installs without a shared
    /// prefetch in flight.
    pub tarball_mem_cache: Option<&'a Arc<MemCache>>,

    /// The store-side caches this install shares with the other installs
    /// of the same command. `None` gives the install caches of its own.
    pub fetch_caches: Option<&'a SharedFetchCaches>,
}

impl FrozenInstallDrivers<'_> {
    /// [`crate::CasPrefetch::start`] for this install, verifying store files
    /// against the shared cache when it shares one.
    pub(crate) async fn start_cas_prefetch(
        &self,
        entries: LockfileEntries<'_>,
        allow_build_policy: &crate::AllowBuildPolicy,
        supported_architectures: Option<&pnpm_package_is_installable::SupportedArchitectures>,
    ) -> crate::CasPrefetch {
        let store_context = self.fetch_caches.map(SharedFetchCaches::store_context);
        crate::CasPrefetch::start(
            self.config,
            entries,
            allow_build_policy,
            supported_architectures,
            store_context.as_ref(),
        )
        .await
    }

    /// The git sources the install fetches through: the shared ones, or
    /// its own.
    pub(crate) fn git_source_cache(&self) -> Arc<pnpm_git_fetcher::GitSourceCache> {
        self.fetch_caches.map_or_else(Default::default, |caches| Arc::clone(&caches.git_sources))
    }
}

/// The store-side caches an install otherwise builds for itself: the store
/// files it has verified and the git sources it has fetched. Installs that
/// share one reuse each other's work, which is sound because both caches
/// are keyed by content that one command cannot see change.
#[derive(Default, Clone)]
pub struct SharedFetchCaches {
    pub verified_files: pnpm_store_dir::SharedVerifiedFilesCache,
    pub git_sources: Arc<pnpm_git_fetcher::GitSourceCache>,
}

impl SharedFetchCaches {
    /// What [`crate::CasPrefetch::start`] takes to verify store files
    /// against this cache, with no store index opened ahead of it.
    #[must_use]
    pub fn store_context(&self) -> crate::CreateVirtualStoreStoreContext<'_> {
        crate::CreateVirtualStoreStoreContext {
            index: None,
            verified_files_cache: &self.verified_files,
        }
    }
}

#[derive(Clone, Copy)]
pub struct FrozenLockfileInputs<'a> {
    /// The wanted lockfile narrowed to what this install materializes:
    /// the closure of its importers under the included dependency
    /// groups. Its `importers`, `packages` and `snapshots` are read
    /// straight off it, so a caller cannot pair one lockfile's entries
    /// with another's maps.
    pub wanted: &'a Lockfile,
    /// The whole wanted lockfile, before [`Self::wanted`] was narrowed to
    /// the materialization closure. The verification gates read this one
    /// so a narrower install scope can never narrow what gets checked.
    pub verified: &'a Lockfile,
    /// Path and read-time stat of the lockfile being verified, for the
    /// on-disk verification cache.
    pub source: Option<pnpm_lockfile_verification::LockfileCacheSource<'a>>,
    /// The previous install's persisted current lockfile, threaded
    /// through to the hoisted walker for `prev_graph` (orphan
    /// diff). `None` on a first install.
    pub current: Option<&'a Lockfile>,
    /// Entries from the previous install's `lock.yaml`, threaded through
    /// to [`crate::CreateVirtualStore`] for reuse decisions and child-link
    /// cleanup. See [`LockfileEntries::of_previous_install`].
    pub current_entries: LockfileEntries<'a>,
    /// Resolution verifiers to re-apply to every lockfile entry. Run
    /// concurrently with the fetch phase ([`crate::CreateVirtualStore`])
    /// and awaited before any dependency lifecycle script executes, so a
    /// rejected lockfile aborts before [`crate::BuildModules`] runs. Empty
    /// when verification is disabled (`trustLockfile`), in which case the
    /// gate is a no-op.
    pub resolution_verifiers: &'a [Arc<dyn ResolutionVerifier>],
    pub policies: FrozenVerificationPolicies<'a>,
    /// Fetch-evidence cell `CreateVirtualStore` fills after its
    /// warm/cold partition so the concurrent verification fan-out's
    /// age gate can lean on this install's canonical tarball fetches.
    /// See [`pnpm_resolving_resolver_base::PlannedCanonicalFetches`].
    pub planned_canonical_fetches:
        Option<&'a pnpm_resolving_resolver_base::PlannedCanonicalFetches>,
}

/// The lockfile policies the frozen install's verification enforces beside
/// [`FrozenLockfileInputs::resolution_verifiers`].
#[derive(Clone, Copy)]
pub struct FrozenVerificationPolicies<'a> {
    pub exotic_subdeps: &'a pnpm_lockfile_verification::ExoticSubdepsPolicy,
    /// Active workspace policy governing local (`directory`, `file:`, `link:`)
    /// subdependencies on non-importer snapshots.
    pub local_policy: Option<&'a pnpm_lockfile_verification::LocalResolutionPolicy>,
}

#[derive(Clone, Copy)]
pub struct FrozenProjectInputs<'a> {
    /// Install root, the directory containing `pnpm-lock.yaml`.
    /// For a real workspace, this is the workspace root (the dir
    /// containing `pnpm-workspace.yaml`); for a single-project
    /// install, it's the project dir.
    ///
    /// Reporter envelopes (`pnpm:stage`, `pnpm:summary`, `pnpm:lifecycle`)
    /// use [`requester`], a lossy-UTF-8 string view of this path,
    /// per-importer events like `pnpm:root` use the importer's own
    /// `rootDir` instead. Filesystem operations that need the real
    /// path (the per-importer `node_modules/` write under
    /// `SymlinkDirectDependencies`, the `lockfile_dir` threaded into
    /// `BuildModules`) use `workspace_root` directly so the round-trip
    /// through a lossy string can never corrupt the on-disk path on
    /// hosts with non-UTF-8 filenames.
    ///
    /// [`requester`]: Self::requester
    pub workspace_root: &'a Path,

    /// Lossy-UTF-8 view of [`workspace_root`] for reporter envelopes.
    /// Kept as a separate field rather than recomputed from
    /// `workspace_root` so the caller controls how the conversion is
    /// performed (today: `to_string_lossy().into_owned()` in
    /// `Install::run`).
    ///
    /// [`workspace_root`]: Self::workspace_root
    pub requester: &'a str,
    pub dependency_groups: &'a [DependencyGroup],
    /// [`Self::dependency_groups`] with the peer-satisfaction edges the
    /// caller classified on the wanted lockfile.
    pub groups: &'a crate::GroupSelection,
    pub manifests: &'a [(PathBuf, &'a pnpm_package_manifest::PackageManifest)],
    pub package_map_manifests: &'a [(PathBuf, &'a pnpm_package_manifest::PackageManifest)],
}

#[derive(Clone, Copy)]
pub struct FrozenPlatformOptions<'a> {
    /// CLI-merged `supportedArchitectures` from
    /// `pnpm-workspace.yaml` plus `--cpu` / `--os` / `--libc`
    /// overrides. Threaded into [`crate::InstallabilityHost`] so the
    /// platform-tagged optional-dependency filter respects user-
    /// supplied architecture overrides.
    pub supported_architectures: Option<&'a pnpm_package_is_installable::SupportedArchitectures>,

    pub runtime_provisioning: bool,

    /// When `true`, runtime dependencies (`node@runtime:`,
    /// `deno@runtime:`, `bun@runtime:`) (i.e. packages whose
    /// metadata resolution is `Binary` or `Variations`) are
    /// added to the install-time skip set and the rest of the
    /// install ignores them. Computed at the CLI layer from
    /// `config.skip_runtimes || --no-runtime`.
    pub skip_runtimes: bool,

    /// When `true`, packages with a `directory` resolution (injected
    /// workspace packages and `file:` directories) are skipped, while
    /// their dependencies are still installed. `pnpm fetch` sets it,
    /// as it runs before the sources are present.
    pub ignore_local_packages: bool,

    /// `nodeLinker` value to honor for *this* invocation. Threaded
    /// from the package manager's `Install` caller (which has already
    /// applied any `--node-linker` CLI override on top of
    /// [`pnpm_config::Config::node_linker`]).
    ///
    /// Under [`NodeLinker::Hoisted`] the install pipeline routes
    /// through [`crate::lockfile_to_hoisted_dep_graph`] +
    /// [`crate::link_hoisted_modules()`] instead of the isolated
    /// linker's [`crate::SymlinkDirectDependencies`] +
    /// [`crate::LinkVirtualStoreBins`] + [`crate::get_hoisted_dependencies`]
    /// chain, matching the `nodeLinker === 'hoisted'` branch in
    /// `headlessInstall`.
    ///
    /// [`NodeLinker::Pnp`] shares the isolated virtual-store materialization,
    /// then replaces importer dependency links with the project-level `PnP`
    /// loader during the link phase.
    pub node_linker: NodeLinker,
}

#[derive(Clone, Copy)]
pub struct PriorMaterialization<'a> {
    /// Forced-rebuild selection threaded from `pnpm rebuild` /
    /// `approve-builds`; `None` for a normal install. Forwarded to
    /// [`crate::run_build_phase`]'s [`crate::BuildPhaseInputs`]. See
    /// [`crate::RebuildOptions`].
    pub rebuild: Option<&'a crate::RebuildOptions>,
    /// `hoistedDependencies` recorded by the previous install's
    /// `.modules.yaml`, for [`crate::PruneStaleModules`]'s orphan
    /// hoist-link cleanup. `None` on a first install or when the file
    /// couldn't be fully parsed.
    pub hoisted_dependencies: Option<&'a crate::HoistedDependencies>,
    /// `hoistedLocations` recorded by the previous install's
    /// `.modules.yaml`, for the hoisted linker's already-in-place check.
    /// `None` on a first install or when the file couldn't be fully
    /// parsed.
    pub hoisted_locations: Option<&'a crate::HoistedLocations>,
    /// See [`crate::PriorLinkState::previously_skipped`].
    pub previously_skipped: &'a crate::SkippedSnapshots,
    /// How the builds the previous install ran differ from the ones this
    /// install runs. A rebuild turns [`crate::PresentBuilds::Kept`] into
    /// [`crate::PresentBuilds::Rebuilt`].
    pub present_builds: crate::PresentBuilds,
    /// See [`crate::PriorHoistedState::unbuilt_builds`].
    pub unbuilt_builds: &'a crate::UnbuiltBuilds,
    /// See [`crate::PruneStaleModules::prune_orphans`].
    pub prune: crate::PruneTreeOptions<'a>,
    /// Relink the bins of every slot the lockfile records, not only of the
    /// slots this install materializes. A tree that moved with its project
    /// needs it, because its other slots may hold bins naming where it was.
    pub relink_every_slot_bin: bool,
}

#[derive(Default)]
pub struct FrozenInstallSeed<'a> {
    /// A host detection the install entry point spawned right after
    /// the wanted lockfile parsed (see
    /// [`crate::materialization_plan::HostDetection::spawn`]), so its
    /// `node --version` overlaps the planning here. Must have been
    /// spawned with this install's `node_version` /
    /// `supported_architectures` / `engine_strict`. `None` runs the
    /// detection here.
    pub early_host_detection: Option<crate::materialization_plan::HostDetection>,

    /// Effective `nodeVersion`: an explicit config value, otherwise the
    /// minimum version declared by the root manifest's runtime engine.
    pub node_version: Option<String>,
    pub skipped: Option<Vec<String>>,
    /// When set, replaces the local `resolution_verifiers` fan-out as the
    /// trust verdict, used by the pnpr client to delegate verification to
    /// the server's `/-/pnpr/v0/verify-lockfile` while the fetch runs locally. The
    /// same concurrent sequencing and build gate apply.
    pub lockfile_verification_override: Option<LockfileVerificationOverride<'a>>,
    /// Pre-verified `requiresBuild` flags from `pnpr` resolution.
    pub known_requires_build: Option<crate::RequiresBuildBySnapshot>,
}

impl<'a> PriorMaterialization<'a> {
    pub(crate) fn link_state(self) -> crate::PriorLinkState<'a> {
        crate::PriorLinkState {
            prune: self.prune,
            hoisted_dependencies: self.hoisted_dependencies,
            hoisted_locations: self.hoisted_locations,
            rebuild: self.rebuild,
            present_builds: match self.present_builds {
                crate::PresentBuilds::Kept if self.rebuild.is_some() => {
                    crate::PresentBuilds::Rebuilt
                }
                present_builds => present_builds,
            },
            unbuilt_builds: self.unbuilt_builds,
            previously_skipped: self.previously_skipped,
        }
    }
}
