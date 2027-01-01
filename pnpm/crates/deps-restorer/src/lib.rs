#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

pub mod build_graph;
pub mod build_modules;
pub mod cas;
pub mod claimed_commands;
pub mod create_symlink_layout;
pub mod create_virtual_dir_by_snapshot;
pub mod create_virtual_store;
pub mod current_lockfile;
pub mod deps_graph;
pub mod dir_clone_cache;
pub mod hoist;
pub mod hoisted_dep_graph;
pub mod hoisting_limits;
pub mod import_indexed_dir;
pub mod importer_modules_dirs;
pub mod install_context;
pub mod install_frozen_lockfile;
pub mod install_package_by_snapshot;
pub mod install_package_from_registry;
pub mod installability;
pub mod link_bins;
pub mod link_file;
pub mod link_hoisted_modules;
pub mod link_root_component_members;
pub mod linking;
pub mod materialization_plan;
pub mod package_map;
pub mod pnp;
pub mod prune_direct_deps;
pub mod prune_stale_modules;
pub mod remove_quarantine;
pub mod report_direct_dependency_changes;
pub mod retry_config;
pub mod safe_join_modules_dir;
pub mod side_effects_cache_key;
pub mod store_init;
pub mod symlink_direct_dependencies;
pub mod symlink_package;
pub mod validate_lockfile_paths;
pub mod version_policy;
pub mod virtual_store_layout;

pub(crate) use pnpm_process as process;

pub use build_graph::*;
pub use build_modules::*;
pub use build_options::{
    BuildCacheContext,
    BuildCacheStore,
    BuildGraphInputs,
    BuildLayout,
    BuildProgress,
    BuildScriptOptions,
    BuildSnapshotInputs,
    BuiltSideEffects,
    CachedSideEffects,
    CapturedBuildSideEffects,
    PatchedEngineCheck,
    ScriptPath,
};
pub use build_scope::{
    BuildScope,
    KeptCopies,
};
pub use claimed_commands::ClaimedCommands;
pub use create_symlink_layout::*;
pub use create_virtual_dir_by_snapshot::*;
pub use create_virtual_store::*;
pub use current_lockfile::*;
pub use custom_fetcher::{
    CustomFetcherSession,
    ResolvedTarballMetadata,
};
pub use deps_graph::*;
pub use dir_clone_cache::*;
pub use frozen_install_options::{
    FrozenInstallDrivers,
    FrozenInstallSeed,
    FrozenLockfileInputs,
    FrozenPlatformOptions,
    FrozenProjectInputs,
    FrozenVerificationPolicies,
    PriorMaterialization,
    SharedFetchCaches,
};
pub use hoist::*;
pub use hoisted_dep_graph::*;
pub use hoisting_limits::*;
pub use import_indexed_dir::*;
pub use importer_modules_dirs::ImporterModulesDirs;
pub use install_context::*;
pub use install_frozen_lockfile::*;
pub use install_options::{
    DirectLinkPolicy,
    ImporterDependencyGraph,
    ImporterLinkContext,
    LatestVersions,
    SkipSetClosure,
    SnapshotSelection,
    VirtualStoreFetchInputs,
};
pub use install_package_by_snapshot::*;
pub use install_package_from_registry::*;
pub use installability::*;
pub use installed_hoisted_state::InstalledHoistedState;
pub use link_bins::*;
pub use link_file::*;
pub use link_hoisted_modules::*;
pub use link_root_component_members::*;
pub use materialization_options::{
    ModuleLinkerContext,
    PackageImportOptions,
    PlacedSlots,
    RegistryFetchContext,
    SlotChildren,
    SlotImportSource,
    SnapshotDependencyLinks,
    SnapshotFetchContext,
    VirtualStoreLinkOptions,
};
pub use modules_swap_lock::ModulesSwapLock;
pub use package_map::*;
pub use phase_options::{
    BuildPhaseCache,
    BuildPhaseDirectories,
    BuildPhaseGraph,
    BuildPhasePolicy,
    ExtraneousEntries,
    HoistedLinkGraph,
    HoistedProjects,
    LinkLockfiles,
    LinkPackageData,
    LinkProjects,
    PresentBuilds,
    PriorHoistedState,
    PriorLinkState,
    PruneTreeOptions,
};
pub use pnp::*;
pub use pnpm_crate_tool::FrozenStoreNeedsBuildError;
pub use pnpm_workspace_task_scheduler::{
    GraphSequencerResult,
    PathNode,
    graph_sequencer,
};
pub use prune_direct_deps::*;
pub use prune_stale_modules::*;
pub use remote_cache_options::{
    ArtifactSignerSettings,
    ArtifactStoreOptions,
    artifact_signer_settings,
    artifact_store_options,
};
pub use safe_join_modules_dir::*;
pub use side_effects_cache_key::{
    SideEffectsCacheKey,
    SideEffectsCacheKeyError,
};
pub use symlink_direct_dependencies::*;
pub use symlink_package::*;
pub use validate_lockfile_paths::*;
pub use version_policy::*;
pub use virtual_store_layout::*;

mod archive_links;
mod custom_fetcher;
mod installed_hoisted_state;
mod link_pool;
mod prune_extraneous_deps;
mod remote_cache_options;
mod rewrite_links;
mod shared_side_effects;
mod shared_slot_files;
mod slot_links;
mod slot_marker;

/// The file older pnpm versions put in a global virtual store package
/// directory that awaited its build. Imports leave it out when they compare
/// a directory with the files it should hold.
pub const NEEDS_BUILD_MARKER: &str = ".pnpm-needs-build";

/// Cargo's checksum manifest of a vendored package directory. The Cargo
/// installer imports it with the package's files, and
/// [`import_indexed_dir()`] places it last, as the import's completion
/// marker.
pub const CARGO_CHECKSUM_FILE: &str = ".cargo-checksum.json";

pub fn store_index_key_for_resolution(
    resolution: &pnpm_lockfile::LockfileResolution,
    pkg_id: &str,
    built: bool,
) -> Option<String> {
    match resolution {
        pnpm_lockfile::LockfileResolution::Tarball(tarball) => {
            Some(pnpm_store_dir::pick_store_index_key(
                tarball.integrity
                    .as_ref()
                    .map(ToString::to_string)
                    .as_deref(),
                tarball.is_git_hosted(),
                pkg_id,
                built,
            ))
        }
        pnpm_lockfile::LockfileResolution::Git(_) => {
            Some(pnpm_store_dir::git_hosted_store_index_key(pkg_id, built))
        }
        _ => resolution
            .integrity()
            .map(|integrity| pnpm_store_dir::store_index_key(&integrity.to_string(), pkg_id)),
    }
}

#[must_use]
pub fn snapshot_has_patch(snapshot_key: &pnpm_lockfile::PackageKey) -> bool {
    dep_path_has_patch(&snapshot_key.to_string())
}

pub(crate) fn dep_path_has_patch(dep_path: &str) -> bool {
    pnpm_deps_path::index_of_dep_path_suffix(dep_path).patch_hash_index.is_some()
}

/// Whether the calling thread is inside a multi-thread tokio runtime, the
/// only one on which `block_in_place` works. The `current_thread` runtime
/// that `#[tokio::test]` defaults to panics on it.
#[must_use]
pub fn on_multi_thread_runtime() -> bool {
    tokio::runtime::Handle::try_current()
        .is_ok_and(|handle| handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread)
}

/// Run `work`, which blocks its thread, from inside an `async fn`. On the
/// multi-thread runtime, `block_in_place` moves the worker's other futures
/// to another worker so async progress continues. Elsewhere `work` runs
/// as a plain call.
pub fn block_in_place_if_multi_thread<Output>(work: impl FnOnce() -> Output) -> Output {
    if on_multi_thread_runtime() { tokio::task::block_in_place(work) } else { work() }
}

const MAX_SCRIPT_THREADS: usize = 256;

#[must_use]
pub fn script_thread_count(child_concurrency: u32, max_work_items: usize) -> usize {
    usize::try_from(child_concurrency)
        .unwrap_or(usize::MAX)
        .max(1)
        .min(max_work_items.max(1))
        .min(MAX_SCRIPT_THREADS)
}

/// Whether this install writes `node_modules/.package-map.json`.
///
/// Hoisted installs answer the same question through
/// [`should_write_hoisted_package_map`], because they write the map
/// from their own linker.
#[must_use]
pub fn should_write_package_map(
    config: &pnpm_config::Config,
    node_linker: pnpm_config::NodeLinker,
) -> bool {
    config.node_package_map_mode.writes()
        && node_linker == pnpm_config::NodeLinker::Isolated
        && !config.virtual_store_only
}

/// [`should_write_package_map`] for the hoisted linker, which builds
/// the map from the real `node_modules` layout rather than the virtual
/// store and so has a writer of its own.
#[must_use]
pub fn should_write_hoisted_package_map(config: &pnpm_config::Config) -> bool {
    config.node_package_map_mode.writes() && !config.virtual_store_only
}

mod build_options;
mod build_scope;

mod materialization_options;
mod modules_swap_lock;

mod frozen_install_options;

mod install_options;

mod phase_options;
