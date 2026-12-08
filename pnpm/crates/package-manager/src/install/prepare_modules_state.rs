mod up_to_date;
use up_to_date::{
    CarriedWorkspaceState,
    FrozenTreeUpToDate,
    UpToDateInstall,
    frozen_tree_up_to_date,
    report_up_to_date,
};

mod purge;
use purge::{
    ExcludedGroupPrune,
    InconsistentModulesDir,
    prune_excluded_direct_deps,
    purge_inconsistent_modules_dir,
};

use super::{
    Config,
    Host,
    InstallError,
    Lockfile,
    Modules,
    NodeLinker,
    PackageManifest,
    PathBuf,
    Reporter,
    StateInvalidation,
    WorkspaceState,
    modules_layout_consistent_with,
    tree_may_move,
};
use crate::{
    install::state_options::RecordedWorkspace,
    install_state::recorded_elsewhere,
};
use pnpm_workspace_state::load_workspace_state_in_modules;

pub(super) struct PrepareModulesStateInputs<'a, 'install> {
    pub(crate) tree: crate::install::state_options::ModulesTreeContext<'a>,
    pub(crate) lockfiles: crate::install::state_options::PreparedLockfiles<'a>,
    pub(crate) projects: crate::install::state_options::InstallProjectMetadata<'a>,
    pub(crate) repeat: crate::install::state_options::RepeatInstallPolicy<'a>,
    pub(crate) verification:
        crate::install::state_options::LockfileVerificationInputs<'a, 'install>,
    pub(crate) write: crate::install::state_options::LockfileWritePolicy,
    pub(super) mode: PrepareRunMode,
}

/// What the run does to the tree and its records.
#[derive(Clone, Copy)]
pub(super) struct PrepareRunMode {
    pub(super) resolve_only: bool,
    pub(super) installs_only: bool,
    /// Whether the run writes `.pnpm-workspace-state-v1.json`.
    pub(super) records_workspace_state: bool,
}

pub(super) struct PreparedModulesState<'install> {
    pub(super) old_modules: Option<pnpm_modules_yaml::ModulesLayout>,
    pub(super) previous_modules_metadata: Option<Modules>,
    pub(super) is_inconsistent: bool,
    pub(super) lockfile_verification_override:
        Option<super::LockfileVerificationOverride<'install>>,
    pub(super) prior_changes: crate::install::state_options::PriorTreeChanges,
    /// See [`ApplyPriorState::workspace_state`].
    ///
    /// [`ApplyPriorState::workspace_state`]: crate::install::state_options::ApplyPriorState::workspace_state
    pub(super) workspace_state: Option<Box<WorkspaceState>>,
}

pub(super) fn prior_hoisted_dependencies(
    previous_modules_metadata: Option<&Modules>,
) -> Option<&super::HoistedDependencies> {
    previous_modules_metadata.map(|modules| &modules.hoisted_dependencies)
}

pub(super) fn prior_hoisted_locations(
    previous_modules_metadata: Option<&Modules>,
) -> Option<&pnpm_deps_restorer::HoistedLocations> {
    previous_modules_metadata.and_then(|modules| modules.hoisted_locations.as_ref())
}

/// Returns `Ok(None)` after finding the tree up to date; the caller must run
/// the projects' lifecycle scripts and close the install without materializing.
pub(super) async fn prepare_modules_state<'install, Reporter: self::Reporter + 'static>(
    inputs: PrepareModulesStateInputs<'_, 'install>,
) -> Result<Option<PreparedModulesState<'install>>, InstallError> {
    let old_modules =
        read_old_modules(inputs.mode.resolve_only, inputs.repeat.frozen, inputs.tree.config)?;
    let modules_manifest = old_modules.as_ref();
    let previous_modules_metadata = read_previous_modules_metadata(
        inputs.mode.resolve_only,
        inputs.repeat.filtered,
        inputs.tree.config,
    )?;
    let drifted = modules_layout_drifted(modules_manifest, &inputs);
    let recorded_state = load_recorded_workspace_state(&inputs);
    let is_inconsistent = prepare_modules_layout::<Reporter>(&inputs, modules_manifest, drifted)?;
    let recorded = recorded_workspace(
        recorded_state.as_ref(),
        modules_manifest.is_some() || inputs.lockfiles.current.is_some(),
        inputs.tree.config,
        inputs.tree.node_linker,
        inputs.projects.manifests,
    );
    let up_to_date = frozen_tree_inputs(&inputs, modules_manifest, recorded);
    if let Some((wanted_lockfile, modules)) = frozen_tree_up_to_date(&up_to_date) {
        let carried_state = CarriedWorkspaceState {
            recorded_auto_dedupe: up_to_date.recorded.state.and_then(|state| {
                state.settings.auto_dedupe
            }),
            recorded_registry_routes: up_to_date.recorded.state.and_then(|state| {
                state.settings.registry_routes.clone()
            }),
        };
        report_prepared_up_to_date::<Reporter>(inputs, wanted_lockfile, modules, carried_state)
            .await?;
        return Ok(None);
    }

    Ok(Some(PreparedModulesState {
        old_modules,
        previous_modules_metadata,
        is_inconsistent,
        lockfile_verification_override: inputs.verification.override_check,
        prior_changes: recorded.changes(inputs.tree.config),
        workspace_state: recorded_state.map(Box::new),
    }))
}

/// The workspace state, read once for the recorded `supportedArchitectures`
/// and to tell a tree that moved with its project. An existing tree without
/// readable state may have moved too. Where a moved tree is never reused
/// ([`tree_may_move`]), one is not told from a tree in place.
fn recorded_workspace<'a>(
    state: Option<&'a WorkspaceState>,
    existing_tree: bool,
    config: &Config,
    node_linker: NodeLinker,
    projects: &'a [(PathBuf, &'a PackageManifest)],
) -> RecordedWorkspace<'a> {
    RecordedWorkspace {
        state,
        moved: tree_may_move(config, node_linker)
            && state.map_or(existing_tree, |state| recorded_elsewhere(state, projects)),
        projects,
        bin_projects: projects,
    }
}

/// Returns `is_inconsistent` as [`purge_inconsistent_modules_dir`] leaves it.
fn prepare_modules_layout<Reporter: self::Reporter>(
    inputs: &PrepareModulesStateInputs<'_, '_>,
    modules_manifest: Option<&pnpm_modules_yaml::ModulesLayout>,
    is_inconsistent: bool,
) -> Result<bool, InstallError> {
    let is_inconsistent = if !inputs.mode.resolve_only && is_inconsistent {
        purge_inconsistent_modules_dir::<Reporter>(&InconsistentModulesDir {
            config: inputs.tree.config,
            workspace_root: inputs.tree.workspace_root,
            modules_manifest,
            node_linker: inputs.tree.node_linker,
            installs_only: inputs.mode.installs_only,
            filtered_install: inputs.repeat.filtered,
            invalidation: state_invalidation(inputs),
        })?
    } else {
        is_inconsistent
    };

    prune_excluded_direct_deps(&ExcludedGroupPrune {
        eligibility: crate::install::state_options::PruneEligibility {
            resolve_only: inputs.mode.resolve_only,
            is_inconsistent,
            filtered_install: inputs.repeat.filtered,
        },

        tree: inputs.tree,
        invalidation: state_invalidation(inputs),
        modules_manifest,
        current_lockfile: inputs.lockfiles.current,
        requested_importer_ids: inputs.lockfiles.importer_ids,
        manifest_links: purge::ManifestLinkProjects {
            manifests: inputs.projects.manifests,
            workspace_links: Some(crate::WorkspaceLinks {
                packages: inputs.projects.workspace_packages,
                catalogs: inputs.projects.catalogs,
                workspace_dir: inputs.tree.config.workspace_dir
                    .as_deref()
                    .unwrap_or(inputs.tree.workspace_root),
            }),
        },
    })?;

    Ok(is_inconsistent)
}

/// An up-to-date tree skips the materialization that links agent skills,
/// but an approval, a `skills.dirs` change, or a new agent directory still
/// changes what to link. Only a project with approved, linked, or pending
/// skills pays for the check.
fn resync_agent_skills_when_up_to_date<Reporter: self::Reporter>(
    inputs: &PrepareModulesStateInputs<'_, '_>,
    modules: &pnpm_modules_yaml::ModulesLayout,
) -> Result<(), InstallError> {
    let config = inputs.tree.config;
    if config.allow_skills.is_empty()
        && modules.linked_skills.is_none()
        && modules.pending_skills.is_none()
    {
        return Ok(());
    }
    let pending = crate::agent_skills::resync_agent_skills_dep_paths_at(
        config,
        inputs.tree.workspace_root,
        inputs.lockfiles.current,
    )
    .map_err(InstallError::ResyncAgentSkills)?;
    crate::agent_skills::report_pending_skills::<Reporter>(pending);
    Ok(())
}

async fn report_prepared_up_to_date<Reporter: self::Reporter + 'static>(
    inputs: PrepareModulesStateInputs<'_, '_>,
    wanted_lockfile: &Lockfile,
    modules: &pnpm_modules_yaml::ModulesLayout,
    carried_state: CarriedWorkspaceState,
) -> Result<(), InstallError> {
    resync_agent_skills_when_up_to_date::<Reporter>(&inputs, modules)?;
    report_up_to_date::<Reporter>(UpToDateInstall {
        tree: crate::install::state_options::ModulesTreeContext {
            config: inputs.tree.config,
            workspace_root: inputs.tree.workspace_root,
            node_linker: inputs.tree.node_linker,
            included: inputs.tree.included,
        },
        projects: crate::install::state_options::InstallProjectMetadata {
            catalogs: inputs.projects.catalogs,
            manifests: inputs.projects.manifests,
            declared_manifests: inputs.projects.declared_manifests,
            workspace_projects: inputs.projects.workspace_projects,
            prefix: inputs.projects.prefix,
            workspace_packages: inputs.projects.workspace_packages,
        },
        verification: crate::install::state_options::LockfileVerificationInputs {
            verifiers: inputs.verification.verifiers,
            source: inputs.verification.source,
            local_policy: inputs.verification.local_policy,
            override_check: inputs.verification.override_check,
            trust_lockfile: inputs.verification.trust_lockfile,
            exotic_subdeps: inputs.verification.exotic_subdeps,
        },
        write: crate::install::state_options::LockfileWritePolicy {
            synthesized_from_current: inputs.write.synthesized_from_current,
            fast_updated: inputs.write.fast_updated,
            save: inputs.write.save,
        },

        wanted_lockfile,
        modules,
        supported_architectures: inputs.repeat.supported_architectures,

        carried_state,
    })
    .await
}

fn frozen_tree_inputs<'a>(
    inputs: &PrepareModulesStateInputs<'a, '_>,
    modules_manifest: Option<&'a pnpm_modules_yaml::ModulesLayout>,
    recorded: RecordedWorkspace<'a>,
) -> FrozenTreeUpToDate<'a> {
    FrozenTreeUpToDate {
        tree: crate::install::state_options::ModulesTreeContext {
            config: inputs.tree.config,
            workspace_root: inputs.tree.workspace_root,
            node_linker: inputs.tree.node_linker,
            included: inputs.tree.included,
        },
        repeat: crate::install::state_options::RepeatInstallPolicy {
            frozen: inputs.repeat.frozen,
            filtered: inputs.repeat.filtered,
            disable_optimistic_check: inputs.repeat.disable_optimistic_check,
            supported_architectures: inputs.repeat.supported_architectures,
            rebuild: inputs.repeat.rebuild,
            effective_node_version: inputs.repeat.effective_node_version,
        },

        lockfile: inputs.lockfiles.wanted,
        current_lockfile: inputs.lockfiles.current,
        modules_manifest,
        recorded: RecordedWorkspace {
            bin_projects: inputs.projects.workspace_projects.unwrap_or(recorded.projects),
            ..recorded
        },
    }
}

#[cfg(test)]
mod tests;

/// A no-op still refreshes workspace state so `verifyDepsBeforeRun` does not
/// treat the materialized tree as stale.
///
/// An unreadable state file fails the install rather than reading as layout
/// drift: the drift path purges `node_modules` (the entries the user keeps
/// there included) and relinks the whole tree, and it would do so on every
/// run, because the manifest it rewrites is no more readable than the one it
/// replaced. The TypeScript CLI's `readModulesManifest` rethrows everything
/// but `ENOENT` for the same reason.
fn read_old_modules(
    resolve_only: bool,
    take_frozen_path: bool,
    config: &Config,
) -> Result<Option<pnpm_modules_yaml::ModulesLayout>, InstallError> {
    if resolve_only && !take_frozen_path {
        return Ok(None);
    }
    pnpm_modules_yaml::read_modules_layout::<Host>(&config.modules_dir)
        .map_err(InstallError::ReadModules)
}

/// A filtered install rewrites `.modules.yaml` from the selected projects'
/// state merged over the previous file's, so losing the previous contents
/// would drop every unselected project's entries. A file whose layout parses
/// while some later field does not would otherwise merge against `None` and
/// silently prune those entries, so that case fails instead.
fn read_previous_modules_metadata(
    resolve_only: bool,
    filtered_install: bool,
    config: &Config,
) -> Result<Option<Modules>, InstallError> {
    if resolve_only {
        return Ok(None);
    }
    match pnpm_modules_yaml::read_modules_manifest::<Host>(&config.modules_dir) {
        Ok(modules) => Ok(modules),
        // A filtered install merges the unselected importers' entries out of
        // this file, so it cannot proceed without it; an unfiltered install
        // only loses the orphan hoist-link cleanup.
        Err(error) if filtered_install => Err(InstallError::ReadModules(error)),
        Err(error) => {
            tracing::warn!(
                target: "pnpm::install",
                ?error,
                "failed to fully parse .modules.yaml; skipping orphan hoist-link cleanup",
            );
            Ok(None)
        }
    }
}

/// The purge keys off *layout* drift only, not `included`: an included
/// (`--prod` <-> full) change is handled by relinking, so it must not wipe the
/// user's `node_modules` contents. See [`modules_layout_consistent_with`].
///
/// A rebuild never purges: it runs the build scripts against the tree as it
/// is, as `pnpm rebuild` in the TypeScript CLI does, which reads the modules
/// directory without validating its recorded settings.
fn modules_layout_drifted(
    modules_manifest: Option<&pnpm_modules_yaml::ModulesLayout>,
    inputs: &PrepareModulesStateInputs<'_, '_>,
) -> bool {
    if inputs.repeat.rebuild.is_some() {
        return false;
    }
    let config = inputs.tree.config;
    let Some(modules) = modules_manifest else {
        // Treat existence-check errors conservatively as inconsistent.
        return config.modules_dir
            .join(pnpm_modules_yaml::MODULES_FILENAME)
            .try_exists()
            .unwrap_or(true);
    };
    !modules_layout_consistent_with(modules, config, inputs.tree.node_linker)
}

fn load_recorded_workspace_state(
    inputs: &PrepareModulesStateInputs<'_, '_>,
) -> Option<pnpm_workspace_state::WorkspaceState> {
    let modules_dir = inputs.tree.config.workspace_state_modules_dir(inputs.tree.workspace_root);
    load_workspace_state_in_modules(&modules_dir).ok().flatten()
}

fn state_invalidation<'a>(inputs: &PrepareModulesStateInputs<'a, '_>) -> StateInvalidation<'a> {
    StateInvalidation {
        workspace_root: inputs.tree.workspace_root,
        config: inputs.tree.config,
        enabled: !inputs.mode.resolve_only && inputs.mode.records_workspace_state,
    }
}
