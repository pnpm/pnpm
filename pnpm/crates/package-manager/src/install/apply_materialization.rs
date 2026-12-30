pub(in crate::install) mod commit;
pub(in crate::install) mod completion;

use commit::{
    CommitModulesStateInputs,
    commit_modules_state,
    committed_lockfiles,
};
use completion::{
    MaterializedProjectScriptsInputs,
    ReportInstallCompletionInputs,
    ResolveOnlyCompletionInputs,
    complete_resolve_only,
    report_install_completion,
    run_materialized_project_scripts,
};

mod selection;
use selection::{
    LinkMaterializedLockfiles,
    LinkMaterializedManifestLinks,
    LinkMaterializedProjectsInputs,
    MaterializedState,
    SelectMaterializedStateInputs,
    link_materialized_projects,
    select_materialized_state,
};

use super::{
    CarriedSettings,
    InstallError,
    StateWrite,
    materialize::Materialized,
    recorded_workspace_state,
    update_workspace_state_or_warn,
};
use crate::{
    HoistedDependencies,
    install_state::{
        ResolvedImporters,
        filesystem_now_ms_in_modules,
        validation::Vouched,
    },
};
use pnpm_lockfile::Lockfile;
use pnpm_reporter::{
    LogLevel,
    Reporter,
    SummaryLog,
};
use std::{
    collections::{
        BTreeMap,
        HashSet,
    },
    path::PathBuf,
};

pub(super) struct ApplyMaterializationInputs<'a, 'selection> {
    pub(crate) completion: crate::install::state_options::ApplyCompletionContext<'a>,
    pub(crate) mode: crate::install::state_options::CompletionMode,
    pub(crate) prior: crate::install::state_options::ApplyPriorState,
    pub(crate) projects: crate::install::state_options::ApplyProjectSelection<'a>,
    pub(crate) resolution: crate::install::state_options::ApplyResolutionState<'a>,
    pub(crate) scripts: crate::install::state_options::PendingProjectScripts<'a, 'selection>,
    pub(crate) write: crate::install::state_options::LockfileWritePolicy,
    pub(super) materialized: Materialized,
}

pub(super) async fn apply_materialization_result<Reporter: self::Reporter + 'static>(
    inputs: ApplyMaterializationInputs<'_, '_>,
) -> Result<(), InstallError> {
    let phase_start = std::time::Instant::now();
    apply::<Reporter>(inputs).await?;
    tracing::info!(
        target: "pnpm::install::phase",
        phase = "apply_materialization_result",
        elapsed_ms = u64::try_from(phase_start.elapsed().as_millis()).unwrap_or(u64::MAX),
        "phase complete",
    );
    Ok(())
}

fn select_apply_state<'a>(inputs: &'a ApplyMaterializationInputs<'_, '_>) -> MaterializedState<'a> {
    select_materialized_state(&SelectMaterializedStateInputs {
        lockfiles: crate::install::state_options::SelectedLockfiles {
            fresh: inputs.materialized.fresh_lockfile.as_ref(),
            wanted: inputs.materialized.narrowed_lockfile
                .as_deref()
                .or(inputs.resolution.loaded),
            current: inputs.prior.lockfile.as_ref(),
        },
        projects: inputs.projects.importers,

        node_linker: inputs.projects.node_linker,
        virtual_store_only: inputs.completion.config.virtual_store_only,
        workspace_root: &inputs.projects.workspace_root,
        groups: applied_groups(inputs),
        install_skipped: &inputs.materialized.install_skipped,
        is_inconsistent: inputs.prior.is_inconsistent,
    })
}

/// The frozen path's classification, or one of the lockfile the fresh path
/// resolved.
fn applied_groups(inputs: &ApplyMaterializationInputs<'_, '_>) -> crate::GroupSelection {
    if let Some(groups) = &inputs.materialized.groups {
        return groups.clone();
    }
    let included = inputs.projects.included;
    inputs
        .wanted_lockfile()
        .map(|lockfile| {
            crate::GroupSelection::classify(
                lockfile,
                included,
                inputs.completion.config.peer_edge_options(),
            )
        })
        .unwrap_or_else(|| crate::GroupSelection::following_every_edge(included))
}

async fn link_apply_projects<Reporter: self::Reporter + 'static>(
    inputs: &ApplyMaterializationInputs<'_, '_>,
    state: &MaterializedState<'_>,
) -> Result<(), InstallError> {
    let phase_start = std::time::Instant::now();
    link_materialized_projects::<Reporter>(LinkMaterializedProjectsInputs {
        filtered_install: inputs.projects.filtered_install,
        node_linker: inputs.projects.node_linker,
        config: inputs.completion.config,
        lockfiles: LinkMaterializedLockfiles {
            current: state.current_lockfile.as_ref(),
            // The whole lockfile, so a filtered-out dependency is not a manifest-only link.
            wanted: inputs.wanted_lockfile(),
        },
        workspace_root: &inputs.projects.workspace_root,
        manifest_links: LinkMaterializedManifestLinks {
            workspace_links: Some(crate::WorkspaceLinks {
                packages: inputs.projects.workspace_packages.as_deref(),
                workspace_dir: inputs.completion.config.workspace_dir
                    .as_deref()
                    .unwrap_or(&inputs.projects.workspace_root),
                catalogs: &inputs.completion.catalogs,
            }),
            included: inputs.projects.included,
            project_manifests: inputs.projects.importers.manifests,
        },
        materialized_project_manifests: &state.project_manifests,
        supported_architectures: inputs.projects.supported_architectures.as_ref(),
    })
    .await?;
    tracing::info!(target: "pnpm::install::phase", phase = "apply.link_projects", elapsed_ms = u64::try_from(phase_start.elapsed().as_millis()).unwrap_or(u64::MAX), "phase complete");

    Ok(())
}

struct CommittedMetadata {
    hoisted_dependencies: HoistedDependencies,
    hoisted_locations: BTreeMap<String, Vec<String>>,
    injected_deps: BTreeMap<String, Vec<String>>,
    deferred_builds: Vec<String>,
}

fn take_committed_metadata(materialized: &mut Materialized) -> CommittedMetadata {
    CommittedMetadata {
        hoisted_dependencies: std::mem::take(&mut materialized.hoisted.dependencies),
        hoisted_locations: std::mem::take(&mut materialized.hoisted.locations),
        injected_deps: std::mem::take(&mut materialized.hoisted.injected_deps),
        deferred_builds: std::mem::take(&mut materialized.deferred_builds),
    }
}

fn commit_apply_state<Reporter: self::Reporter>(
    inputs: &ApplyMaterializationInputs<'_, '_>,
    state: &MaterializedState<'_>,
    metadata: CommittedMetadata,
) -> Result<(), InstallError> {
    let phase_start = std::time::Instant::now();
    let pending_skills = commit_modules_state(CommitModulesStateInputs {
        builds: crate::install::state_options::CommittedBuildState {
            ignored_builds: &inputs.materialized.ignored_builds,
            deferred_builds: metadata.deferred_builds,
            rebuild: inputs.scripts.rebuild.as_ref(),
        },
        tree: crate::install::state_options::ModulesTreeContext {
            config: inputs.completion.config,
            workspace_root: &inputs.projects.workspace_root,
            node_linker: inputs.projects.node_linker,
            included: inputs.projects.included,
        },
        hoisted: pnpm_deps_restorer::InstalledHoistedState {
            dependencies: metadata.hoisted_dependencies,
            locations: metadata.hoisted_locations,
            injected_deps: metadata.injected_deps,
        },
        lockfiles: committed_lockfiles(inputs, state),
        materialized: crate::install::state_options::CommittedProjects {
            manifests: &state.project_manifests,
            skipped: &inputs.materialized.install_skipped,
            frozen: inputs.resolution.frozen,
        },
        prior: crate::install::state_options::PriorModulesState {
            layout: inputs.prior.layout.as_ref(),
            metadata: inputs.prior.metadata.as_ref(),
            is_inconsistent: inputs.prior.is_inconsistent,
            filtered_install: inputs.projects.filtered_install,
        },
        write: inputs.write,
        force_prune: inputs.force_prune(),
    })?;
    tracing::info!(target: "pnpm::install::phase", phase = "apply.commit_modules_state", elapsed_ms = u64::try_from(phase_start.elapsed().as_millis()).unwrap_or(u64::MAX), "phase complete");
    crate::agent_skills::report_pending_skills::<Reporter>(pending_skills);
    run_apply_scripts::<Reporter>(inputs, state)
}

impl ApplyMaterializationInputs<'_, '_> {
    /// Whether the tree this install leaves holds a graph
    /// `strictPeerDependencies` rejected: this install's own, or an earlier
    /// one a filtered install kept in the projects it left alone. Only a full
    /// install that passes clears it. Such a tree gets no workspace state and
    /// never stands in for a missing `pnpm-lock.yaml`.
    pub(super) fn holds_rejected_tree(&self) -> bool {
        self.materialized.peer_issues.strict_failure.is_some()
            || (self.projects.filtered_install
                && self.prior.metadata
                    .as_ref()
                    .is_some_and(|modules| modules.rejected_by_strict_peers.unwrap_or(false)))
    }

    const fn force_prune(&self) -> bool {
        matches!(self.scripts.mutation, crate::ProjectMutation::UninstallSome)
            || self.prior.prune_direct_dependencies
    }
}

fn run_apply_scripts<Reporter: self::Reporter>(
    inputs: &ApplyMaterializationInputs<'_, '_>,
    state: &MaterializedState<'_>,
) -> Result<(), InstallError> {
    run_materialized_project_scripts::<Reporter>(MaterializedProjectScriptsInputs {
        request: crate::install::state_options::ProjectScriptSelection {
            mutation: inputs.scripts.mutation,
            manifest_dir: inputs.scripts.manifest_dir,
            workspace: inputs.scripts.selection.as_ref(),
            rebuild: inputs.scripts.rebuild.as_ref(),
            include_dev: inputs.projects.included.dev_dependencies,
        },
        config: inputs.completion.config,
        node_linker: inputs.projects.node_linker,
        workspace_root: &inputs.projects.workspace_root,

        project_manifests: inputs.projects.importers.manifests,
        materialized_project_manifests: &state.project_manifests,
        materialized_current_lockfile: state.current_lockfile.as_ref(),
        root_preinstall_ran: inputs.scripts.root_preinstall_ran,
    })?;

    Ok(())
}

async fn apply<Reporter: self::Reporter + 'static>(
    mut inputs: ApplyMaterializationInputs<'_, '_>,
) -> Result<(), InstallError> {
    // What this run installed: a `--filter`ed install acts only on its
    // selection, every other one on the whole workspace. The lockfile
    // can hold more, importers a filtered run left alone, or ones
    // `pruneLockfileImporters` has yet to drop.
    let installed_importer_ids =
        inputs.projects.importers.requested_ids.unwrap_or(inputs.projects.importers.real_ids);
    tracing::info!(target: "pnpm::install", "Complete all");

    if complete_resolve_only::<Reporter>(&ResolveOnlyCompletionInputs {
        mode: crate::install::state_options::CompletionMode {
            resolve_only: inputs.mode.resolve_only,
            dry_run: inputs.mode.dry_run,
            peer_issues_sink_is_none: inputs.mode.peer_issues_sink_is_none,
        },
        peers: crate::install::state_options::PeerIssueLockfiles {
            wanted: inputs.resolution.existing_wanted,
            fresh: inputs.materialized.fresh_lockfile.as_ref(),
            importer_ids: &inputs.materialized.peer_issues.importer_ids,
        },

        prefix: &inputs.completion.prefix,
        config: inputs.completion.config,
        peer_workspace: peer_report_workspace(&inputs),
        installed_importer_ids,
    })? {
        return Ok(());
    }

    let metadata = take_committed_metadata(&mut inputs.materialized);
    let state = select_apply_state(&inputs);

    link_apply_projects::<Reporter>(&inputs, &state).await?;

    commit_apply_state::<Reporter>(&inputs, &state, metadata)?;

    let materialized_dirs = filtered_materialized_dirs(&inputs, &state);
    let MaterializedState {
        selected_current_lockfile,
        current_lockfile,
        ..
    } = state;
    finish_apply::<Reporter>(
        inputs,
        materialized_dirs.as_ref(),
        (selected_current_lockfile, current_lockfile),
    )
}

/// The resolve-only run's peer workspace: it installs nothing, so siblings
/// answer from their wanted lockfiles.
fn peer_report_workspace<'a>(
    inputs: &'a ApplyMaterializationInputs<'_, '_>,
) -> crate::peer_dependency_issues::PeerReportWorkspace<'a> {
    crate::peer_dependency_issues::PeerReportWorkspace {
        lockfile_dir: &inputs.projects.workspace_root,
        catalogs: inputs.completion.catalog_context_present.then_some(&inputs.completion.catalogs),
        project_manifests: inputs.projects.importers.declared_manifests.as_slice(),
        sibling_lockfile: crate::peer_dependency_issues::SiblingLockfile::Wanted,
    }
}

/// The projects a filtered install materialized, the only ones it vouches
/// for. `None` for an install of every project.
fn filtered_materialized_dirs(
    inputs: &ApplyMaterializationInputs<'_, '_>,
    state: &MaterializedState<'_>,
) -> Option<HashSet<PathBuf>> {
    inputs.projects.importers.requested_ids.map(|_| {
        state.project_manifests
            .iter()
            .map(|(project_dir, _)| project_dir.clone())
            .collect()
    })
}

fn finish_apply<Reporter: self::Reporter>(
    mut inputs: ApplyMaterializationInputs<'_, '_>,
    materialized_dirs: Option<&HashSet<PathBuf>>,
    (selected_current_lockfile, current_lockfile): (Option<Lockfile>, Option<Lockfile>),
) -> Result<(), InstallError> {
    let installed_importer_ids =
        inputs.projects.importers.requested_ids.unwrap_or(inputs.projects.importers.real_ids);
    let summary = install_summary(&mut inputs, installed_importer_ids);
    let peer_catalogs =
        inputs.completion.catalog_context_present.then_some(&inputs.completion.catalogs);
    // Nothing below reads the materialized lockfiles, and each holds a
    // workspace-scale importer map.
    pnpm_fs::background_drop((
        selected_current_lockfile,
        current_lockfile,
        inputs.prior.lockfile.take(),
    ));

    let holds_rejected_tree = inputs.holds_rejected_tree();
    let peer_issues = std::mem::take(&mut inputs.materialized.peer_issues);
    if !holds_rejected_tree
        && inputs.completion.save_workspace_state
        // Refreshing the root here would hide stale bins and leftover links in
        // unselected projects from the next install.
        && !(inputs.projects.filtered_install && inputs.prior.tree_is_unproven())
    {
        write_applied_workspace_state::<Reporter>(&inputs, materialized_dirs);
    }

    let completion = report_install_completion::<Reporter>(ReportInstallCompletionInputs {
        workspace: crate::install::state_options::CompletionWorkspace {
            config: inputs.completion.config,
            catalogs: peer_catalogs,
            workspace_root: &inputs.projects.workspace_root,
            workspace_manifest_dir: &inputs.completion.workspace_manifest_dir,
            project_manifests: inputs.projects.importers.declared_manifests.as_slice(),
        },

        summary,
        ignored_builds: inputs.materialized.ignored_builds,
        verified_file_integrity_baseline: inputs.completion.verified_file_integrity_baseline,
        resolved_lockfile: inputs.materialized.fresh_lockfile.as_ref(),
        peer_issues,
        installed_importer_ids,
        can_prompt: inputs.completion.can_prompt,
    });
    pnpm_fs::background_drop(inputs.materialized.fresh_lockfile);
    completion
}

/// The `pnpm:summary` that closes the install.
fn install_summary(
    inputs: &mut ApplyMaterializationInputs<'_, '_>,
    installed_importer_ids: &HashSet<String>,
) -> SummaryLog {
    SummaryLog {
        level: LogLevel::Debug,
        new_projects: Some(new_projects(inputs, installed_importer_ids)),
        project_names: project_names(inputs),
        prefix: std::mem::take(&mut inputs.completion.prefix),
    }
}

/// See [`SummaryLog::new_projects`]. A project had no previous install
/// when the current lockfile has no importer for it. A previous install
/// that had nothing to install writes no current lockfile, so without one
/// the projects its workspace state proved installed are not new.
fn new_projects(
    inputs: &ApplyMaterializationInputs<'_, '_>,
    installed_importer_ids: &HashSet<String>,
) -> Vec<String> {
    let importers = &inputs.projects.importers;
    let had_previous_install = |importer_id: &str| match &inputs.prior.lockfile {
        Some(previous) => previous.importers.contains_key(importer_id),
        None => inputs.prior.workspace_state
            .as_ref()
            .and_then(|state| state.validation.as_ref())
            .is_some_and(|validation| validation.manifests.contains_key(importer_id)),
    };
    importers.manifests
        .iter()
        .filter(|(project_dir, _)| {
            let importer_id = pnpm_workspace::importer_id_from_root_dir(
                &inputs.projects.workspace_root,
                project_dir,
            );
            installed_importer_ids.contains(&importer_id) && !had_previous_install(&importer_id)
        })
        .map(|(project_dir, _)| project_dir.to_string_lossy().into_owned())
        .collect()
}

/// See [`SummaryLog::project_names`].
fn project_names(inputs: &ApplyMaterializationInputs<'_, '_>) -> Option<BTreeMap<String, String>> {
    let importers = &inputs.projects.importers;
    if importers.real_ids.len() < 2 {
        return None;
    }
    let names = importers.manifests
        .iter()
        .filter_map(|(project_dir, manifest)| {
            let name = manifest.value().get("name")?.as_str()?;
            Some((project_dir.to_string_lossy().into_owned(), name.to_string()))
        })
        .collect();
    Some(names)
}

/// The settings an install's state write takes from the run. See
/// [`CarriedSettings`].
fn applied_carried_settings<'a>(
    inputs: &'a ApplyMaterializationInputs<'_, '_>,
) -> CarriedSettings<'a> {
    let config = inputs.completion.config;
    let resolved = inputs.materialized.fresh_lockfile.as_ref();
    let lockfile = resolved.or(inputs.resolution.loaded);
    let resolution = match (resolved.is_some(), inputs.projects.filtered_install) {
        (false, _) => ResolvedImporters::None,
        (true, true) => ResolvedImporters::Selected,
        (true, false) => ResolvedImporters::All,
    };
    CarriedSettings::after_install(
        config,
        lockfile,
        inputs.resolution.locked_registry_routes.as_ref(),
        resolution,
        inputs.resolution.trust_lockfile,
        (config.auto_dedupe && resolved.is_some()).then_some(true),
    )
}

// Publish workspace freshness only after modules.yaml and the current lockfile are committed.
fn write_applied_workspace_state<Reporter: self::Reporter>(
    inputs: &ApplyMaterializationInputs<'_, '_>,
    materialized_dirs: Option<&HashSet<PathBuf>>,
) {
    let phase_start = std::time::Instant::now();
    let config = inputs.completion.config;
    let modules_dir = config.workspace_state_modules_dir(&inputs.projects.workspace_root);
    let previous = CarriedSettings::previous_state(
        config,
        inputs.prior.workspace_state.as_deref(),
        materialized_dirs,
    );
    let carried = applied_carried_settings(inputs)
        .after_partial_install(config, previous, materialized_dirs.is_some());
    let vouched =
        materialized_dirs.map_or(Vouched::All, |dirs| Vouched::Projects { dirs, previous });
    let state = recorded_workspace_state(&StateWrite {
        workspace_root: &inputs.projects.workspace_root,
        config,
        layout: crate::RepeatInstallLayout {
            node_linker: inputs.projects.node_linker,
            included: inputs.projects.included,
            supported_architectures: inputs.projects.supported_architectures.as_ref(),
        },
        catalogs: &inputs.completion.catalogs,
        projects: crate::install::StateProjects {
            manifests: inputs.projects.importers.declared_manifests,
            workspace_projects: inputs.projects.importers.workspace_projects,
            lockfile: inputs.wanted_lockfile(),
        },
        filesystem_now_ms: filesystem_now_ms_in_modules(&modules_dir),
        carried,
        vouched: &vouched,
    });
    update_workspace_state_or_warn::<Reporter>(
        &inputs.projects.workspace_root,
        &state,
        inputs.completion.config,
    );
    tracing::info!(target: "pnpm::install::phase", phase = "apply.workspace_state", elapsed_ms = u64::try_from(phase_start.elapsed().as_millis()).unwrap_or(u64::MAX), "phase complete");
}
