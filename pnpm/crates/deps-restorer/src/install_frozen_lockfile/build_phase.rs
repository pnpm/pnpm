//! Running package build scripts once the tree is materialized.

use crate::{
    BuildModules,
    BuildModulesError,
    SkippedSnapshots,
    symlink_direct_dependencies::importer_root_dir,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_cmd_shim::LinkBinsError;
use pnpm_config::Config;
use pnpm_lockfile::{
    Lockfile,
    PackageKey,
    PackageMetadata,
    PlatformSelector,
    SnapshotEntry,
};
use pnpm_patching::{
    ExtendedPatchInfo,
    PatchKeyConflictError,
    ResolvePatchedDependenciesError,
    get_patch_info,
};
use pnpm_reporter::{
    IgnoredScriptsLog,
    LogEvent,
    LogLevel,
    Reporter,
};
use std::collections::HashMap;

mod loaded;
mod post_build_bins;

#[cfg(test)]
mod tests;

/// Error type of [`crate::run_build_phase`] and [`crate::install_frozen_lockfile::build_phase::resolve_snapshot_patches`].
///
/// Each variant is `#[diagnostic(transparent)]` so the surfaced
/// `ERR_PNPM_*` code comes from the wrapped error, the two install
/// paths embed this in their own error enums (also transparently), so
/// a failed build reports identically regardless of which path ran it.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum BuildPhaseError {
    #[display("Failed to refresh CAS command shims: {_0}")]
    #[diagnostic(code(ERR_PNPM_CAS_BINS))]
    CasBins(#[error(source)] std::io::Error),
    /// `patchedDependencies` couldn't be resolved from
    /// `pnpm-workspace.yaml`.
    #[diagnostic(transparent)]
    ResolvePatchedDependencies(#[error(source)] ResolvePatchedDependenciesError),

    /// Surfaces `ERR_PNPM_PATCH_KEY_CONFLICT` when more
    /// than one configured version range matches a snapshot. Refuses
    /// to silently pick one, the user must add an exact-version
    /// entry to disambiguate.
    #[diagnostic(transparent)]
    PatchKeyConflict(#[error(source)] PatchKeyConflictError),

    /// A lifecycle script (`preinstall` / `install` / `postinstall`)
    /// failed, or the build phase hit an I/O / frozen-store error.
    #[diagnostic(transparent)]
    BuildModules(#[error(source)] BuildModulesError),

    /// Surfaces a failure from the post-`BuildModules` per-importer
    /// top-level bin link. This pass mixes direct + publicly-hoisted
    /// candidates so `pnpm_cmd_shim::pick_winner` (private)'s
    /// [`pnpm_cmd_shim::BinOrigin::Direct`] tier resolves
    /// conflicts in a single call (pnpm/pacquet#342). The failure
    /// surface is the project-tree top-level
    /// `<importer>/node_modules/.bin`.
    #[diagnostic(transparent)]
    TopLevelBinLink(#[error(source)] LinkBinsError),
    /// A dependency's local bin directory could not be refreshed after a build.
    #[diagnostic(transparent)]
    DependencyBinLink(#[error(source)] crate::LinkVirtualStoreBinsError),
}

/// Resolve `pnpm-workspace.yaml`'s `patchedDependencies` into a
/// per-snapshot map keyed by the peer-stripped [`PackageKey`].
///
/// Yields `None` when nothing is configured (no yaml, no key, or empty
/// map) or when there are no snapshots; an empty map when patches exist
/// but match nothing in the current install. Computed from pacquet's
/// lockfile-driven flow: the patch hashes are resolved after the
/// lockfile is built/loaded rather than during resolution.
pub fn resolve_snapshot_patches(
    config: &Config,
    pre_resolved: Option<&pnpm_patching::PatchGroupRecord>,
    snapshots: Option<&HashMap<PackageKey, SnapshotEntry>>,
    packages: Option<&HashMap<PackageKey, PackageMetadata>>,
) -> Result<Option<HashMap<PackageKey, ExtendedPatchInfo>>, BuildPhaseError> {
    // Reuse the caller's grouped record when it already resolved it (the
    // fresh-lockfile path builds it to feed the resolver), so the patch
    // files aren't re-hashed; otherwise resolve it once here (frozen path).
    let resolved_owned = match pre_resolved {
        Some(_) => None,
        None => config
            .resolved_patched_dependencies()
            .map_err(BuildPhaseError::ResolvePatchedDependencies)?,
    };
    let patch_groups = pre_resolved.or(resolved_owned.as_ref());
    let patches = match (patch_groups, snapshots) {
        (Some(groups), Some(snaps)) => {
            let mut map = HashMap::new();
            for key in snaps.keys() {
                let metadata_key = key.without_peer();
                let (name, version) =
                    pnpm_lockfile::name_version_from_package_key(&metadata_key, packages);
                // Propagate `ERR_PNPM_PATCH_KEY_CONFLICT` rather than
                // silently skipping the snapshot. Failing here makes the
                // user add an exact-version entry to disambiguate.
                if let Some(info) = get_patch_info(Some(groups), &name, &version)
                    .map_err(BuildPhaseError::PatchKeyConflict)?
                {
                    map.insert(metadata_key, info.clone());
                }
            }
            Some(map)
        }
        _ => None,
    };
    Ok(patches)
}

/// Inputs to [`crate::run_build_phase`]. Bundled so both install paths
/// ([`crate::install_frozen_lockfile::InstallFrozenLockfile::run`] and the fresh-lockfile path) can
/// drive the shared lifecycle-script + post-build top-level bin link
/// without a long positional argument list.
pub struct BuildPhaseInputs<'a> {
    pub cache: crate::BuildPhaseCache<'a>,
    pub directories: crate::BuildPhaseDirectories<'a>,
    pub graph: crate::BuildPhaseGraph<'a>,
    pub policy: crate::BuildPhasePolicy<'a>,
    pub extra_env: &'a HashMap<String, String>,
    pub skipped: &'a SkippedSnapshots,
    pub pending_bins: Option<&'a crate::linking::PendingBinLinks>,
    /// The platforms the install links, with the CLI's overrides.
    pub supported_architectures: Option<&'a pnpm_package_is_installable::SupportedArchitectures>,
}

/// Run dependency lifecycle scripts, report ignored builds, and
/// re-link top-level bins, the shared tail both install paths run
/// after the virtual store is materialized.
///
/// Runs a single `buildModules` + `pnpm:ignored-scripts` emit +
/// `linkBinsOfImporter` sequence. Always emits the `IgnoredScripts`
/// event (with an empty list when nothing was ignored) so the reporter
/// renders a consistent state.
pub fn run_build_phase<Reporter: self::Reporter>(
    inputs: &BuildPhaseInputs,
) -> Result<crate::BuildModulesOutput, BuildPhaseError> {
    let config = inputs.policy.config;
    let patches = resolve_snapshot_patches(
        config,
        inputs.policy.patch_groups,
        inputs.graph.snapshots,
        inputs.graph.packages,
    )?;
    let shared_side_effects_publisher =
        crate::shared_side_effects::shared_side_effects_publisher(config, inputs.graph.importers);

    let bin_state = crate::build_options::BuildBinState::default();
    // `nodeLinker: hoisted` has no virtual store, so `virtual_store_only`
    // materialized no package directories to patch or build.
    let build_output = if inputs.directories.is_hoisted && config.virtual_store_only {
        crate::BuildModulesOutput::default()
    } else {
        build_or_defer::<Reporter>(
            inputs,
            patches.as_ref(),
            shared_side_effects_publisher.as_ref(),
            &bin_state,
        )?
    };

    // Always emit the `pnpm:ignored-scripts` event with the package
    // names, unconditionally, so structured / NDJSON consumers always
    // see the list. The event
    // carries `strict_dep_builds` (the final, post-`updateConfig` value
    // the strict-failure check also reads) so the default reporter can
    // suppress the rendered warning box under strict mode (where the
    // install fails with `ERR_PNPM_IGNORED_BUILDS` and the box would only
    // duplicate the error) without a stale reporter-side flag. The
    // display is gated on `!strictDepBuilds`; the strict path throws.
    Reporter::emit(&LogEvent::IgnoredScripts(IgnoredScriptsLog {
        level: LogLevel::Debug,
        package_names: build_output.ignored_builds.clone(),
        strict_dep_builds: config.strict_dep_builds,
    }));

    finish_bin_links(inputs, &build_output, &bin_state)?;
    Ok(build_output)
}

fn finish_bin_links(
    inputs: &BuildPhaseInputs<'_>,
    build_output: &crate::BuildModulesOutput,
    bin_state: &crate::build_options::BuildBinState,
) -> Result<(), BuildPhaseError> {
    let config = inputs.policy.config;
    // `virtual_store_only` links no importer bins, so there is nothing
    // for the pass below to re-resolve. Dependency *build* scripts still
    // ran above, only the importer-facing linking stops, matching
    // `pnpm fetch`.
    if config.virtual_store_only {
        return Ok(());
    }

    if config.node_linker == pnpm_config::NodeLinker::Loaded {
        loaded::finish_cas_bin_links(inputs, build_output, bin_state)?;
        return Ok(());
    }
    finish_dependency_bin_links(inputs, build_output, bin_state)?;
    post_build_bins::finish_importer_top_level_bins(
        inputs,
        build_output.mutated_slots,
        &bin_state.refreshed_hoisted_bins,
    )
}

fn finish_dependency_bin_links(
    inputs: &BuildPhaseInputs<'_>,
    build_output: &crate::BuildModulesOutput,
    bin_state: &crate::build_options::BuildBinState,
) -> Result<(), BuildPhaseError> {
    link_held_back_bins(inputs)?;
    if build_output.mutated_slots {
        post_build_bins::relink_dependency_bins(
            inputs,
            &build_output.mutated_snapshot_keys,
            &bin_state.refreshed_hoisted_bins,
        )?;
    }
    Ok(())
}

/// No rebuild or patch was asked for, and every installed snapshot is known
/// not to require a build.
fn nothing_to_build(
    inputs: &BuildPhaseInputs<'_>,
    patches: Option<&HashMap<PackageKey, ExtendedPatchInfo>>,
) -> bool {
    inputs.policy.rebuild.is_none()
        && patches.is_none_or(HashMap::is_empty)
        && inputs.graph.snapshots.is_none_or(|snapshots| {
            snapshots
                .keys()
                .filter(|snapshot_key| !inputs.skipped.contains(snapshot_key))
                .all(|snapshot_key| {
                    !inputs.cache.requires_build_by_snapshot
                        .get(snapshot_key)
                        .copied()
                        .unwrap_or(true)
                })
        })
}

fn build_or_defer<Reporter: self::Reporter>(
    inputs: &BuildPhaseInputs<'_>,
    patches: Option<&HashMap<PackageKey, ExtendedPatchInfo>>,
    shared_side_effects_publisher: Option<&crate::shared_side_effects::SharedSideEffectsPublisher>,
    bin_state: &crate::build_options::BuildBinState,
) -> Result<crate::BuildModulesOutput, BuildPhaseError> {
    let config = inputs.policy.config;
    // BuildModules walks per-snapshot package directories and runs
    // `preinstall` / `install` / `postinstall` lifecycle scripts.
    // Under isolated, the directories live under the virtual-store slot
    // layout; under hoisted, they live at the project-tree paths the
    // walker assigned, threaded in via `pkg_roots_by_key`.
    let can_defer_without_build_modules = config.ignore_scripts
        && inputs.policy.rebuild.is_none()
        && patches.is_none_or(HashMap::is_empty)
        && (!config.side_effects_cache_read() || inputs.cache.maps_by_snapshot.is_empty());
    seed_hoisted_bins(inputs, bin_state);
    let build_output = if can_defer_without_build_modules {
        let newly_deferred = inputs.graph.materialized_snapshots
            .iter()
            .filter(|snapshot_key| !inputs.skipped.contains(snapshot_key))
            .filter_map(|snapshot_key| {
                inputs.cache.requires_build_by_snapshot.get_key_value(snapshot_key)
            });
        crate::BuildModulesOutput {
            ignored_builds: Vec::new(),
            deferred_builds: crate::build_modules::deferred_builds(newly_deferred, true),
            mutated_slots: false,
            mutated_snapshot_keys: std::collections::HashSet::default(),
        }
    } else if nothing_to_build(inputs, patches) {
        crate::BuildModulesOutput::default()
    } else {
        let variations_platform = crate::runtime_platform_selector(inputs.supported_architectures);
        build_modules(inputs, patches, (shared_side_effects_publisher, &variations_platform))
            .run_with_bin_state::<Reporter>(bin_state)
            .map_err(BuildPhaseError::BuildModules)?
    };

    Ok(build_output)
}

fn seed_hoisted_bins(
    inputs: &BuildPhaseInputs<'_>,
    bin_state: &crate::build_options::BuildBinState,
) {
    let Some(pending) = inputs.pending_bins else { return };
    bin_state.refreshed_hoisted_bins.seed(&pending.hoisted_bin_sources);
    bin_state.refreshed_hoisted_bins.seed_private_hoist(
        inputs.policy.config.install_state_dir.join("node_modules"),
        &pending.privately_hoisted_bins,
    );
}

/// The lockfile graph `inputs` builds over, with the patches it applies and
/// the platforms its cache keys select each archive for.
fn build_graph_inputs<'a>(
    inputs: &'a BuildPhaseInputs<'a>,
    patches: Option<&'a HashMap<PackageKey, ExtendedPatchInfo>>,
    variations_platform: &'a PlatformSelector,
) -> crate::BuildGraphInputs<'a> {
    crate::BuildGraphInputs {
        snapshots: inputs.graph.snapshots,
        packages: inputs.graph.packages,
        patches,
        requires_build_by_snapshot: Some(inputs.cache.requires_build_by_snapshot),
        importers: inputs.graph.importers,
        dependency_groups: (!inputs.directories.is_hoisted).then_some(
            inputs.graph.dependency_groups,
        ),
        build_scope: inputs.graph.build_scope,
        kept_copies: inputs.graph.kept_copies,
        variations_platform: Some(variations_platform),
    }
}

fn build_modules<'a>(
    inputs: &'a BuildPhaseInputs<'a>,
    patches: Option<&'a HashMap<PackageKey, ExtendedPatchInfo>>,
    (shared_side_effects_publisher, variations_platform): (
        Option<&'a crate::shared_side_effects::SharedSideEffectsPublisher>,
        &'a PlatformSelector,
    ),
) -> BuildModules<'a> {
    let config = inputs.policy.config;
    BuildModules {
        cache: build_cache(inputs, shared_side_effects_publisher),
        directories: crate::BuildLayout {
            link_options: inputs.directories.link_options,
            layout: inputs.directories.layout,
            pkg_roots_by_key: inputs.directories.hoisted_pkg_roots_by_key,
            gather_ancestor_bin_paths: inputs.directories.is_hoisted,
            modules_dir: &config.modules_dir,
            lockfile_dir: inputs.directories.workspace_root,
            import_method: config.package_import_method,
            logged_methods: inputs.directories.logged_methods,
        },
        graph: build_graph_inputs(inputs, patches, variations_platform),
        scripts: crate::BuildScriptOptions::from_config(config, inputs.extra_env),

        allow_build_policy: inputs.policy.allow_build_policy,

        child_concurrency: config.child_concurrency,
        skipped: inputs.skipped,

        rebuild: inputs.policy.rebuild,
    }
}

/// Link the bins the hoisted linker held back in nested `.bin` directories,
/// now that the builds that may create their targets ran.
fn link_held_back_bins(inputs: &BuildPhaseInputs<'_>) -> Result<(), BuildPhaseError> {
    let Some(pending) = inputs.pending_bins else {
        return Ok(());
    };
    for held_back in &pending.held_back_bins_dirs {
        crate::link_bins_dir(
            &held_back.modules_dir,
            crate::BinCandidates::Aliases(&held_back.dep_names),
            crate::BinsDirPass::new(inputs.directories.link_options),
        )
        .map_err(BuildPhaseError::TopLevelBinLink)?;
    }
    Ok(())
}

/// Re-link one importer's top-level `.bin` after the build phase.
fn link_importer_top_level_bins(
    inputs: &BuildPhaseInputs<'_>,
    mutated_slots: bool,
    modules_dirs: &crate::ImporterModulesDirs,
    importer_id: &str,
    importer_snapshot: &pnpm_lockfile::ProjectSnapshot,
    plans: &crate::build_options::HoistedBinPlans,
) -> Result<Option<(std::path::PathBuf, std::collections::HashSet<String>)>, BuildPhaseError> {
    // Public-hoist promotes transitives into the workspace root's
    // `<root>/node_modules/<alias>`, so only the root importer's `.bin`
    // sees `BinOrigin::Hoisted` candidates.
    let hoisted_names: &[String] = if importer_id == Lockfile::ROOT_IMPORTER_KEY {
        inputs.directories.publicly_hoisted_for_post_build
    } else {
        &[]
    };
    // When nothing this phase can change actually changed (no script,
    // patch, or side-effects overlay touched a linked slot) the
    // isolated link phase's own bin pass already shimmed exactly this
    // candidate set, so re-resolving it would only re-read every direct
    // dep's manifest per importer. Hoisted installs always relink: this
    // pass is their only importer bin pass.
    let peer_locations =
        if inputs.policy.config.auto_install_peers && !inputs.directories.is_hoisted {
            auto_installed_peer_bin_locations(inputs, importer_snapshot)
        } else {
            Vec::new()
        };
    let relink_direct = inputs.directories.is_hoisted || mutated_slots || !hoisted_names.is_empty();
    if !relink_direct && peer_locations.is_empty() {
        return Ok(None);
    }
    let project_dir = importer_root_dir(inputs.directories.workspace_root, importer_id);
    let modules_dir = modules_dirs.of(&project_dir);
    // Same filter the symlink phase used so the post-build pass sees the
    // same candidate set (skipping installability-skipped deps avoids
    // dangling shims at a slot that was never extracted).
    let direct_names = post_build_bins::importer_direct_names(inputs, importer_snapshot);
    let cached =
        post_build_bins::importer_sources(plans, &modules_dir, &direct_names, hoisted_names);
    let link_options =
        post_build_bins::link_options(inputs.directories.link_options, mutated_slots);
    let linked = crate::link_bins_dir(
        &modules_dir,
        crate::BinCandidates::TopLevel(crate::TopLevelCandidates {
            direct: &direct_names,
            hoisted: hoisted_names,
            peers: &peer_locations,
        }),
        crate::BinsDirPass::new(&link_options).with_prepared(cached.as_ref()),
    )
    .map_err(BuildPhaseError::TopLevelBinLink)?;
    Ok(Some((modules_dir, linked.linked_commands)))
}

/// In hoisted mode, each importer snapshot already carries its retained groups.
pub(super) fn importer_bin_groups<'a>(
    inputs: &'a BuildPhaseInputs<'a>,
) -> &'a [pnpm_package_manifest::DependencyGroup] {
    const ALL_GROUPS: [pnpm_package_manifest::DependencyGroup; 3] = [
        pnpm_package_manifest::DependencyGroup::Prod,
        pnpm_package_manifest::DependencyGroup::Dev,
        pnpm_package_manifest::DependencyGroup::Optional,
    ];
    if inputs.directories.is_hoisted { &ALL_GROUPS } else { inputs.graph.dependency_groups }
}

fn auto_installed_peer_bin_locations(
    inputs: &BuildPhaseInputs<'_>,
    importer: &pnpm_lockfile::ProjectSnapshot,
) -> Vec<std::path::PathBuf> {
    let (Some(packages), Some(snapshots)) = (inputs.graph.packages, inputs.graph.snapshots) else {
        return Vec::new();
    };
    let mut locations: Vec<_> = importer
        .dependencies_by_groups(inputs.graph.dependency_groups.iter().copied())
        .filter_map(|(name, spec)| spec.version.resolved_key(name))
        .filter(|key| !inputs.skipped.contains(key))
        .filter_map(|key| Some((packages.get(&key.without_peer())?, snapshots.get(&key)?)))
        .flat_map(|(metadata, snapshot)| resolved_auto_installed_peers(metadata, snapshot))
        .filter(|key| !inputs.skipped.contains(key))
        .filter(|key| {
            packages
                .get(&key.without_peer())
                .is_some_and(crate::link_bins::may_have_bin)
                || inputs.cache.requires_build_by_snapshot
                    .get(key)
                    .copied()
                    .unwrap_or(false)
        })
        .map(|key| {
            inputs.directories.layout
                .slot_dir(&key)
                .join("node_modules")
                .join(key.name.to_string())
        })
        .collect();
    locations.sort_unstable();
    locations.dedup();
    locations
}

fn resolved_auto_installed_peers<'a>(
    metadata: &'a PackageMetadata,
    snapshot: &'a SnapshotEntry,
) -> impl Iterator<Item = PackageKey> + 'a {
    metadata.peer_dependencies
        .iter()
        .flat_map(|peers| peers.keys())
        .filter(|name| {
            !metadata.peer_dependencies_meta
                .as_ref()
                .and_then(|meta| meta.get(*name))
                .is_some_and(|meta| meta.optional)
        })
        .filter_map(|name| {
            let alias = name.parse::<pnpm_lockfile::PkgName>().ok()?;
            snapshot.dependencies
                .as_ref()
                .and_then(|deps| deps.get(&alias))
                .or_else(|| {
                    snapshot.optional_dependencies
                        .as_ref()
                        .and_then(|deps| deps.get(&alias))
                })
                .and_then(|reference| reference.resolve(&alias))
        })
}

fn build_cache<'a>(
    inputs: &'a BuildPhaseInputs<'a>,
    shared_side_effects_publisher: Option<
        &'a crate::shared_side_effects::SharedSideEffectsPublisher,
    >,
) -> crate::BuildCacheContext<'a> {
    let config = inputs.policy.config;
    crate::BuildCacheContext {
        captured: None,
        side_effects: inputs.cache.side_effects(),
        engine_name: inputs.cache.engine_name,
        read: config.side_effects_cache_read()
            || config.remote_side_effects_cache.is_some(),
        write: config.side_effects_cache_write(),
        publisher: shared_side_effects_publisher,
        store: Some(crate::BuildCacheStore {
            directory: &config.store_dir,
            writer: inputs.cache.store_index_writer,
        }),
        frozen_store: config.frozen_store,
    }
}
