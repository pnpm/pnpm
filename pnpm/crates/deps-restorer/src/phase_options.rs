use crate::{
    AllowBuildPolicy,
    CasPathsByPkgId,
    PackageBins,
    PackageManifests,
    VirtualStoreLayout,
};
use pnpm_cmd_shim::LinkBinsOptions;
use pnpm_config::Config;
use pnpm_lockfile::{
    Lockfile,
    PackageKey,
    PackageMetadata,
    ProjectSnapshot,
    SnapshotEntry,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_store_dir::StoreIndexWriter;
use std::{
    collections::HashMap,
    path::{
        Path,
        PathBuf,
    },
    sync::{
        Arc,
        atomic::AtomicU8,
    },
};

#[derive(Clone, Copy)]
pub struct LinkProjects<'a> {
    pub manifests: &'a [(PathBuf, &'a PackageManifest)],
    pub package_map_manifests: &'a [(PathBuf, &'a PackageManifest)],
    pub dependency_groups: &'a [DependencyGroup],
    /// Importer ids allowed to live outside the lockfile dir (Bit's
    /// capsule installs).
    pub trusted_importer_ids: &'a std::collections::HashSet<String>,
    /// Importers declaring `installConfig.hoistingLimits: "workspaces"`.
    pub root_component_importers: &'a std::collections::HashSet<String>,
}

#[derive(Clone, Copy)]
pub struct LinkLockfiles<'a> {
    /// The lockfile this phase links. Its `importers`, `packages` and
    /// `snapshots` are read straight off it, so a caller cannot pair one
    /// lockfile's entries with another's maps.
    pub lockfile: &'a Lockfile,
    pub current_lockfile: Option<&'a Lockfile>,
    /// Restricts per-slot bin linking to this install's materialized
    /// snapshots. `None` keeps rebuild's all-slot behavior.
    pub materialized_snapshots: Option<&'a [PackageKey]>,
    pub selected_snapshots: Option<&'a [PackageKey]>,
    /// The lockfile the module-resolution sidecars describe. The frozen
    /// path filters to the current install first; the fresh path already
    /// holds a materialization closure.
    pub sidecar_lockfile: &'a Lockfile,
}

pub struct LinkPackageData<'a> {
    pub package_manifests: &'a PackageManifests,
    pub package_bins: Option<&'a PackageBins>,
    /// Per-snapshot `requiresBuild` flags from the store-index prefetch,
    /// gating the importer bin pass's use of `package_manifests`; see
    /// [`crate::BinCandidates::Prefetched`]. `None` when the
    /// caller has no prefetch (the fresh-lockfile installer).
    pub requires_build_by_snapshot: Option<&'a crate::RequiresBuildBySnapshot>,
    pub cas_paths_by_pkg_id: Option<CasPathsByPkgId>,
    pub cas_paths_by_snapshot: Option<crate::CasPathsBySnapshot>,
    /// See [`crate::ImporterDependencyGraph::latest_versions`]. `None` on
    /// the frozen path.
    pub latest_versions: Option<&'a crate::LatestVersions>,
}

/// What an install does with an entry of an importer's `node_modules` that
/// the wanted lockfile does not record.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ExtraneousEntries {
    /// Removes only what the previous install recorded.
    #[default]
    Keep,
    /// Also removes links into a virtual store, which only an install makes.
    /// An entry of the user's own stays.
    RemoveInstalled,
    RemoveAll,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct PruneTreeOptions<'a> {
    pub orphans: bool,
    pub extraneous: ExtraneousEntries,
    pub importer_ids: Option<&'a std::collections::HashSet<String>>,
}

#[derive(Clone, Copy)]
pub struct PriorLinkState<'a> {
    pub prune: PruneTreeOptions<'a>,
    pub hoisted_dependencies: Option<&'a crate::HoistedDependencies>,
    /// `hoistedLocations` recorded by the previous install's
    /// `.modules.yaml`; lets the hoisted linker leave packages that are
    /// already in place alone. `None` on a first install.
    pub hoisted_locations: Option<&'a crate::HoistedLocations>,
    /// See [`crate::PriorMaterialization::rebuild`].
    pub rebuild: Option<&'a crate::RebuildOptions>,
    /// See [`crate::PriorHoistedState::present_builds`].
    pub present_builds: PresentBuilds,
    /// See [`crate::PriorHoistedState::unbuilt_builds`].
    pub unbuilt_builds: &'a crate::UnbuiltBuilds,
    /// The snapshots the previous install's `.modules.yaml` recorded as
    /// skipped. A lockfile entry says what an install resolved rather than
    /// what it put on disk, so telling the two apart for the previous
    /// install takes this set (pnpm/pnpm#15161).
    pub previously_skipped: &'a crate::SkippedSnapshots,
}

impl<'a> PriorLinkState<'a> {
    #[must_use]
    pub fn hoisted_state(self, current_lockfile: Option<&'a Lockfile>) -> PriorHoistedState<'a> {
        PriorHoistedState {
            current_lockfile,
            hoisted_dependencies: self.hoisted_dependencies,
            current_hoisted_locations: self.hoisted_locations,
            rebuild: self.rebuild,
            previously_skipped: self.previously_skipped,
            unbuilt_builds: self.unbuilt_builds,
            present_builds: self.present_builds,
        }
    }
}

#[derive(Clone, Copy)]
pub struct HoistedProjects<'a> {
    pub importers: &'a HashMap<String, ProjectSnapshot>,
    pub dependency_groups: &'a [DependencyGroup],
    /// Selected project anchors whose direct dependencies and workspace
    /// links are written by this filtered run.
    pub manifests: &'a [(PathBuf, &'a pnpm_package_manifest::PackageManifest)],
    /// Every real importer manifest represented in the full hoisted graph.
    /// The shared package map needs all project names for self-reference
    /// entries, and the root links of workspace projects need every
    /// project, even though direct links are limited to selected anchors.
    pub package_map_manifests: &'a [(PathBuf, &'a pnpm_package_manifest::PackageManifest)],
    /// Lockfile root the walker resolves hoisted directories against.
    pub walker_lockfile_dir: &'a Path,
}

#[derive(Clone, Copy)]
pub struct PriorHoistedState<'a> {
    /// Previous install's `<install_state_dir>/lock.yaml`. The walker
    /// diffs orphans against it and compares the resolution it records
    /// for a directory against the wanted one. Both install paths pass
    /// it; `None` when the file is absent, which is a first install.
    pub current_lockfile: Option<&'a Lockfile>,
    /// `hoistedDependencies` from the previous install's `.modules.yaml`:
    /// the workspace projects it linked into the root `node_modules`.
    pub hoisted_dependencies: Option<&'a crate::HoistedDependencies>,
    /// `hoistedLocations` from the previous install's `.modules.yaml`,
    /// so the walker can mark packages that are already on disk. `None`
    /// on a first install.
    pub current_hoisted_locations: Option<&'a crate::HoistedLocations>,
    /// See [`crate::PriorMaterialization::rebuild`].
    pub rebuild: Option<&'a crate::RebuildOptions>,
    /// See [`crate::PriorLinkState::previously_skipped`].
    pub previously_skipped: &'a crate::SkippedSnapshots,
    /// Packages the previous install's `.modules.yaml` recorded as not
    /// built. A present one among them still reaches the build phase.
    pub unbuilt_builds: &'a crate::UnbuiltBuilds,
    pub present_builds: PresentBuilds,
}

/// What happens to the build of a package the previous install left in
/// place.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PresentBuilds {
    /// A present package is not rebuilt, as pnpm marks an unfetched node
    /// `isBuilt`.
    #[default]
    Kept,
    /// Every package's directory reaches the build phase, present or not:
    /// the user asked for a rebuild (`pnpm rebuild`, `approve-builds`), or
    /// `allowBuilds` changed since the previous install, so a build it
    /// ignored may now run, or one it ran must be judged again.
    Rebuilt,
    /// As [`Self::Rebuilt`], and the hoisted linker first imports a present
    /// package that builds again: `sideEffectsCache.key` changed, so its
    /// directory holds the output of a build for another target.
    Replaced,
}

impl PresentBuilds {
    #[must_use]
    pub fn reach_the_build_phase(self) -> bool {
        self != PresentBuilds::Kept
    }
}

pub struct HoistedLinkGraph<'a> {
    /// Lockfile the walker reads `snapshots:` / `packages:` /
    /// `importers:` from. `&built_lockfile` on the fresh path,
    /// the loaded wanted lockfile on the frozen path.
    pub lockfile: &'a Lockfile,
    pub layout: &'a VirtualStoreLayout,
    /// Per-package CAS index produced by [`crate::CreateVirtualStore`]
    /// under `node_linker == Hoisted`. The linker imports files from
    /// these paths into the on-disk hoisted tree.
    pub cas_paths_by_pkg_id: Option<crate::CasPathsByPkgId>,
    /// See [`crate::ImporterDependencyGraph::latest_versions`].
    pub latest_versions: Option<&'a crate::LatestVersions>,
}

#[derive(Clone, Copy)]
pub struct BuildPhaseGraph<'a> {
    pub trusted_importer_ids: &'a std::collections::HashSet<String>,
    /// The snapshots the loaded linker gave physical directories. `None`
    /// falls back to the `nodeLinker.excluded` closure.
    pub loaded_snapshots: Option<&'a [PackageKey]>,
    pub snapshots: Option<&'a HashMap<PackageKey, SnapshotEntry>>,
    pub packages: Option<&'a HashMap<PackageKey, PackageMetadata>>,
    pub importers: &'a HashMap<String, ProjectSnapshot>,
    pub dependency_groups: &'a [DependencyGroup],
    /// Snapshot keys materialized by this install. Under
    /// `ignoreScripts`, only these can add new `pendingBuilds`; the
    /// install orchestrator separately carries forward existing entries.
    pub materialized_snapshots: &'a [PackageKey],
    pub build_scope: crate::BuildScope<'a>,
}

#[derive(Clone, Copy)]
pub struct BuildPhasePolicy<'a> {
    pub config: &'a Config,
    /// `patchedDependencies` already resolved + grouped by the caller, so
    /// the build phase doesn't re-hash the patch files. `None` on the
    /// frozen path, which resolves it inside [`crate::resolve_snapshot_patches`].
    pub patch_groups: Option<&'a pnpm_patching::PatchGroupRecord>,
    pub allow_build_policy: &'a AllowBuildPolicy,
    /// Forced-rebuild selection threaded from `pnpm rebuild` /
    /// `approve-builds`; `None` for a normal install. See
    /// [`crate::RebuildOptions`].
    pub rebuild: Option<&'a crate::RebuildOptions>,
}

#[derive(Clone, Copy)]
pub struct BuildPhaseCache<'a> {
    pub maps_by_snapshot: &'a crate::SideEffectsMapsBySnapshot,
    pub diffs_by_snapshot: &'a crate::SideEffectsBySnapshot,
    pub requires_build_by_snapshot: &'a crate::RequiresBuildBySnapshot,
    pub engine_name: Option<&'a str>,
    pub store_index_writer: &'a Arc<StoreIndexWriter>,
}

impl<'a> BuildPhaseCache<'a> {
    pub(crate) fn side_effects(&self) -> crate::CachedSideEffects<'a> {
        crate::CachedSideEffects {
            overlays: Some(self.maps_by_snapshot),
            rows: Some(self.diffs_by_snapshot),
        }
    }
}

#[derive(Clone, Copy)]
pub struct BuildPhaseDirectories<'a> {
    /// `lockfileDir`: the project root. Threaded to
    /// `BuildModules` as `lockfile_dir`, where it sets each script's
    /// `INIT_CWD` and the lifecycle log prefix.
    pub workspace_root: &'a Path,
    pub layout: &'a VirtualStoreLayout,
    pub hoisted_pkg_roots_by_key: Option<&'a HashMap<PackageKey, Vec<PathBuf>>>,
    pub is_hoisted: bool,
    /// Publicly-hoisted aliases (with bins) competing for the root
    /// importer's `node_modules/.bin`. Empty under the hoisted linker
    /// and when no public-hoist pattern is set.
    pub publicly_hoisted_for_post_build: &'a [String],
    pub logged_methods: &'a AtomicU8,
    /// [`crate::shim_link_options`] output, for the post-build
    /// top-level bin pass.
    pub link_options: &'a LinkBinsOptions,
}
