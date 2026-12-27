use super::super::{
    InstallError,
    errors::map_frozen_lockfile_error,
    frozen_tree_intact,
    hoisted_linker_workspace_links_intact,
    hoisted_workspace_packages_present,
    modules_state::{
        has_newly_allowed_ignored_builds,
        modules_consistent_with,
        recorded_allow_builds_differ,
        unapproved_recorded_ignored_builds,
    },
    moved_tree_is_reusable,
    update_workspace_state_or_warn,
    verify_lockfile_eagerly,
};
use crate::install_state::{
    filesystem_now_ms_in_modules,
    materialized_shape_matches,
    validation::{
        project_bins_digest,
        project_bins_match,
        workspace_bins_digest,
    },
};
use pnpm_config::Config;
use pnpm_lockfile::Lockfile;
use pnpm_lockfile_verification::ExoticSubdepsPolicy;
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
    Reporter,
    Stage,
    StageLog,
};
use pnpm_resolving_resolver_base::ResolutionVerifier;
use pnpm_workspace::importer_id_from_root_dir;
use std::{
    path::Path,
    sync::Arc,
    time::SystemTime,
};

/// Whether any package in the lockfile resolves to a local directory.
///
/// Such a package's source is mutable between installs, so its
/// materialized copy can go stale while every install-state artifact
/// still says the tree is current.
pub(super) fn has_directory_snapshot(lockfile: &Lockfile) -> bool {
    lockfile.packages
        .iter()
        .flat_map(|packages| packages.values())
        .any(|metadata| {
            matches!(metadata.resolution, pnpm_lockfile::LockfileResolution::Directory(_))
        })
}
/// Everything the "nothing to do" verdict rests on.
pub(super) struct FrozenTreeUpToDate<'a> {
    pub(crate) tree: crate::install::state_options::ModulesTreeContext<'a>,
    pub(crate) repeat: crate::install::state_options::RepeatInstallPolicy<'a>,
    pub(super) lockfile: Option<&'a Lockfile>,
    pub(super) current_lockfile: Option<&'a Lockfile>,
    pub(super) modules_manifest: Option<&'a pnpm_modules_yaml::ModulesLayout>,
    pub(crate) recorded: crate::install::state_options::RecordedWorkspace<'a>,
}
/// The lockfile and modules manifest of a tree nothing has to be done to, or
/// `None` when the install has to materialize.
pub(super) fn frozen_tree_up_to_date<'a>(
    context: &FrozenTreeUpToDate<'a>,
) -> Option<(&'a Lockfile, &'a pnpm_modules_yaml::ModulesLayout)> {
    let config = context.tree.config;
    // `--force` reinstalls everything, so an up-to-date tree must not
    // short-circuit the materialization.
    if !context.repeat.frozen
        || context.repeat.filtered
        || context.repeat.disable_optimistic_check
        || config.force
        || config.prune_direct_dependencies
    {
        return None;
    }
    if !workspace_layout_unchanged(context) {
        return None;
    }
    let wanted_lockfile = context.lockfile?;
    let current = context.current_lockfile?;
    // Past this gate `current` is the graph this install would
    // materialize, so every probe below reads it instead of the wanted
    // lockfile: a snapshot no importer reaches has no slot on disk and no
    // say in whether the tree is complete.
    //
    // A `file:` dependency resolves to a directory whose contents can
    // change with nothing in the lockfile or `.modules.yaml` moving, so an
    // equal-lockfile tree is not evidence that its slot is current. pnpm's
    // `file:` is a copy taken at install time, not a symlink, so the copy
    // has to be retaken; the TypeScript CLI has no gate at this level at
    // all and instead forces every directory dep through materialization
    // in `lockfileToDepGraph`.
    if !materialized_shape_matches(wanted_lockfile, current, context.tree.included, config)
        || has_directory_snapshot(current)
    {
        return None;
    }
    let modules = context.modules_manifest?;
    // A `supportedArchitectures` change alters the skip set, and an
    // `extendNodePath` change the bin shims, without touching the lockfile or
    // `.modules.yaml`, so the unchanged-layout premise doesn't hold.
    if !modules_consistent_with(modules, config, context.tree.node_linker, context.tree.included)
        || !crate::install_state::recorded_supported_architectures_match(
            context.recorded.state,
            context.repeat.supported_architectures,
        )
        || !crate::install_state::recorded_extend_node_path_matches(
            context.recorded.state,
            config.extend_node_path,
        )
        || !build_state_unchanged(context, modules)
    {
        return None;
    }
    // An explicit `pacquet rebuild` always re-runs the build phase, so it
    // never short-circuits here.
    let tree_intact = context.repeat.rebuild.is_none()
        && !modules_cache_prune_due(config, context.modules_manifest)
        && tree_contents_intact(context, current, modules)
        && bins_resolve_where_the_tree_is(context, current);
    tree_intact.then_some((wanted_lockfile, modules))
}

fn workspace_layout_unchanged(context: &FrozenTreeUpToDate<'_>) -> bool {
    let Some(state) = context.recorded.state else { return false };
    if state.settings.global_virtual_store_layout_version
        != crate::install_state::settings::global_virtual_store_layout_version(context.tree.config)
    {
        return false;
    }
    let bins = workspace_bins_digest(context.tree.workspace_root, context.recorded.bin_projects);
    context.recorded.projects
        .iter()
        .all(|(dir, manifest)| {
            let id = importer_id_from_root_dir(context.tree.workspace_root, dir);
            let digest = project_bins_digest(&id, manifest, bins.as_deref());
            project_bins_match(state.validation.as_ref(), &id, digest)
        })
}

fn tree_contents_intact(
    context: &FrozenTreeUpToDate<'_>,
    current: &Lockfile,
    modules: &pnpm_modules_yaml::ModulesLayout,
) -> bool {
    let config = context.tree.config;
    let skipped = crate::SkippedSnapshots::from_strings(&modules.skipped);
    frozen_tree_intact(
        current,
        modules,
        config,
        context.tree.workspace_root,
        context.tree.node_linker,
        context.repeat.supported_architectures,
    ) && if context.tree.node_linker == pnpm_config::NodeLinker::Hoisted {
        hoisted_linker_workspace_links_intact(
            current,
            context.tree.included,
            config,
            context.tree.workspace_root,
            context.recorded.projects,
        )
    } else {
        hoisted_workspace_packages_present(
            current,
            config,
            context.tree.workspace_root,
            context.tree.included,
            context.recorded.projects,
            &skipped,
        )
    }
}

fn bins_resolve_where_the_tree_is(context: &FrozenTreeUpToDate<'_>, current: &Lockfile) -> bool {
    !context.recorded.moved
        || moved_tree_is_reusable(
            context.tree.config,
            context.tree.node_linker,
            context.recorded.projects,
            current,
        )
}

/// Whether the builds the tree already ran are still the builds this
/// install would run, which neither the lockfile nor `.modules.yaml`
/// records on its own.
fn build_state_unchanged(
    context: &FrozenTreeUpToDate<'_>,
    modules: &pnpm_modules_yaml::ModulesLayout,
) -> bool {
    let config = context.tree.config;
    !has_newly_allowed_ignored_builds(modules, config)
        // Every other move in the approval set. A withdrawn approval has
        // to be re-evaluated, or a strict install would exit 0 on a
        // package it may no longer build, and a global virtual store
        // hashes its slots on the set, so a flipped decision leaves the
        // tree in a slot this install would no longer produce.
        && !recorded_allow_builds_differ(modules, config)
        && crate::install_state::recorded_deny_capabilities_match(
            context.recorded.state,
            config,
        )
        // The linked builds were made for the target the recorded
        // `sideEffectsCache.key` names.
        && crate::install_state::recorded_side_effects_cache_key_matches(
            context.recorded.state,
            config,
        )
        // A global virtual store keeps a build an `--ignore-scripts`
        // install withheld in the slot of the unbuilt package, so the tree
        // moves to the built slot only through materialization.
        && (!config.enable_global_virtual_store
            || config.ignore_scripts
            || modules.pending_builds.is_empty())
}
pub(super) fn modules_cache_prune_due(
    config: &Config,
    modules_manifest: Option<&pnpm_modules_yaml::ModulesLayout>,
) -> bool {
    let now = SystemTime::now();
    let effective_now = config.source_date_epoch.map_or(now, |epoch| epoch.min(now));
    modules_manifest.is_some_and(|modules| {
        crate::prune_virtual_store::should_prune_virtual_store(
            crate::prune_virtual_store::same_dir(
                config.virtual_store_dir(),
                &config.global_virtual_store_dir,
            ),
            Some(modules.pruned_at.as_str()),
            config.modules_cache_max_age,
            effective_now,
        )
    })
}
/// What the up-to-date early return still has to write and report.
pub(super) struct UpToDateInstall<'a, 'install> {
    pub(crate) tree: crate::install::state_options::ModulesTreeContext<'a>,
    pub(crate) projects: crate::install::state_options::InstallProjectMetadata<'a>,
    pub(crate) verification:
        crate::install::state_options::LockfileVerificationInputs<'a, 'install>,
    pub(crate) write: crate::install::state_options::LockfileWritePolicy,
    pub(super) wanted_lockfile: &'a Lockfile,
    pub(super) modules: &'a pnpm_modules_yaml::ModulesLayout,
    pub(super) supported_architectures:
        Option<&'a pnpm_package_is_installable::SupportedArchitectures>,
    pub(super) carried_state: CarriedWorkspaceState,
}
/// The workspace-state fields the up-to-date refresh carries over from the
/// previous run instead of recomputing: the refresh resolves nothing, so it
/// may not establish a dedupe baseline.
pub(super) struct CarriedWorkspaceState {
    /// The previous run's `autoDedupe`; only a resolving install sets it.
    pub(super) recorded_auto_dedupe: Option<bool>,
    /// The previous run's `registryRoutes`, which an up-to-date tree, having
    /// resolved nothing, keeps while a plain key sits under a moved route.
    pub(super) recorded_registry_routes: Option<std::collections::BTreeMap<String, String>>,
}
/// Up-to-date installs still enforce dependency-name verification and recorded build policy.
pub(super) async fn report_up_to_date<Reporter: self::Reporter + 'static>(
    mut context: UpToDateInstall<'_, '_>,
) -> Result<(), InstallError> {
    pnpm_lockfile_verification::verify_lockfile_dependency_names(context.wanted_lockfile)
        .map_err(InstallError::LockfileVerification)?;
    pnpm_lockfile_verification::verify_lockfile_local_resolutions(
        context.wanted_lockfile,
        Some(context.verification.local_policy.clone()),
    )
    .map_err(InstallError::LockfileVerification)?;
    pnpm_lockfile_verification::verify_lockfile_importer_snapshot_links(context.wanted_lockfile)
        .map_err(InstallError::LockfileVerification)?;
    // Nothing to materialize means no fetch to overlap; verify
    // eagerly before the up-to-date early return.
    verify_up_to_date_lockfile::<Reporter>(
        context.wanted_lockfile,
        context.verification.override_check.take(),
        context.verification.verifiers,
        (context.verification.exotic_subdeps.clone(), context.verification.local_policy.clone()),
        (context.verification.source, &context.tree.config.cache_dir),
    )
    .await?;
    enforce_recorded_build_policy(&context)?;
    Reporter::emit(&LogEvent::Pnpm(PnpmLog {
        level: LogLevel::Info,
        message: "Lockfile is up to date, resolution step is skipped".to_string(),
        prefix: context.projects.prefix.to_string(),
    }));
    Reporter::emit(&LogEvent::Stage(StageLog {
        level: LogLevel::Debug,
        prefix: context.projects.prefix.to_string(),
        stage: Stage::ImportingDone,
    }));
    save_merged_wanted_lockfile(
        context.wanted_lockfile,
        context.tree.config,
        context.tree.workspace_root,
        (context.write.synthesized_from_current, context.write.fast_updated, context.write.save),
    )?;
    refresh_up_to_date_workspace::<Reporter>(&context);
    Ok(())
}
// Verification must reject tampering before this policy can report ignored builds.
pub(super) fn enforce_recorded_build_policy(
    context: &UpToDateInstall<'_, '_>,
) -> Result<(), InstallError> {
    if context.tree.config.strict_dep_builds
        && let Ok(Some(package_names)) =
            unapproved_recorded_ignored_builds(context.modules, context.tree.config)
    {
        return Err(InstallError::IgnoredBuilds { package_names });
    }
    Ok(())
}
pub(super) fn refresh_up_to_date_workspace<Reporter: self::Reporter>(
    context: &UpToDateInstall<'_, '_>,
) {
    // [`frozen_tree_up_to_date`] found every importer materialized; it never
    // passes a filtered install.
    let state = crate::install::recorded_workspace_state(&crate::install::StateWrite {
        workspace_root: context.tree.workspace_root,
        config: context.tree.config,
        layout: crate::RepeatInstallLayout {
            node_linker: context.tree.node_linker,
            included: context.tree.included,
            supported_architectures: context.supported_architectures,
        },
        catalogs: context.projects.catalogs,
        projects: crate::install::StateProjects {
            manifests: context.projects.declared_manifests,
            workspace_projects: context.projects.workspace_projects,
            lockfile: Some(context.wanted_lockfile),
        },
        filesystem_now_ms: filesystem_now_ms_in_modules(
            &context.tree.config.workspace_state_modules_dir(context.tree.workspace_root),
        ),
        carried: crate::install::CarriedSettings::after_install(
            context.tree.config,
            Some(context.wanted_lockfile),
            context.carried_state.recorded_registry_routes.as_ref(),
            crate::install_state::ResolvedImporters::None,
            context.verification.trust_lockfile,
            context.carried_state.recorded_auto_dedupe,
        ),
        vouched: &crate::install_state::validation::Vouched::All,
    });
    update_workspace_state_or_warn::<Reporter>(
        context.tree.workspace_root,
        &state,
        context.tree.config,
    );
}
pub(super) async fn verify_up_to_date_lockfile<Reporter: self::Reporter + 'static>(
    wanted_lockfile: &Lockfile,
    lockfile_verification_override: Option<crate::LockfileVerificationOverride<'_>>,
    resolution_verifiers: &[Arc<dyn ResolutionVerifier>],
    policies: (ExoticSubdepsPolicy, pnpm_lockfile_verification::LocalResolutionPolicy),
    paths: (Option<pnpm_lockfile_verification::LockfileCacheSource<'_>>, &Path),
) -> Result<(), InstallError> {
    let Some(lockfile_verification_override) = lockfile_verification_override else {
        return verify_lockfile_eagerly::<Reporter>(
            wanted_lockfile,
            resolution_verifiers,
            policies,
            paths,
        )
        .await;
    };
    lockfile_verification_override.await.map_err(map_frozen_lockfile_error)
}
/// A merge produced a lockfile that no file on disk holds, so it has to be
/// written back even when nothing else changed.
pub(super) fn save_merged_wanted_lockfile(
    wanted_lockfile: &Lockfile,
    config: &Config,
    workspace_root: &Path,
    merge: (bool, bool, bool),
) -> Result<(), InstallError> {
    let (lockfile_synthesized_from_current, lockfile_was_fast_updated, save_lockfile) = merge;
    if (lockfile_synthesized_from_current
        || lockfile_was_fast_updated
        || config.merge_git_branch_lockfiles)
        && config.lockfile
        && save_lockfile
    {
        wanted_lockfile
            .save_to_path_as(
                config.lockfile_format,
                &workspace_root.join(config.wanted_lockfile_name()),
                config.symlinked_lockfile(),
            )
            .map_err(InstallError::SaveWantedLockfile)?;
    }
    Ok(())
}
