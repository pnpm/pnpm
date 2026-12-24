pub(crate) use hoisted_bins::HoistedBinPlans;

mod hoisted_bins;

use pnpm_config::PackageImportMethod;
use pnpm_lockfile::{
    PackageKey,
    ProjectSnapshot,
    SnapshotEntry,
};
use std::{
    collections::{
        BTreeSet,
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::Mutex,
};

#[derive(Clone, Copy)]
pub struct BuildScriptOptions<'a> {
    pub extra_env: &'a HashMap<String, String>,
    /// Mirrors `config.user_agent`, stamped into each build script's
    /// `npm_config_user_agent`.
    pub user_agent: &'a str,
    /// What goes on each build script's `PATH` besides its own package's
    /// `node_modules/.bin` walk.
    pub path: ScriptPath<'a>,
    /// Mirrors `config.script_shell`. Threaded through to
    /// [`pnpm_executor::ScriptExecutionOptions::shell`], so a workspace that
    /// configures a shell gets it for build scripts too, not only for
    /// `pnpm run`. `None` selects the platform default.
    pub shell: Option<&'a Path>,
    /// Mirrors `config.shell_emulator`. Threaded through to
    /// [`pnpm_executor::ScriptExecutionOptions::shell_emulator`], so build scripts run
    /// under the built-in shell wherever `pnpm run` would.
    pub shell_emulator: bool,
    /// Mirrors `config.unsafe_perm`. When `false`, [`pnpm_executor`]
    /// runs each lifecycle script under a per-package TMPDIR set to
    /// `node_modules/.tmp`; when `true`, TMPDIR is left at the
    /// inherited value. Default `true`.
    pub unsafe_perm: bool,

    /// Mirrors `config.ignore_scripts`. When `true`, no lifecycle
    /// script runs and the allow-build gate is bypassed entirely, so a
    /// package not in `allowBuilds` is *not* added to the returned
    /// ignored-builds set. Patches still apply, a patch is applied
    /// even when scripts are suppressed.
    pub ignore: bool,
    /// Engine check options for patched packages.
    pub patched_engines: PatchedEngineCheck<'a>,
}

/// What goes on each build script's `PATH` besides its own package's
/// `node_modules/.bin` walk.
#[derive(Clone, Copy)]
pub struct ScriptPath<'a> {
    /// Mirrors `config.extra_bin_paths`: the workspace root's
    /// `node_modules/.bin`.
    pub extra_bin_paths: &'a [PathBuf],
    /// Whether `config.hoist_pattern` hoists anything privately, which puts
    /// hoisted bins in [`PatchedEngineCheck::install_state_dir`]'s
    /// `node_modules/.bin`.
    pub private_hoisting: bool,
}

/// Engine check options for patched packages.
#[derive(Clone, Copy)]
pub struct PatchedEngineCheck<'a> {
    /// Whether strict engine checking is enabled.
    pub engine_strict: bool,
    /// Explicit Node.js version to check against, or `None` to detect ambient version.
    pub node_version: Option<&'a str>,
    /// [`pnpm_config::Config::install_state_dir`], whose `node_modules` holds
    /// the privately hoisted links.
    pub install_state_dir: Option<&'a Path>,
}

impl<'a> BuildScriptOptions<'a> {
    pub fn from_config(
        config: &'a pnpm_config::Config,
        extra_env: &'a HashMap<String, String>,
    ) -> Self {
        Self {
            extra_env,
            user_agent: &config.user_agent,
            path: ScriptPath {
                extra_bin_paths: &config.extra_bin_paths,
                private_hoisting: config.hoist_pattern
                    .as_ref()
                    .is_some_and(|patterns| !patterns.is_empty()),
            },
            shell: config.script_shell.as_deref().map(Path::new),
            shell_emulator: config.shell_emulator,
            unsafe_perm: config.unsafe_perm,
            ignore: config.ignore_scripts,
            patched_engines: PatchedEngineCheck {
                engine_strict: config.effective_engine_strict(),
                node_version: config.node_version.as_deref(),
                install_state_dir: Some(&config.install_state_dir),
            },
        }
    }
}

/// The side-effects-cache rows `CreateVirtualStore`'s prefetch read from
/// the store index, as the `is_built` gate looks them up.
#[derive(Default, Clone, Copy)]
pub struct CachedSideEffects<'a> {
    /// Per-snapshot overlays, by cache key. `None` means no overlays were
    /// prefetched, so the gate restores no cached build output.
    pub overlays: Option<&'a crate::SideEffectsMapsBySnapshot>,
    /// The raw rows the overlays were built from. An empty row has no
    /// overlay, so only a rebuild with
    /// [`crate::RebuildOptions::skip_if_has_side_effects_cache`] reads
    /// it, to learn that the build already ran.
    pub rows: Option<&'a crate::SideEffectsBySnapshot>,
}

impl<'a> CachedSideEffects<'a> {
    /// The overlay recorded for `snapshot_key` under `cache_key`.
    pub(crate) fn overlay(
        self,
        snapshot_key: &PackageKey,
        cache_key: &str,
    ) -> Option<&'a pnpm_store_dir::SideEffectsOverlay> {
        self.overlays?.get(snapshot_key)?.get(cache_key)
    }

    /// Whether the row recorded for `snapshot_key` under `cache_key` is
    /// empty: its build ran and changed nothing inside the package.
    pub(crate) fn has_empty_row(self, snapshot_key: &PackageKey, cache_key: &str) -> bool {
        self.rows
            .and_then(|rows| rows.get(snapshot_key))
            .and_then(|diffs| diffs.get(cache_key))
            .is_some_and(pnpm_store_dir::SideEffectsDiff::is_empty)
    }

    pub(crate) fn has_overlays(self) -> bool {
        self.overlays.is_some_and(|overlays| !overlays.is_empty())
    }

    pub(crate) fn has_rows(self) -> bool {
        self.rows.is_some_and(|rows| !rows.is_empty())
    }
}

pub struct BuiltSideEffects {
    pub cache_key: String,
    pub diff: Option<pnpm_store_dir::SideEffectsDiff>,
}

pub type CapturedBuildSideEffects = Mutex<HashMap<PackageKey, BuiltSideEffects>>;

#[derive(Clone, Copy)]
pub struct BuildCacheStore<'a> {
    pub directory: &'a pnpm_store_dir::StoreDir,
    pub writer: &'a std::sync::Arc<pnpm_store_dir::StoreIndexWriter>,
}

#[derive(Clone, Copy)]
pub struct BuildCacheContext<'a> {
    /// Receives each built snapshot's cache key and diff, so the loaded
    /// linker can load a temporary build's output from the store.
    pub captured: Option<&'a CapturedBuildSideEffects>,
    pub side_effects: CachedSideEffects<'a>,
    /// `<platform>;<arch>;node<major>`: the prefix part of the
    /// dep-state cache key. Computed once at install
    /// start by [`pnpm_graph_hasher::detect_node_major`] +
    /// [`pnpm_graph_hasher::engine_name`]. When `None`, the
    /// gate falls through to "rebuild" (no key to look up).
    pub engine_name: Option<&'a str>,
    /// Mirrors `config.side_effects_cache`. When `false`, the
    /// gate is bypassed entirely and every `requires_build`
    /// snapshot runs its scripts.
    pub read: bool,
    /// Mirrors `config.side_effects_cache_write`. When `true`, a
    /// successful postinstall triggers a re-CAFS of the built package
    /// directory and a queued mutation of the matching
    /// `PackageFilesIndex.sideEffects` row.
    pub write: bool,
    pub publisher: Option<&'a crate::shared_side_effects::SharedSideEffectsPublisher>,
    /// The store the WRITE path uploads build outputs to. `None`
    /// short-circuits the upload site, for unit tests without a CAFS.
    pub store: Option<BuildCacheStore<'a>>,

    /// Mirrors `config.frozen_store`. When `true` together with the
    /// global virtual store, a snapshot that would apply a patch or
    /// run an approved lifecycle script is refused with
    /// [`crate::BuildModulesError::FrozenStoreNeedsBuild`] before the write
    /// is attempted, the store is read-only, so the build cannot run.
    /// Has no effect under the isolated linker, whose slot directories
    /// live in the writable project store.
    pub frozen_store: bool,
}

#[derive(Clone, Copy)]
pub struct BuildLayout<'a> {
    /// Bin-link settings retained when completed dependency builds change executables.
    pub link_options: &'a pnpm_cmd_shim::LinkBinsOptions,
    /// Install-scoped slot-directory mapping (GVS-aware). The layout
    /// knows the per-snapshot subdirectory shape (legacy flat-name vs
    /// GVS `<scope>/<name>/<version>/<hash>`). See
    /// [`crate::VirtualStoreLayout`].
    pub layout: &'a crate::VirtualStoreLayout,

    /// Per-snapshot `pkgRoot` override, populated by the hoisted
    /// linker with the walker's
    /// [`crate::DependenciesGraphNode::dir`] values. When `Some`,
    /// every `pkgRoot` lookup goes through this map instead of the
    /// virtual-store-layout slot computation; a missing entry means
    /// the snapshot didn't make it into the hoisted graph (skipped
    /// optional, etc.) and the build phase silently passes over it.
    /// `None` for the isolated linker; its slot directories are
    /// recovered from [`crate::VirtualStoreLayout::slot_dir`].
    ///
    /// One snapshot can occupy several directories: the walker nests a
    /// second copy of a package under a sibling when a version conflict
    /// keeps it out of the root. The first entry is the canonical
    /// `pkgRoot`, scripts run there once and the side-effects cache is
    /// written from it, because the contents are identical everywhere.
    /// Writes that must land in *every* copy (patch application,
    /// re-importing a cached overlay) iterate the whole list.
    pub pkg_roots_by_key: Option<&'a HashMap<PackageKey, Vec<PathBuf>>>,

    /// When `true`, compute per-snapshot `extra_bin_paths` via
    /// `bin_dirs_in_all_parent_dirs` (private helper in this module)
    /// so lifecycle scripts can resolve binaries from every ancestor `node_modules/.bin`
    /// up to [`Self::lockfile_dir`]. Set under the hoisted linker.
    /// Always `false` under the isolated linker; its bins live in
    /// the slot's own `<slot>/node_modules/.bin`, populated up-
    /// front by [`crate::LinkVirtualStoreBins`], and the script
    /// executor adds that path itself.
    pub gather_ancestor_bin_paths: bool,
    pub modules_dir: &'a Path,
    pub lockfile_dir: &'a Path,

    /// Mirrors `config.package_import_method`. Used by the
    /// side-effects-cache `is_built` gate to re-materialize a cached
    /// build's output into the already-linked slot, the warm link
    /// only placed the pristine tarball files, so the cached
    /// `added` / `deleted` overlay has to be applied on top before the
    /// build is skipped. See `build_one_snapshot`.
    pub import_method: PackageImportMethod,

    /// Install-scoped dedupe state for the `pnpm:package-import-method`
    /// log, shared with [`crate::CreateVirtualStore`] so the side-effects
    /// re-materialization doesn't re-announce a method the link phase
    /// already reported.
    pub logged_methods: &'a std::sync::atomic::AtomicU8,
}

#[derive(Clone, Copy)]
pub struct BuildGraphInputs<'a> {
    pub snapshots: Option<&'a HashMap<PackageKey, SnapshotEntry>>,
    pub packages: Option<&'a HashMap<PackageKey, pnpm_lockfile::PackageMetadata>>,
    /// Per-snapshot resolved patch metadata. Keyed by the snapshot's
    /// peer-stripped `PackageKey`, value is the matching
    /// `ExtendedPatchInfo` (hash + absolute path) computed by
    /// [`pnpm_patching::resolve_and_group`] + per-snapshot
    /// [`pnpm_patching::get_patch_info`]. `None` when no
    /// `patchedDependencies` is configured.
    ///
    /// Drives three things:
    ///
    /// 1. Build trigger, a snapshot with a patch entry becomes a
    ///    build candidate even when `requires_build` is false.
    /// 2. Side-effects-cache key, `patch_file_hash` carries the
    ///    SHA-256 hex into [`pnpm_graph_hasher::CalcDepStateOptions`].
    /// 3. Patch application, the patch is applied to the extracted
    ///    package dir before postinstall hooks run.
    pub patches: Option<&'a HashMap<PackageKey, pnpm_patching::ExtendedPatchInfo>>,
    /// Per-snapshot `requiresBuild` values from the warm-cache
    /// prefetch. Missing entries fall back to inspecting the
    /// materialized package directory.
    pub requires_build_by_snapshot: Option<&'a crate::RequiresBuildBySnapshot>,
    pub importers: &'a HashMap<String, ProjectSnapshot>,
    pub dependency_groups: Option<&'a [pnpm_package_manifest::DependencyGroup]>,
    /// The snapshots this run may build, patch, or restore a cached build
    /// into. A candidate outside it is left as it is on disk and is not
    /// reported as ignored or deferred. `None` considers every candidate.
    pub build_scope: Option<&'a HashSet<PackageKey>>,
    /// The copies the build phase must not patch.
    pub kept_copies: crate::KeptCopies<'a>,
    /// The platform the side-effects cache keys select each `variations`
    /// resolution's archive for; `None` for the host's.
    pub variations_platform: Option<&'a pnpm_lockfile::PlatformSelector>,
}

#[derive(Clone, Copy)]
pub struct BuildSnapshotInputs<'a> {
    pub(crate) skipped: &'a crate::SkippedSnapshots,
    pub(crate) snapshots: &'a HashMap<PackageKey, SnapshotEntry>,
    pub(crate) packages: Option<&'a HashMap<PackageKey, pnpm_lockfile::PackageMetadata>>,
    pub(crate) patches: Option<&'a HashMap<PackageKey, pnpm_patching::ExtendedPatchInfo>>,
    pub(crate) requires_build_map: &'a HashMap<PackageKey, bool>,
    pub(crate) importers: &'a HashMap<String, ProjectSnapshot>,
    pub(crate) build_scope: Option<&'a HashSet<PackageKey>>,
    pub(crate) kept_copies: crate::KeptCopies<'a>,
}

#[derive(Default)]
pub(crate) struct BuildBinState {
    pub(crate) slot_mutations: Mutex<HashSet<PackageKey>>,
    pub(crate) refreshed_hoisted_bins: HoistedBinPlans,
}

#[derive(Clone, Copy)]
pub struct BuildProgress<'a> {
    pub(crate) dep_graph:
        Option<&'a HashMap<PackageKey, pnpm_graph_hasher::DepsGraphNode<PackageKey>>>,
    pub(crate) deps_state_cache: &'a Mutex<pnpm_graph_hasher::DepsStateCache<PackageKey>>,
    pub(crate) ignored_builds: &'a Mutex<BTreeSet<String>>,
    /// Recorded before any write that can change a linked slot's contents
    /// (side-effects overlay, patch, lifecycle script), set pre-attempt, so a
    /// half-applied write still counts. See
    /// [`crate::BuildModulesOutput::mutated_slots`].
    pub(crate) slot_mutations: &'a Mutex<HashSet<PackageKey>>,
    pub(crate) refreshed_hoisted_bins: &'a HoistedBinPlans,
}

impl BuildProgress<'_> {
    pub(crate) fn record_slot_mutation(&self, key: &PackageKey) {
        self.slot_mutations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key.clone());
    }
}
