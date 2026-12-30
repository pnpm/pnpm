//! The materialization's inputs, built from the parts of the run.

use super::{
    super::prepare_modules_state::prior_hoisted_locations,
    Verification,
    dispatch::Dispatched,
    lockfile_load::Loaded,
    wanted::Lockfiles,
    workspace::InstallScope,
};
use crate::RebuildOptions;
use pnpm_modules_yaml::IncludedDependencies;
use pnpm_package_manifest::PackageManifest;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::AtomicU8,
    },
};

impl super::workspace::InstallWorkspace<'_> {
    /// The install's borrowed and `Copy` inputs, as one value every phase reads.
    pub(super) fn materialization_lockfiles<'r, 'install>(
        &'r self,
        loaded: &'r mut Loaded<'_>,
        lockfiles: &'r Lockfiles<'_>,
        (dispatched, verification): (&mut Dispatched<'install>, Verification),
    ) -> super::super::materialize::MaterializationLockfiles<'r, 'install> {
        super::super::materialize::MaterializationLockfiles {
            wanted: lockfiles.wanted.get(),
            wanted_shared: lockfiles.wanted.loader_handle(loaded.wanted.shared.take()),
            merge_wanted: loaded.wanted.merge,
            current: loaded.current.as_ref(),
            locked_registries: self.loaded_workspace.locked_registry_routes.as_ref(),
            verification,
            verification_override: dispatched.modules
                .lockfile_verification_override
                .take(),
        }
    }

    /// Sets [`MaterializationResolution::strict_peers`] for a run that
    /// [`super::RunExecution::strict_peer_siblings`] lets fail early.
    ///
    /// [`MaterializationResolution::strict_peers`]: crate::install::materialize::MaterializationResolution::strict_peers
    pub(super) fn strict_peers<'r>(
        &'r self,
        mut resolution: crate::install::materialize::MaterializationResolution<'r>,
        scope: &'r InstallScope<'_>,
        siblings: Option<StrictPeerSiblings>,
    ) -> crate::install::materialize::MaterializationResolution<'r> {
        resolution.strict_peers =
            siblings.map(|siblings| crate::peer_dependency_issues::StrictPeerCheck {
                installed_importer_ids: scope.importers.requested_importer_ids
                    .as_ref()
                    .unwrap_or(&scope.importers.real_importer_ids),
                workspace: crate::peer_dependency_issues::PeerReportWorkspace {
                    lockfile_dir: &self.dirs.workspace_root,
                    catalogs: self.catalog_context_present.then_some(&self.catalogs),
                    project_manifests: scope.declared_manifests().as_slice(),
                    sibling_lockfile: siblings.lockfile,
                },
                dependencies_installed: siblings.installed,
            });
        resolution
    }
    pub(super) fn materialization_workspace<'r>(
        &'r self,
        (dependency_groups, lockfile_specifier_project_manifests): (
            Vec<pnpm_package_manifest::DependencyGroup>,
            Option<Vec<(PathBuf, PackageManifest)>>,
        ),
        (project_manifests, workspace_projects): (
            &'r [(PathBuf, &'r PackageManifest)],
            Option<&'r [pnpm_workspace::Project]>,
        ),
        scope: &'r InstallScope<'_>,
        direct_dependency_filter: Option<&'r crate::DirectDependencyFilter>,
    ) -> crate::install::materialize::MaterializationWorkspace<'r> {
        crate::install::materialize::MaterializationWorkspace {
            dependency_groups,
            project_manifests,
            lockfile_specifier_project_manifests,
            workspace_packages: self.loaded_workspace
                .packages_of(workspace_projects)
                .map(crate::install::materialize::WorkspacePackageSource::Shared)
                .unwrap_or(crate::install::materialize::WorkspacePackageSource::Projects(
                    workspace_projects,
                )),
            importers: crate::install::materialize::MaterializationImporters {
                requested_ids: scope.importers.requested_importer_ids.as_ref(),
                real_ids: &scope.importers.real_importer_ids,
                direct_dependency_filter,
            },
            workspace_root: &self.dirs.workspace_root,
            catalogs: &self.catalogs,
        }
    }
}

impl Dispatched<'_> {
    pub(super) fn materialization_modules<'r>(
        &'r self,
        (included, rebuild): (IncludedDependencies, Option<&'r RebuildOptions>),
        prune: pnpm_deps_restorer::PruneTreeOptions<'r>,
        logged_methods: &'r AtomicU8,
    ) -> crate::install::materialize::MaterializationModules<'r> {
        let prior_modules = self.modules.previous_modules_metadata.as_ref();
        crate::install::materialize::MaterializationModules {
            included,
            rebuild,
            modules_manifest: self.modules.old_modules.as_ref(),
            prior_hoisted_dependencies: prior_modules.map(|modules| &modules.hoisted_dependencies),
            prior_hoisted_locations: prior_hoisted_locations(prior_modules),
            prune,
            prior_changes: self.modules.prior_changes,
            logged_methods,
        }
    }
}

impl super::mode::RunMode {
    pub(super) fn materialization_execution<'r>(
        &mut self,
        (owned, execution): (&'r super::owned::InstallOwned, super::InstallExecution),
        options: &super::super::InstallRunOptions<'_, '_>,
        take_frozen_path: bool,
        early_host_detection: Option<pnpm_deps_restorer::materialization_plan::HostDetection>,
        prefix: &'r str,
    ) -> crate::install::materialize::MaterializationExecution<'r> {
        crate::install::materialize::MaterializationExecution {
            effective_node_version: self.effective_node_version.take(),
            take_frozen_path,
            supported_architectures: owned.projects.supported_architectures.as_ref(),
            early_host_detection,
            resolve_only: self.resolve_only(execution),
            can_prompt: self.can_prompt,
            save_lockfile: options.save.lockfile,
            prefix,
        }
    }
}

impl From<&super::owned::InstallOwned> for crate::install::materialize::MaterializationDownloads {
    fn from(owned: &super::owned::InstallOwned) -> Self {
        Self {
            tarball_mem_cache: Arc::clone(&owned.tarball_mem_cache),
            prefetch_downloads: None,
            store_verification: None,
            http_client_arc: Arc::clone(&owned.http_client_arc),
            fetch_caches: owned.shared_caches().map(|caches| caches.fetch.clone()),
            tool_resolver: owned.tool_resolver.clone(),
        }
    }
}

impl Lockfiles<'_> {
    pub(super) fn write_policy(
        &self,
        save: bool,
    ) -> crate::install::state_options::LockfileWritePolicy {
        crate::install::state_options::LockfileWritePolicy {
            synthesized_from_current: self.wanted.synthesized_from_current(),
            fast_updated: self.wanted.was_fast_updated(),
            save,
        }
    }
}

/// See [`super::RunExecution::strict_peer_siblings`].
pub(super) struct StrictPeerSiblings {
    lockfile: crate::peer_dependency_issues::SiblingLockfile,
    installed: Option<crate::WorkspaceDependenciesInstalled>,
}

impl super::RunExecution<'_> {
    /// The sibling lockfiles a strict install checks its peers against
    /// before it saves the lockfile, and the sibling installs it waits for
    /// first. `None` when the check must not run there: a dry run saves
    /// nothing, and a programmatic peer-issue query must not fail over the
    /// issues it asked for.
    pub(super) fn strict_peer_siblings(&self) -> Option<StrictPeerSiblings> {
        let checks = self.install.context.config.strict_peer_dependencies
            && !self.install.execution.dry_run
            && self.mode.peer_issues_sink_is_none;
        checks.then(|| StrictPeerSiblings {
            lockfile: if self.mode.resolve_only {
                crate::peer_dependency_issues::SiblingLockfile::Wanted
            } else {
                crate::peer_dependency_issues::SiblingLockfile::Installed
            },
            installed: self.owned.projects.dedicated
                .as_ref()
                .and_then(|dedicated| dedicated.dependencies_installed.clone()),
        })
    }

    const fn prune_direct_dependencies(&self) -> bool {
        self.options.manifests.prune_direct_dependencies
            || self.install.context.config.prune_direct_dependencies
    }

    /// The workspace state is missing after an install that stopped before it
    /// recorded the tree, and marked filtered while a project is unproven.
    /// Either way `node_modules` can hold links that no record lists.
    fn extraneous_entries(
        &self,
        workspace_state: Option<&pnpm_workspace_state::WorkspaceState>,
    ) -> pnpm_deps_restorer::ExtraneousEntries {
        let unrecorded_links = workspace_state.is_none_or(|state| state.filtered_install);
        if self.prune_direct_dependencies() {
            pnpm_deps_restorer::ExtraneousEntries::RemoveAll
        } else if self.options.rebuild.is_none()
            && (unrecorded_links || self.install.context.config.force)
        {
            pnpm_deps_restorer::ExtraneousEntries::RemoveInstalled
        } else {
            pnpm_deps_restorer::ExtraneousEntries::Keep
        }
    }

    pub(super) fn prune_tree_options<'r>(
        &self,
        scope: &'r InstallScope<'_>,
        workspace_state: Option<&pnpm_workspace_state::WorkspaceState>,
    ) -> pnpm_deps_restorer::PruneTreeOptions<'r> {
        pnpm_deps_restorer::PruneTreeOptions {
            orphans: !scope.importers.filtered_install,
            extraneous: self.extraneous_entries(workspace_state),
            importer_ids: scope.importers.requested_importer_ids.as_ref(),
        }
    }

    pub(super) fn take_apply_prior_state(
        &self,
        loaded: &mut Loaded<'_>,
        modules: super::super::prepare_modules_state::PreparedModulesState<'_>,
    ) -> crate::install::state_options::ApplyPriorState {
        crate::install::state_options::ApplyPriorState {
            lockfile: loaded.current.take(),
            layout: modules.old_modules,
            metadata: modules.previous_modules_metadata,
            is_inconsistent: modules.is_inconsistent,
            tree_moved: modules.prior_changes.moved,
            workspace_state: modules.workspace_state,
            prune_direct_dependencies: self.prune_direct_dependencies(),
        }
    }
}
