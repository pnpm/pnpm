use crate::{
    CustomFetcherSession,
    SkippedSnapshots,
    VirtualStoreLayout,
};
use pnpm_cmd_shim::LinkBinsOptions;
use pnpm_config::{
    Config,
    NodeLinker,
    PackageImportMethod,
};
use pnpm_lockfile::{
    PackageKey,
    PkgName,
    SnapshotDepRef,
    SnapshotEntry,
};
use pnpm_network::ThrottledClient;
use pnpm_store_dir::{
    SharedReadonlyStoreIndex,
    SharedVerifiedFilesCache,
    StoreIndexWriter,
};
use pnpm_tarball::{
    MemCache,
    PrefetchedCasPaths,
    SharedReportedProgressKeys,
};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::AtomicU8,
    },
};

#[derive(Debug, Clone, Copy)]
pub struct PackageImportOptions<'a> {
    pub method: PackageImportMethod,
    /// Install-scoped dedupe state for `pnpm:package-import-method`.
    /// See the comment on `link_file::log_method_once` for why this
    /// is install-scoped rather than module-static.
    pub logged_methods: &'a AtomicU8,
    /// Install root, threaded into `pnpm:progress` `imported`'s
    /// `requester`. Same value as the `prefix` in
    /// [`pnpm_reporter::StageLog`].
    pub requester: &'a str,
    /// Mirrors [`Config::isolate_local_directory_imports`].
    pub isolate_mutable_sources: bool,
    /// The install's [`crate::ModulesSwapLock`]; see
    /// [`crate::ImportIndexedDirOpts::swap_lock`].
    pub swap_lock: Option<&'a crate::ModulesSwapLock>,
}

impl<'a> PackageImportOptions<'a> {
    #[must_use]
    pub fn from_config(
        config: &Config,
        logged_methods: &'a AtomicU8,
        requester: &'a str,
        swap_lock: Option<&'a crate::ModulesSwapLock>,
    ) -> Self {
        PackageImportOptions {
            method: config.package_import_method,
            logged_methods,
            requester,
            isolate_mutable_sources: config.isolate_local_directory_imports,
            swap_lock,
        }
    }

    /// The method a package's files are actually materialized with:
    ///
    /// - When a build or patch will still write them, or the source is a
    ///   mutable local directory this install must not share inodes with:
    ///   [`fn@crate::effective_import_method`].
    /// - For any other mutable local directory under the `auto` method:
    ///   `hardlink`, so an in-place edit of the source reaches the injected
    ///   copy, as pnpm v11's directory fetcher asks for.
    /// - Otherwise: [`Self::method`].
    #[must_use]
    pub fn method_for(&self, source_is_mutable: bool, needs_build: bool) -> PackageImportMethod {
        let needs_private_files =
            needs_build || (source_is_mutable && self.isolate_mutable_sources);
        if source_is_mutable && !needs_private_files && self.method == PackageImportMethod::Auto {
            return PackageImportMethod::Hardlink;
        }
        crate::effective_import_method(self.method, needs_private_files)
    }
}

#[derive(Clone, Copy)]
#[expect(clippy::struct_excessive_bools, reason = "facts about the source a slot imports from")]
pub struct SlotImportSource {
    /// Whether this package's file map points at mutable local source
    /// (a `file:` / [`pnpm_lockfile::LockfileResolution::Directory`]
    /// resolution) rather than immutable CAS entries. pnpm's `file:` is
    /// a copy taken at install time, unlike `link:`, which symlinks,
    /// so each install must refresh or verify the slot's files: the source
    /// can change without the lockfile changing, and the completion-marker
    /// short-circuit in [`fn@crate::import_indexed_dir`] would otherwise
    /// leave the previous install's copy in place forever.
    pub is_mutable: bool,
    /// Whether the mutable source above was there to read from. `false`
    /// for an injected workspace dependency whose `publishConfig.directory`
    /// its own `prepare` script has not (re)built yet, the directory
    /// fetch tolerates that and comes back with an empty file map. Forcing
    /// a reimport from that empty map, the way `is_mutable` normally does,
    /// would overwrite an already-materialized slot with nothing; this
    /// flag keeps that force conditional on the source actually being
    /// there. A source directory that exists but is genuinely empty still
    /// forces, since that reflects a real change. Meaningless (and left
    /// `true`) when `is_mutable` is `false`.
    pub source_exists: bool,
    /// Whether an existing slot contains a different immutable artifact
    /// under the same package key and must be replaced.
    pub force: bool,
    /// Whether the build phase places this package into its global virtual
    /// store slot. The link phase then creates only the slot's dependency
    /// links.
    pub awaits_build: bool,
    /// Whether a lifecycle script or a patch will still write this slot's
    /// files after the import. Such a slot must not share inodes with its
    /// source, so it imports with `clone-or-copy` unless
    /// [`PackageImportOptions::method`] is `copy`. See
    /// [`fn@crate::create_virtual_dir_by_snapshot::effective_import_method`].
    pub needs_build: bool,
}

#[derive(Clone, Copy)]
pub struct SnapshotDependencyLinks<'a> {
    pub package_key: &'a PackageKey,
    pub snapshot: &'a SnapshotEntry,
    /// Snapshots whose slots were not materialized on this host,
    /// platform-mismatched optionals, `--no-optional` exclusions, and
    /// swallowed optional fetch failures. `create_symlink_layout`
    /// uses this to skip dangling symlinks to absent slots: an
    /// uninstallable optional snapshot is never linked.
    pub skipped: &'a SkippedSnapshots,
    /// Whether links from the snapshot's `optionalDependencies` map
    /// participate in the slot layout.
    pub include_optional: bool,
    /// Child aliases that were linked by a previous install but are no
    /// longer in this snapshot's dependency set. Their stale symlinks
    /// are unlinked from the slot before the progress event fires, so
    /// a warm reinstall that drops a dependency (e.g. via an override)
    /// doesn't leave a dangling child behind. Empty for fresh packages
    /// and for survivors whose dependency set only changed by addition.
    pub removed_aliases: &'a [PkgName],
    /// Whether dependency links inside the slot should be created.
    /// `symlink: false` still imports the package itself but leaves its
    /// `node_modules` free of graph links for `PnP` resolution.
    pub symlink: bool,
}

/// The child links made in one slot, each with the package it points at.
pub type SlotChildren = HashMap<PkgName, SnapshotDepRef>;

/// The slots an install finished before its link phase. The package of each
/// is imported in full, and its children are linked.
///
/// They are placed before the lockfile tells which packages belong to a tool,
/// so every slot and every link target is in the project, even where
/// [`crate::VirtualStoreLayout::is_global_slot`] holds.
pub type PlacedSlots = HashMap<PackageKey, SlotChildren>;

#[derive(Clone, Copy)]
pub struct VirtualStoreLinkOptions<'a> {
    pub layout: &'a crate::VirtualStoreLayout,
    pub dir_clone_cache: Option<&'a crate::DirCloneCache<'a>>,
    pub symlink: bool,
    pub skipped: &'a SkippedSnapshots,
    pub include_optional: bool,
    pub placed_slots: Option<&'a PlacedSlots>,
}

#[derive(Clone, Copy)]
pub struct SnapshotFetchContext<'a> {
    pub http_client: &'a ThrottledClient,
    pub store_index: Option<&'a SharedReadonlyStoreIndex>,
    pub store_index_writer: Option<&'a Arc<StoreIndexWriter>>,
    /// Install-scoped batched cache lookup result. See
    /// [`pnpm_tarball::prefetch_cas_paths`].
    pub prefetched_cas_paths: Option<&'a PrefetchedCasPaths>,
    /// Install-scoped shared in-flight tarball cache. When present, the
    /// registry/tarball download routes through
    /// [`IngestTarballToStore::run_with_mem_cache`](pnpm_tarball::IngestTarballToStore::run_with_mem_cache) so it parks on (or
    /// reuses) a download already in flight or completed for the same
    /// URL, rather than racing a second fetch of the same bytes. Both
    /// background prefetchers feed it: the pnpr client's
    /// `TarballPrefetcher` (frozen materialization) and the
    /// fresh-resolve path's `PrefetchingResolver` (cold
    /// batch). `None` keeps the standalone `run_without_mem_cache`
    /// path for installs with no prefetcher (e.g. a plain
    /// `--frozen-lockfile` without pnpr).
    pub tarball_mem_cache: Option<&'a Arc<MemCache>>,
    /// Install-scoped package-status progress dedupe. Shared with the
    /// resolve-time prefetcher on the fresh path so the cold fallback
    /// does not double-count a package whose early prefetch already
    /// emitted `fetched` or `found_in_store`.
    pub progress_reported: Option<&'a SharedReportedProgressKeys>,
    /// Install-scoped `verifiedFilesCache` shared across every
    /// per-snapshot fetch. See `IngestTarballToStore::verified_files_cache`
    /// for the rationale.
    pub verified_files_cache: &'a SharedVerifiedFilesCache,
    /// Custom fetchers from the pnpmfile's `fetchers` export.
    /// Consulted before the built-in resolution-type dispatch; `None`
    /// when no pnpmfile exports fetchers.
    pub custom_fetcher_session: Option<&'a Arc<CustomFetcherSession>>,
}

#[derive(Clone, Copy)]
pub struct RegistryFetchContext<'a> {
    pub http_client: &'a ThrottledClient,
    pub config: &'a Config,
    pub store_index: Option<&'a SharedReadonlyStoreIndex>,
    pub store_index_writer: Option<&'a Arc<StoreIndexWriter>>,
    /// Install-scoped `verifiedFilesCache` shared across every
    /// per-package fetch. See `IngestTarballToStore::verified_files_cache`
    /// for the rationale.
    pub verified_files_cache: &'a SharedVerifiedFilesCache,
    /// Warm-cache prefetch result built once per install via
    /// [`pnpm_tarball::prefetch_cas_paths`], `cache_key →
    /// Arc<cas_paths>`. When `Some`, the
    /// `IngestTarballToStore::run_without_mem_cache` cache-lookup
    /// branch reads from here before falling back to the per-snapshot
    /// `SQLite` lookup, avoiding `Arc<Mutex<StoreIndex>>` contention on
    /// the resolve hot path.
    pub prefetched_cas_paths: Option<&'a pnpm_tarball::PrefetchedCasPaths>,
    pub tarball_mem_cache: &'a MemCache,
}

#[derive(Clone, Copy)]
pub struct ModuleLinkerContext<'a> {
    /// Install-scoped slot-directory mapping (GVS-aware). Every consumer
    /// that needs to know where a snapshot's slot is routes through it.
    pub layout: &'a VirtualStoreLayout,
    pub kind: NodeLinker,
    pub bin_options: &'a LinkBinsOptions,
}
