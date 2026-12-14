//! Per-install computed layout of the virtual store.
//!
//! When the global virtual store is enabled, packages live at
//! `<store_dir>/links/<scope>/<name>/<version>/<hash>/node_modules/<name>`,
//! not at the project-local
//! `<project>/node_modules/.pnpm/<flat-name>/node_modules/<name>`. The
//! shape of `<flat-name>` versus `<scope>/<name>/<version>/<hash>` is
//! also different, flat name uses [`PkgNameVerPeer::to_virtual_store_name`]
//! while the GVS layout uses
//! [`pnpm_graph_hasher::format_global_virtual_store_path`] over a
//! `calc_graph_node_hash`-computed digest.
//!
//! [`VirtualStoreLayout`] hides that difference behind one
//! [`slot_dir`] lookup so the install pipeline doesn't have to branch
//! on `Config::enable_global_virtual_store` at every site that
//! computes a per-snapshot path.
//!
//! [`slot_dir`]: VirtualStoreLayout::slot_dir
//! [`PkgNameVerPeer::to_virtual_store_name`]: pnpm_lockfile::PkgNameVerPeer::to_virtual_store_name
//! [`pnpm_graph_hasher::format_global_virtual_store_path`]: pnpm_graph_hasher::format_global_virtual_store_path

pub use graph_hash::BuildGating;

mod graph_hash;
mod runtime_slots;
mod staging;
use graph_hash::GvsHasher;
use runtime_slots::RuntimeSlots;
use staging::new_staging_token;

use crate::{
    AllowBuildPolicy,
    SideEffectsCacheKey,
};
use pnpm_config::Config;
use pnpm_graph_hasher::{
    format_global_virtual_store_path,
    join_global_virtual_store_path,
};
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    PkgVerPeer,
    PlatformSelector,
    SnapshotEntry,
    VersionPart,
};
use pnpm_package_is_installable::SupportedArchitectures;
use std::{
    collections::HashMap,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// Precomputed mapping from each snapshot key to the directory where
/// its files live on disk. Built once per install in
/// [`InstallFrozenLockfile::run`](crate::InstallFrozenLockfile::run);
/// passed by reference to every helper that needs to know where a
/// particular snapshot is materialised.
///
/// [`Self::slot_dir`] is the only call site every consumer has to
/// touch; it returns an absolute directory whose `node_modules/<name>`
/// subdirectory holds the unpacked package.
#[derive(Clone)]
pub struct VirtualStoreLayout {
    engine_name: Option<String>,
    /// [`SideEffectsCacheKey::env_hash`] of the install, which the
    /// side-effects cache keys of its builds end with.
    env_hash: Option<String>,
    /// Root containing every per-snapshot subdirectory:
    /// [`Config::virtual_store_dir`].
    ///
    /// Stored separately from a `&Config` so callers don't have to
    /// thread the full config through the helpers that only need a
    /// path lookup.
    package_store_dir: PathBuf,

    /// `Some` only when the global virtual store is enabled. For each
    /// snapshot, holds the precomputed
    /// `[<scope>/]<name>/<version>/<hash>` suffix that goes after
    /// `package_store_dir`. `None` when GVS is off, callers fall back
    /// to [`PkgNameVerPeer::to_virtual_store_name`] computed on demand
    /// from the snapshot key.
    ///
    /// [`PkgNameVerPeer::to_virtual_store_name`]: pnpm_lockfile::PkgNameVerPeer::to_virtual_store_name
    gvs_suffixes: Option<Arc<HashMap<PackageKey, String>>>,

    /// Threshold passed into
    /// [`PkgNameVerPeer::to_virtual_store_name`] for the legacy flat-
    /// name fallback. Mirrors pnpm's `virtualStoreDirMaxLength`: when
    /// the escaped filename exceeds this many bytes, the tail is
    /// replaced with a 32-char sha256 hash so the directory name fits
    /// within filesystem limits (macOS / ext4 cap component names at
    /// 255 bytes, but pnpm defaults to 60 on Windows and 120 elsewhere
    /// to leave headroom for the `<name>@<version>/` suffix appended
    /// below).
    ///
    /// [`PkgNameVerPeer::to_virtual_store_name`]: pnpm_lockfile::PkgNameVerPeer::to_virtual_store_name
    virtual_store_dir_max_length: usize,

    /// Directory the lockfile's relative paths resolve against.
    /// [`crate::create_symlink_layout()`] needs it to point a `link:`
    /// dependency's symlink at the directory the lockfile names, which
    /// it records relative to this root. `None` when the caller has no
    /// lockfile context, in which case `link:` dependencies inside a
    /// slot are left unlinked exactly as before.
    lockfile_dir: Option<PathBuf>,

    /// Names this install's staging directories, so they never collide
    /// with another install's. See [`Self::staging_package_dir`].
    staging_token: String,

    /// `Some` in a project-local install, whose runtimes still live in
    /// the global virtual store.
    runtime_slots: Option<Arc<RuntimeSlots>>,
}

/// Bump when global slot paths or their cached encoding change. Existing
/// installs must relink before their workspace state can vouch for the tree.
pub const GLOBAL_VIRTUAL_STORE_LAYOUT_VERSION: u8 = 4;

impl VirtualStoreLayout {
    pub(crate) fn relocated(&self, root: PathBuf) -> Self {
        Self { package_store_dir: root, ..self.clone() }
    }

    pub(crate) fn engine_name(&self) -> Option<&str> {
        self.engine_name.as_deref()
    }

    pub(crate) fn env_hash(&self) -> Option<&str> {
        self.env_hash.as_deref()
    }

    /// Construct a layout that always uses the legacy
    /// `<root>/<flat-name>` shape, regardless of any
    /// `enable_global_virtual_store` setting on `Config`. Reserved
    /// for callers that must stay on the project-local flat layout
    /// even under GVS, today no production install path uses this
    /// directly.
    pub fn legacy(root: impl Into<PathBuf>, virtual_store_dir_max_length: usize) -> Self {
        VirtualStoreLayout {
            engine_name: None,
            env_hash: None,
            package_store_dir: root.into(),
            gvs_suffixes: None,
            virtual_store_dir_max_length,
            lockfile_dir: None,
            staging_token: new_staging_token(),
            runtime_slots: None,
        }
    }

    /// Directory the lockfile's relative paths resolve against, when
    /// the caller supplied one to [`Self::new`].
    #[must_use]
    pub fn lockfile_dir(&self) -> Option<&Path> {
        self.lockfile_dir.as_deref()
    }

    /// Attach a lockfile directory to a layout built by
    /// [`Self::legacy`], which has no lockfile context of its own.
    #[cfg(test)]
    pub(crate) fn with_lockfile_dir(mut self, lockfile_dir: impl Into<PathBuf>) -> Self {
        self.lockfile_dir = Some(lockfile_dir.into());
        self
    }

    /// Build the layout for one install.
    ///
    /// Returns a layout that's safe to pass by reference across rayon
    /// workers: every field is `Send + Sync` once constructed (the
    /// internal `HashMap<PackageKey, String>` doesn't mutate after
    /// `new`).
    ///
    /// `engine` is the install-wide fallback `ENGINE_NAME`-style
    /// string that [`pnpm_graph_hasher::engine_name`] produces;
    /// threaded in instead of recomputed inside so the value matches
    /// whatever the rest of the install (notably the side-effects
    /// cache key) uses. Snapshots that themselves pin Node via
    /// `engines.runtime` (carried in the lockfile as
    /// `dependencies.node: runtime:<version>`) override the fallback
    /// per-snapshot through `find_own_runtime_node_major`, the
    /// engine portion of the hash then tracks the Node that the
    /// bin linker would spawn for that pinning package's lifecycle
    /// scripts.
    ///
    /// `None` propagates straight into
    /// [`calc_graph_node_hash`](pnpm_graph_hasher::calc_graph_node_hash)'s `engine` parameter. `None` and
    /// `Some("")` produce *different* GVS hashes (the former omits
    /// the `engine` contribution, the latter hashes the empty string),
    /// so the call site must keep the `Option` shape rather than
    /// flattening to `unwrap_or("")`.
    ///
    /// `allow_build_policy` drives engine-agnostic gating. When
    /// `Some`, the constructor walks `snapshots` once to collect
    /// every key whose `(name, version)` passes
    /// [`AllowBuildPolicy::check`] returning `Some(true)`, then expands
    /// that set to every transitive parent. Pure-JS subgraphs hash with
    /// `engine = null` so their GVS directories survive Node.js
    /// upgrades. When `None`, every snapshot keeps the engine in
    /// its hash payload.
    ///
    /// `lockfile_dir` scopes the slots of snapshots resolved from a
    /// local directory to the project that owns them: a directory
    /// resolution is a lockfile-relative path with no integrity, so
    /// `file:dep` otherwise hashes identically in every project that
    /// depends on a directory of that name, and they all link to
    /// whichever project installed first. `None` leaves them on that
    /// shared slot, which is only safe for a lockfile known to have no
    /// directory resolutions.
    pub fn new(
        config: &Config,
        engine: Option<&str>,
        snapshots: Option<&HashMap<PackageKey, SnapshotEntry>>,
        packages: Option<&HashMap<PackageKey, PackageMetadata>>,
        allow_build_policy: Option<&AllowBuildPolicy>,
        lockfile_dir: Option<&Path>,
    ) -> Self {
        Self::for_architectures(
            config,
            engine,
            snapshots,
            packages,
            allow_build_policy,
            lockfile_dir,
            config.supported_architectures.as_ref(),
        )
    }

    /// [`Self::new`] for an install whose supported architectures differ
    /// from the config's, as `--os`, `--cpu` and `--libc` make them. They
    /// select the archive of each `variations` resolution, whose integrity
    /// identifies its slot.
    #[must_use]
    pub fn for_architectures(
        config: &Config,
        engine: Option<&str>,
        snapshots: Option<&HashMap<PackageKey, SnapshotEntry>>,
        packages: Option<&HashMap<PackageKey, PackageMetadata>>,
        allow_build_policy: Option<&AllowBuildPolicy>,
        lockfile_dir: Option<&Path>,
        supported_architectures: Option<&SupportedArchitectures>,
    ) -> Self {
        let package_store_dir = config.virtual_store_dir().to_path_buf();
        let virtual_store_dir_max_length =
            usize::try_from(config.virtual_store_dir_max_length).unwrap_or(usize::MAX);
        let cache_key = SideEffectsCacheKey::from_config(config);
        if !config.enable_global_virtual_store {
            let platform = selected_platform(supported_architectures);
            let runtime_slots = RuntimeSlots::of(
                &config.global_virtual_store_dir,
                snapshots.map(|snapshots| runtime_slots::HashInputs {
                    snapshots,
                    packages,
                    engine,
                    gating: BuildGating::of(config, allow_build_policy, &cache_key),
                    lockfile_dir,
                    platform: &platform,
                }),
            );
            return VirtualStoreLayout {
                engine_name: engine.map(str::to_owned),
                env_hash: cache_key.env_hash.clone(),
                package_store_dir,
                gvs_suffixes: None,
                virtual_store_dir_max_length,
                lockfile_dir: lockfile_dir.map(Path::to_path_buf),
                staging_token: new_staging_token(),
                runtime_slots: Some(Arc::new(runtime_slots)),
            };
        }
        Self::global(
            package_store_dir,
            virtual_store_dir_max_length,
            engine,
            snapshots,
            packages,
            BuildGating::of(config, allow_build_policy, &cache_key),
            lockfile_dir,
            &selected_platform(supported_architectures),
        )
    }

    /// [`Self::for_architectures`], with the derived suffix map cached on
    /// disk.
    ///
    /// Only the restore path uses it. A caller whose lockfile the
    /// install is about to rewrite gains nothing from an entry it will
    /// immediately invalidate.
    ///
    /// The cache module below documents what the key covers and what
    /// the loader refuses to trust.
    #[must_use]
    pub fn new_cached(
        config: &Config,
        engine: Option<&str>,
        snapshots: Option<&HashMap<PackageKey, SnapshotEntry>>,
        packages: Option<&HashMap<PackageKey, PackageMetadata>>,
        allow_build_policy: Option<&AllowBuildPolicy>,
        lockfile_dir: Option<&Path>,
        supported_architectures: Option<&SupportedArchitectures>,
    ) -> Self {
        let Some(snapshots) = snapshots.filter(|_| config.enable_global_virtual_store) else {
            return Self::for_architectures(
                config,
                engine,
                snapshots,
                packages,
                allow_build_policy,
                lockfile_dir,
                supported_architectures,
            );
        };
        let platform = selected_platform(supported_architectures);
        let cache_key = SideEffectsCacheKey::from_config(config);
        let mut hasher = GvsHasher::new(
            snapshots,
            packages,
            engine,
            BuildGating::of(config, allow_build_policy, &cache_key),
            lockfile_dir,
            &platform,
        );
        let fingerprint = hasher.fingerprint(snapshots);
        let cache_file = lockfile_dir.map(|lockfile_dir| gvs_layout_cache::CacheFile {
            cache_dir: &config.cache_dir,
            lockfile_dir,
            fingerprint: &fingerprint,
        });
        let expected = gvs_layout_cache::Expected { snapshots, packages };
        if let Some(gvs_suffixes) = load_cached_suffixes(cache_file, expected) {
            return Self::with_cached_suffixes(config, engine, gvs_suffixes, lockfile_dir);
        }
        let gvs_suffixes = hasher.suffixes(snapshots);
        if let Some(cache_file) = cache_file {
            gvs_layout_cache::store(cache_file, &gvs_suffixes);
        }
        Self::with_cached_suffixes(config, engine, gvs_suffixes, lockfile_dir)
    }

    fn with_cached_suffixes(
        config: &Config,
        engine: Option<&str>,
        gvs_suffixes: HashMap<PackageKey, String>,
        lockfile_dir: Option<&Path>,
    ) -> Self {
        VirtualStoreLayout {
            engine_name: engine.map(str::to_owned),
            env_hash: SideEffectsCacheKey::from_config(config).env_hash,
            package_store_dir: config.global_virtual_store_dir.clone(),
            gvs_suffixes: Some(Arc::new(gvs_suffixes)),
            virtual_store_dir_max_length: usize::try_from(config.virtual_store_dir_max_length)
                .unwrap_or(usize::MAX),
            lockfile_dir: lockfile_dir.map(Path::to_path_buf),
            staging_token: new_staging_token(),
            runtime_slots: None,
        }
    }

    /// Build a GVS-shaped layout rooted at `package_store_dir`,
    /// regardless of `Config::enable_global_virtual_store`. This is the
    /// body of [`Self::new`]'s GVS branch; the macOS directory-clone
    /// materialization cache
    /// ([`crate::DirCloneCache`](crate::dir_clone_cache::DirCloneCache))
    /// also constructs through it so its canonical slots land on
    /// exactly the paths a GVS-enabled install would use, letting the
    /// two modes share one set of materialized packages under
    /// `<store_dir>/links`.
    ///
    /// `platform` selects the archive of each `variations` resolution,
    /// whose integrity identifies its slot.
    #[expect(
        clippy::too_many_arguments,
        reason = "each input changes the slot paths the layout computes"
    )]
    pub fn global<'g>(
        package_store_dir: PathBuf,
        virtual_store_dir_max_length: usize,
        engine: Option<&'g str>,
        snapshots: Option<&HashMap<PackageKey, SnapshotEntry>>,
        packages: Option<&'g HashMap<PackageKey, PackageMetadata>>,
        gating: BuildGating<'g>,
        lockfile_dir: Option<&'g Path>,
        platform: &PlatformSelector,
    ) -> Self {
        let env_hash = gating.cache_key.env_hash.clone();
        let Some(snapshots) = snapshots else {
            return VirtualStoreLayout {
                engine_name: engine.map(str::to_owned),
                env_hash,
                package_store_dir,
                gvs_suffixes: Some(Arc::default()),
                virtual_store_dir_max_length,
                lockfile_dir: lockfile_dir.map(Path::to_path_buf),
                staging_token: new_staging_token(),
                runtime_slots: None,
            };
        };
        let mut hasher =
            GvsHasher::new(snapshots, packages, engine, gating, lockfile_dir, platform);
        VirtualStoreLayout {
            engine_name: engine.map(str::to_owned),
            env_hash,
            package_store_dir,
            gvs_suffixes: Some(Arc::new(hasher.suffixes(snapshots))),
            virtual_store_dir_max_length,
            lockfile_dir: lockfile_dir.map(Path::to_path_buf),
            staging_token: new_staging_token(),
            runtime_slots: None,
        }
    }

    /// Root of the layout, the directory that contains every per-
    /// snapshot subdirectory. Exposed so callers that need to pass a
    /// path to existing helpers (e.g. the
    /// [`pnpm_modules_yaml::Modules`] writer, which records
    /// [`Config::virtual_store_dir`]) have one source of truth.
    #[must_use]
    pub fn package_store_dir(&self) -> &Path {
        &self.package_store_dir
    }

    /// Whether this install is running in global-virtual-store mode.
    /// Mirrors `config.enable_global_virtual_store`, captured here so
    /// callers can ask the layout itself instead of having to keep a
    /// separate `&Config` reference for the boolean.
    #[must_use]
    pub fn enable_global_virtual_store(&self) -> bool {
        self.gvs_suffixes.is_some()
    }

    /// Whether the snapshot has a precomputed global virtual store suffix.
    #[must_use]
    pub(crate) fn has_hashed_slot(&self, key: &PackageKey) -> bool {
        self.gvs_suffixes
            .as_ref()
            .is_some_and(|suffixes| suffixes.contains_key(key))
    }

    /// Absolute directory that holds `node_modules/<name>` for one
    /// snapshot. Falls back to
    /// [`PkgNameVerPeer::to_virtual_store_name`](pnpm_lockfile::PkgNameVerPeer::to_virtual_store_name)
    /// when GVS is off, or when GVS is on but the key isn't in the
    /// precomputed map (which would indicate a bug; every snapshot
    /// the install touches must have been visited in
    /// [`Self::new`]; the fallback is defensive rather than expected
    /// to fire).
    #[must_use]
    pub fn slot_dir(&self, key: &PackageKey) -> PathBuf {
        if let Some(slot_dir) = self.runtime_slots
            .as_ref()
            .and_then(|runtime_slots| runtime_slots.slot_dir(key))
        {
            return slot_dir;
        }
        let suffix = match &self.gvs_suffixes {
            Some(map) => map
                .get(key)
                .cloned()
                .unwrap_or_else(|| key.to_virtual_store_name(self.virtual_store_dir_max_length)),
            None => key.to_virtual_store_name(self.virtual_store_dir_max_length),
        };
        // The flat non-GVS `to_virtual_store_name` fallback carries no
        // `/`, so it too can route through the GVS join (which then just
        // pushes it as a single component).
        join_global_virtual_store_path(self.package_store_dir.clone(), &suffix)
    }

    /// Whether `key`'s virtual-store slot is lexically contained within the store
    /// (and within the package directory in global-virtual-store mode).
    #[must_use]
    pub fn is_slot_contained(&self, key: &PackageKey) -> bool {
        let slot_dir = self.slot_dir(key);
        let store_dir = self.slot_store_dir(key);
        if !pnpm_fs::is_subdir(store_dir, &slot_dir) {
            return false;
        }
        if self.is_global_slot(key) {
            return is_gvs_slot_contained(store_dir.to_path_buf(), key, &slot_dir);
        }
        true
    }

    /// Whether the snapshot's slot is in the global virtual store, so
    /// other projects share it. Every slot is under
    /// [`Self::enable_global_virtual_store`], and a runtime's slot is in
    /// a project-local install too.
    #[must_use]
    pub(crate) fn is_global_slot(&self, key: &PackageKey) -> bool {
        self.enable_global_virtual_store() || self.runtime_slot_store_dir(key).is_some()
    }

    /// The directory that holds the snapshot's slot:
    /// [`Self::package_store_dir`], unless the slot is a runtime's in a
    /// project-local install.
    fn slot_store_dir(&self, key: &PackageKey) -> &Path {
        self.runtime_slot_store_dir(key).unwrap_or(&self.package_store_dir)
    }

    /// Whether `path` is in a directory this layout places slots in, so a
    /// link to it is one an install created.
    #[must_use]
    pub(crate) fn holds_slot_path(&self, path: &Path) -> bool {
        pnpm_fs::is_subdir(&self.package_store_dir, path)
            || self.runtime_slots
                .as_deref()
                .is_some_and(|runtime_slots| {
                    pnpm_fs::is_subdir(runtime_slots.global_virtual_store_dir(), path)
                })
    }

    fn runtime_slot_store_dir(&self, key: &PackageKey) -> Option<&Path> {
        self.runtime_slots
            .as_deref()
            .filter(|runtime_slots| runtime_slots.contains(key))
            .map(RuntimeSlots::global_virtual_store_dir)
    }
}

fn is_gvs_slot_contained(store_dir: PathBuf, key: &PackageKey, slot_dir: &Path) -> bool {
    let name = key.name.to_string();
    let prefix = if name.starts_with('@') { "" } else { "@/" };
    let package_dir = pnpm_fs::join_slash_separated_path(store_dir, &format!("{prefix}{name}"));
    if !pnpm_fs::is_subdir(&package_dir, slot_dir) {
        return false;
    }
    let parent_norm = pnpm_fs::lexical_normalize(&package_dir);
    let child_norm = pnpm_fs::lexical_normalize(slot_dir);
    let Ok(relative) = child_norm.strip_prefix(&parent_norm) else {
        return false;
    };
    let mut components = relative.components();
    let (
        Some(std::path::Component::Normal(version)),
        Some(std::path::Component::Normal(_hash)),
        None,
    ) = (components.next(), components.next(), components.next())
    else {
        return false;
    };
    is_single_gvs_path_component(&version.to_string_lossy())
}

/// Build a lockfile's layout keyed by
/// [`lockfile_engine_name`](crate::materialization_plan::lockfile_engine_name).
#[must_use]
pub fn virtual_store_layout_for_lockfile(
    config: &Config,
    lockfile: &Lockfile,
    allow_build_policy: Option<&AllowBuildPolicy>,
    lockfile_dir: Option<&Path>,
) -> VirtualStoreLayout {
    let engine = config.enable_global_virtual_store
        .then(|| crate::materialization_plan::lockfile_engine_name(config, &lockfile.importers))
        .flatten();
    VirtualStoreLayout::new(
        config,
        engine.as_deref(),
        lockfile.snapshots.as_ref(),
        lockfile.packages.as_ref(),
        allow_build_policy,
        lockfile_dir,
    )
}

/// Return the GVS directory containing every graph-hash slot for one snapshot.
/// This derives only the `<scope>/<name>/<version>` prefix and does not build or
/// hash the dependency graph. Returns `None` when lockfile data cannot form the
/// exact package-name and version components in that prefix.
#[must_use]
pub fn global_virtual_store_version_dir(
    package_store_dir: &Path,
    snapshot_key: &PackageKey,
    metadata: Option<&PackageMetadata>,
) -> Option<PathBuf> {
    let name = snapshot_key.name.to_string();
    let version = gvs_version_segment(metadata, &snapshot_key.suffix);
    if !pnpm_package_name::is_valid_dependency_alias(&name)
        || !is_single_gvs_path_component(&version)
    {
        return None;
    }
    let candidate_slot = join_global_virtual_store_path(
        package_store_dir.to_path_buf(),
        &format_global_virtual_store_path(&name, &version, "candidate"),
    );
    if !pnpm_fs::is_subdir(package_store_dir, &candidate_slot) {
        return None;
    }
    candidate_slot.parent().map(Path::to_path_buf)
}

/// Map each injected `file:` project to the virtual-store package
/// directories its copies were materialized at.
///
/// Key: the `file:` path from the snapshot key, lockfile-relative,
/// which for an injected workspace project is exactly its importer id
/// (`comp2`, `packages/foo`, ...). Value: every peer-variant slot's
/// package directory (`node_modules/.pnpm/<slot>/node_modules/<name>`),
/// relative to `lockfile_dir` when the slot lives under it (a
/// global-virtual-store slot outside the project stays absolute).
///
/// This is the `.modules.yaml` `injectedDeps` payload pnpm v11 wrote
/// from `projectsWithTargetDirs`. Consumers use it to propagate
/// post-install changes of an injected project into every materialized
/// copy. Bit's build task, for one, hard-links compiled artifacts
/// into each copy via this map and silently links nothing when the
/// field is missing.
///
/// Skipped snapshots have no slot on disk, so they are left out. Only
/// **directory**-resolution `file:` snapshots participate: v11's map
/// came from `projectsWithTargetDirs` (injected workspace projects),
/// so a `file:` *tarball* dep (whose extracted copy is not a mirror
/// of any source directory) is excluded to keep the field's meaning
/// identical.
///
/// Under `nodeLinker: hoisted` there is no virtual store, the
/// injected copies live wherever the hoisted walker placed them.
/// Pass the walker's `hoisted_locations` (depPath → lockfile-relative
/// package dirs) as `hoisted_locations` and the targets are read from
/// it instead of the slot layout.
#[must_use]
pub fn collect_injected_deps(
    layout: &VirtualStoreLayout,
    lockfile_dir: &Path,
    entries: pnpm_lockfile::LockfileEntries<'_>,
    skipped: &crate::SkippedSnapshots,
    hoisted_locations: Option<&std::collections::BTreeMap<String, Vec<String>>>,
) -> std::collections::BTreeMap<String, Vec<String>> {
    let pnpm_lockfile::LockfileEntries { packages, snapshots } = entries;
    let mut injected: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    let Some(snapshots) = snapshots else { return injected };
    for key in snapshots.keys() {
        let VersionPart::File(path) = key.suffix.version() else { continue };
        if skipped.contains(key) {
            continue;
        }
        // `packages:` keys are peer-stripped; require a directory
        // resolution (an injected project copy, not a file: tarball).
        let is_directory = packages
            .and_then(|packages| packages.get(&key.without_peer()))
            .is_some_and(|meta| matches!(meta.resolution, LockfileResolution::Directory(_)));
        if !is_directory {
            continue;
        }
        let source = path.strip_prefix("./").unwrap_or(path);
        injected
            .entry(source.to_string())
            .or_default()
            .extend(injected_targets(layout, lockfile_dir, key, hoisted_locations));
    }
    // A source project whose every snapshot contributed no target
    // (e.g. hoisted entries the walker never placed) would round-trip
    // as an empty list; drop those.
    injected.retain(|_, targets| !targets.is_empty());
    // Sort each target list, `snapshots` is a `HashMap`, so insertion
    // order is nondeterministic and the manifest must be byte-stable
    // across installs.
    for targets in injected.values_mut() {
        targets.sort_unstable();
    }
    injected
}

/// Where one injected snapshot's copies live, as lockfile-relative
/// paths with POSIX separators on every platform.
fn injected_targets(
    layout: &VirtualStoreLayout,
    lockfile_dir: &Path,
    key: &PackageKey,
    hoisted_locations: Option<&std::collections::BTreeMap<String, Vec<String>>>,
) -> Vec<String> {
    // Hoisted linker: the walker already recorded every
    // lockfile-relative dir this depPath was placed at.
    if let Some(locations) = hoisted_locations {
        return locations
            .get(&key.to_string())
            .cloned()
            .unwrap_or_default();
    }
    // Isolated linker: one virtual-store slot per snapshot. The
    // separator normalization matches the `hoistedLocations` entries the
    // hoisted branch reuses (see `path_relative_to_lockfile_dir`).
    let target = pnpm_fs::join_slash_separated_path(
        layout.slot_dir(key).join("node_modules"),
        &key.name.to_string(),
    );
    let target = match target.strip_prefix(lockfile_dir) {
        Ok(relative) => relative.to_path_buf(),
        Err(_) => target,
    };
    vec![target.to_string_lossy().replace('\\', "/")]
}

/// Version segment of a snapshot's global-virtual-store path. Derives
/// the version as `pkgSnapshot.version ?? pkgInfo.version`, then feeds
/// it into the global-virtual-store path format. A registry-qualified
/// version (`<registryName>:<version>`) contributes only its version;
/// the registry name reaches the slot hash through the dep path.
///
/// A snapshot resolved from a local directory gets the fixed
/// [`LOCAL_DIRECTORY_SEGMENT`] instead: the lockfile records no version
/// for one, and the install path that resolves from manifests does know
/// the version, so anchoring the segment is what keeps a re-install on
/// the slot the first install created. Emitting the raw `file:<path>`
/// here would put a `:` (and embedded `/`) into the slot path,
/// rejected on Windows with `ERROR_INVALID_NAME`.
fn gvs_version_segment(metadata: Option<&PackageMetadata>, suffix: &PkgVerPeer) -> String {
    if is_local_directory(metadata, suffix) {
        return LOCAL_DIRECTORY_SEGMENT.to_string();
    }
    match metadata.and_then(|meta| meta.version.as_deref()) {
        Some(version) => version.to_string(),
        None => suffix
            .registry_version()
            .map(ToString::to_string)
            .unwrap_or_else(|| suffix.version().to_string()),
    }
}

fn is_single_gvs_path_component(value: &str) -> bool {
    pnpm_package_name::is_valid_package_version(value)
}

/// Stands in for the version of a snapshot resolved from a local
/// directory; see [`gvs_version_segment`].
const LOCAL_DIRECTORY_SEGMENT: &str = "directory";

/// Whether the snapshot is a package taken from a local directory, a
/// `file:` directory dependency or an injected workspace package.
///
/// Both the version segment and the node's identity in the dep graph
/// are derived from this one answer. Deciding it twice is what lets a snapshot take
/// the anchored segment while missing the scope, which is the collision
/// the scope exists to prevent.
///
/// Without a `packages:` entry the resolution is unavailable and the
/// snapshot key's `file:` version part is the only signal left. Reading
/// it as a directory is the safe way to be wrong: the slot stays scoped,
/// and the segment stays a legal path component (the raw `file:<path>`
/// carries a `:` and a `/`, which Windows rejects with
/// `ERROR_INVALID_NAME`).
fn is_local_directory(metadata: Option<&PackageMetadata>, suffix: &PkgVerPeer) -> bool {
    if let Some(metadata) = metadata {
        if matches!(metadata.resolution, LockfileResolution::Directory(_)) {
            return true;
        }
        if metadata.version.is_some() {
            return false;
        }
    }
    matches!(suffix.version(), VersionPart::File(_))
}

#[cfg(test)]
mod tests;

/// On-disk cache for the derived global-virtual-store suffix map.
///
/// The map (every snapshot's `<scope>/<name>/<version>/<hash>` slot
/// suffix) is a pure function of its inputs, so a run whose inputs are
/// unchanged loads it instead of deriving it. What that skips is the
/// recursive hash per snapshot; the dep graph is built either way,
/// because the key is derived from it.
///
/// Modelled on the lockfile-verification cache
/// (`<cache_dir>/lockfile-verified.jsonl`) and it lives next to it, in
/// `cache_dir`: derived state a run may always recompute, never
/// something an install depends on being there.
///
/// The key is [`GvsHasher::fingerprint`], a digest of the dep graph
/// the suffixes are derived from, plus the engine string, the
/// allow-build gating set, the project scope and a format version.
/// Deriving the key and the suffixes from the same in-hand values is
/// what keeps them in step; a key taken from a re-read of the lockfile
/// could describe a revision the suffixes did not come from.
mod gvs_layout_cache;

/// The platform a `variations` resolution selects an archive for: the one
/// the install's supported architectures name, or the host's.
pub(crate) fn selected_platform(
    supported_architectures: Option<&SupportedArchitectures>,
) -> PlatformSelector {
    crate::install_package_by_snapshot::runtime_platform_selector(supported_architectures)
}

/// [`gvs_layout_cache::load`], logging a hit.
fn load_cached_suffixes(
    cache_file: Option<gvs_layout_cache::CacheFile<'_>>,
    expected: gvs_layout_cache::Expected<'_>,
) -> Option<HashMap<PackageKey, String>> {
    let gvs_suffixes = gvs_layout_cache::load(cache_file?, expected)?;
    tracing::info!(
        target: "pnpm::install::phase",
        phase = "gvs.layout_cache_hit",
        entries = gvs_suffixes.len(),
        "phase complete",
    );
    Some(gvs_suffixes)
}
