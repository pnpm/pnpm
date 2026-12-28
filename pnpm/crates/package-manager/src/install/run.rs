pub(crate) use fast_path::{
    check_strict_dep_builds_for_fast_path,
    register_workspace_in_store,
};
pub(crate) use manifests::hook_one_manifest;
pub use missing_project_overrides::MissingProjectOverrides;
pub(crate) use mode::WorkspaceManifestRollbackGuard;
pub(crate) use validate_frozen::PreparedFrozenRun;
pub use validate_frozen::{
    FrozenVirtualStoreClean,
    PreparedFrozenInstall,
};
pub(super) use verification::Verification;

mod fast_path;
use fast_path::lock_store;

mod dispatch;

mod manifests;

mod wanted;

mod lockfile_load;

mod importer_selection;
mod workspace;
use workspace::InstallWorkspace;

mod auto_dedupe;
mod custom_fetcher_reuse;
mod execution;
mod manifest_validation;
mod materialization_inputs;
mod missing_project_overrides;
mod mode;
mod store_fetch;
use mode::RunMode;
mod frozen_local_tarballs;
mod owned;
use owned::InstallOwned;
mod pre_resolution;
mod settled;
mod time_machine_capture;
mod uninstall_hooks;
mod up_to_date_scripts;
mod validate_frozen;
mod verification;
use super::{
    Install,
    InstallError,
    InstallRunOptions,
    configured_or_discovered_workspace_dir,
    lockfile_root_dir,
};
use crate::{
    PolicyExcludes,
    PreferredVersionsOverride,
    ProjectMutation,
    UpdateSeedPolicy,
    catalog_cleanup::{
        checks_workspace_entries,
        lockfile_catalogs,
        post_install_prune,
        repeat_install_trust_warning,
        write_workspace_catalogs,
        write_workspace_catalogs_selected,
    },
};
use pnpm_config::Config;
use pnpm_lockfile::Lockfile;
use pnpm_package_manifest::DependencyGroup;
use pnpm_reporter::Reporter;
use std::{
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

impl<'a, DependencyGroupList> Install<'a, DependencyGroupList>
where
    DependencyGroupList: IntoIterator<Item = DependencyGroup>,
{
    pub(crate) async fn run_with_tool_resolver<Reporter: self::Reporter + 'static>(
        self,
        tool_resolver: Option<crate::SharedToolResolver>,
    ) -> Result<(), InstallError> {
        Box::pin(self.run_inner_with_tool_resolver::<Reporter>(
            InstallRunOptions::default(),
            tool_resolver,
        ))
        .await
    }

    pub(crate) async fn run_selected_with_tool_resolver<Reporter: self::Reporter + 'static>(
        self,
        selection: super::WorkspaceInstallSelection<'_>,
        tool_resolver: Option<crate::SharedToolResolver>,
    ) -> Result<(), InstallError> {
        let options = InstallRunOptions { selection: Some(selection), ..Default::default() };
        Box::pin(self.run_inner_with_tool_resolver::<Reporter>(options, tool_resolver)).await
    }

    /// Runs the install, then the passes over what it wrote: deleting the
    /// per-branch lockfiles it has just folded into the wanted lockfile,
    /// and pruning the `pnpm-workspace.yaml` exclude entries that lockfile
    /// no longer resolves.
    ///
    /// Both live out here because every success path of
    /// [`Self::run_inner_impl`] (including the short-circuits that do
    /// nothing but rewrite the lockfile) has to run them.
    pub(crate) async fn run_inner<Reporter: self::Reporter + 'static>(
        self,
        options: InstallRunOptions<'a, '_>,
    ) -> Result<(), InstallError> {
        Box::pin(self.run_inner_with_tool_resolver::<Reporter>(options, None)).await
    }

    async fn run_inner_with_tool_resolver<Reporter: self::Reporter + 'static>(
        self,
        options: InstallRunOptions<'a, '_>,
        tool_resolver: Option<crate::SharedToolResolver>,
    ) -> Result<(), InstallError> {
        pnpm_deps_restorer::SideEffectsCacheKey::check(self.context.config)
            .map_err(InstallError::SideEffectsCacheKey)?;
        let store_lock = lock_store::<Reporter>(self.context.config)?;
        let mut time_machine_exclusions = super::time_machine::TimeMachineExclusions::empty();
        // The branch lockfiles become disposable only once the merge has
        // been written for good. An install that neither reads nor saves a
        // lockfile never merged them, and one that only reports what it
        // would do never writes it, deleting them in either case drops
        // resolutions no file is left holding.
        let merge_will_be_saved = self.context.config.merge_git_branch_lockfiles
            && !matches!(self.context.lockfile, pnpm_lockfile::MaybeLazyLockfile::Loaded(None))
            && self.context.config.lockfile
            && options.save.writes_lockfile()
            && !self.execution.dry_run;
        let branch_lockfiles_to_clean = merge_will_be_saved
            .then(|| {
                let manifest_dir = self.context.manifest
                    .path()
                    .parent()
                    .expect("manifest path always has a parent dir");
                lockfile_root_dir(self.context.config, manifest_dir)
                    .map_err(InstallError::FindWorkspaceDir)
            })
            .transpose()?;
        let prune_excludes = self.prunes_workspace_excludes(&options);
        let result = Box::pin(self.run_inner_and_cleanup::<Reporter>(
            options,
            tool_resolver,
            branch_lockfiles_to_clean,
            prune_excludes,
            &mut time_machine_exclusions,
        ))
        .await;
        drop(store_lock);
        time_machine_exclusions.apply::<Reporter>().await;
        result
    }

    async fn run_inner_and_cleanup<Reporter: self::Reporter + 'static>(
        self,
        options: InstallRunOptions<'a, '_>,
        tool_resolver: Option<crate::SharedToolResolver>,
        branch_lockfiles_to_clean: Option<PathBuf>,
        prune_excludes: bool,
        time_machine_exclusions: &mut super::time_machine::TimeMachineExclusions,
    ) -> Result<(), InstallError> {
        let (config, manifest) = (self.context.config, self.context.manifest);
        let wanted = self.context.lockfile;
        let record_state = self.records_pruned_exclusions(&options);
        let outcome = Box::pin(self.run_inner_impl::<Reporter>(
            options,
            tool_resolver,
            time_machine_exclusions,
        ))
        .await?;
        if let Some(lockfile_dir) = branch_lockfiles_to_clean {
            Lockfile::clean_git_branch_lockfiles(&lockfile_dir)
                .map_err(InstallError::CleanGitBranchLockfiles)?;
        }
        if !prune_excludes {
            return Ok(());
        }
        let InstallRunOutcome::LockfileSettled { workspace_manifest_dir } = outcome else {
            if let Some(message) = repeat_install_trust_warning(config, manifest, wanted) {
                pnpm_reporter::emit_global_warning::<Reporter>(&message);
            }
            return Ok(());
        };
        let installed = record_state
            .then(|| {
                super::InstalledWorkspaceState::from_project(
                    config.lockfile_dir_for(&workspace_manifest_dir),
                    config,
                )
            })
            .flatten();
        let pruned =
            post_install_prune::<Reporter>(config, Some(&workspace_manifest_dir), manifest)
                .map_err(InstallError::WriteWorkspaceManifest)?;
        if let Some(installed) = installed {
            installed.record_pruned_exclusions::<Reporter>(config, &pruned);
        }
        Ok(())
    }

    fn records_pruned_exclusions(&self, options: &InstallRunOptions<'_, '_>) -> bool {
        let config = self.context.config;
        options.save.workspace_state
            && config.shares_one_lockfile()
            && crate::PrunedInstallExclusions::enabled(config)
            && !mode::effective_lockfile_only(
                config,
                self.execution.lockfile_only,
                options.rebuild.as_ref(),
            )
    }

    /// Whether this run owes the [`post_install_prune`] pass over the
    /// `minimumReleaseAgeExclude` / `trustPolicyExclude` lists and the
    /// permission entries. `add`, `update` and `remove` run it
    /// themselves once their manifest edits are persisted; the
    /// whole-workspace commands (`install`, `dedupe`) have only this run
    /// to do it. It reads the lockfile back from disk, so the gates of
    /// the branch-lockfile cleanup apply: a run that leaves the lockfile
    /// untouched or only reports gives it nothing new to see.
    fn prunes_workspace_excludes(&self, options: &InstallRunOptions<'_, '_>) -> bool {
        self.lockfile_policy.excludes == PolicyExcludes::Persist
            && matches!(self.execution.mutation, ProjectMutation::InstallWorkspace)
            && self.context.config.lockfile
            && options.save.writes_lockfile()
            && !self.execution.dry_run
            && checks_workspace_entries(self.context.config)
    }

    /// Separate what every phase reads from what one of them consumes.
    fn split(self) -> (InstallView<'a>, InstallOwned) {
        (
            InstallView {
                context: self.context,
                lockfile_policy: self.lockfile_policy,
                execution: self.execution,
            },
            InstallOwned {
                tarball_mem_cache: self.fetching.tarball_mem_cache,
                http_client_arc: self.fetching.http_client_arc,
                projects: super::InstallProjects {
                    dependency_groups: self.projects.dependency_groups.into_iter().collect(),
                    supported_architectures: self.projects.supported_architectures,
                    catalogs_override: self.projects.catalogs_override,
                    pnpmfile_hook_override: self.projects.pnpmfile_hook_override,
                    workspace_projects_override: self.projects.workspace_projects_override,
                    dedicated: self.projects.dedicated,
                    discovered_workspace: self.projects.discovered_workspace,
                },
                resolution: self.resolution,
                tool_resolver: None,
            },
        )
    }

    async fn run_inner_impl<Reporter: self::Reporter + 'static>(
        self,
        options: InstallRunOptions<'a, '_>,
        tool_resolver: Option<crate::SharedToolResolver>,
        time_machine_exclusions: &mut super::time_machine::TimeMachineExclusions,
    ) -> Result<InstallRunOutcome, InstallError> {
        let (install, mut owned) = self.split();
        owned.tool_resolver = tool_resolver;
        install.context.http_client.set_warning_handler(
            pnpm_reporter::emit_global_warning::<Reporter>,
        );
        owned.http_client_arc.set_warning_handler(pnpm_reporter::emit_global_warning::<Reporter>);
        let mode = RunMode::settle(install, &owned, &options)?;
        owned.projects.dependency_groups =
            super::project_dependency_groups(std::mem::take(&mut owned.projects.dependency_groups));
        let rollback_guard = if install.should_prune_catalogs(&options) {
            install.prune_workspace_catalogs(
                &options,
                owned.projects.workspace_projects_override.as_deref(),
            )?
        } else {
            None
        };
        let mut workspace = InstallWorkspace::discover::<Reporter>(install, &mut owned, &options)?;
        let loaded_workspace_projects = workspace.loaded_workspace.projects.take();
        let fetches_into_store = mode.fetches_into_store(install.execution);
        let outcome = Box::pin(
            RunExecution {
                install,
                owned,
                prefetch_downloads: fetches_into_store.then(Default::default),
                store_verification: fetches_into_store.then(Default::default),
                mode,
                workspace,
                options,
                loaded_workspace_projects: loaded_workspace_projects.as_deref(),
            }
            .run::<Reporter>(time_machine_exclusions),
        )
        .await?;
        if let Some(guard) = rollback_guard {
            guard.commit();
        }
        Ok(outcome)
    }
}

struct RunExecution<'a> {
    install: InstallView<'a>,
    owned: InstallOwned,
    mode: RunMode,
    /// See [`crate::PrefetchDownloads`]; `Some` for a run that fetches into
    /// the store.
    prefetch_downloads: Option<Arc<crate::PrefetchDownloads>>,
    /// See [`crate::StoreVerification`]; `Some` for a run that fetches into the store.
    store_verification: Option<Arc<crate::StoreVerification>>,
    workspace: InstallWorkspace<'a>,
    options: InstallRunOptions<'a, 'a>,
    loaded_workspace_projects: Option<&'a [pnpm_workspace::Project]>,
}

/// How far [`Install::run_inner_impl`] got, for the passes
/// [`Install::run_inner`] runs over what it wrote.
enum InstallRunOutcome {
    /// The repeat-install fast path found nothing to do; no file changed.
    AlreadyUpToDate,
    /// The run settled the wanted lockfile, rewriting it wherever it had
    /// drifted, so the exclude lists in `pnpm-workspace.yaml` under
    /// `workspace_manifest_dir` may now name versions nothing resolves.
    LockfileSettled { workspace_manifest_dir: PathBuf },
}

#[derive(Clone, Copy)]
pub(super) struct InstallView<'a> {
    pub(super) context: super::InstallInvocation<'a>,
    pub(super) lockfile_policy: InstallLockfilePolicy,
    pub(super) execution: InstallExecution,
}

impl InstallView<'_> {
    fn should_prune_catalogs(&self, options: &InstallRunOptions<'_, '_>) -> bool {
        self.context.config.catalog_prune
            && options.save.writes_lockfile()
            && !self.execution.dry_run
            && self.execution.mutation.is_full_install()
    }

    fn prune_workspace_catalogs(
        &self,
        options: &InstallRunOptions<'_, '_>,
        workspace_projects_override: Option<&[pnpm_workspace::Project]>,
    ) -> Result<Option<WorkspaceManifestRollbackGuard>, InstallError> {
        let manifest_dir = self.context.manifest
            .path()
            .parent()
            .expect("manifest path always has a parent dir");
        let Some(workspace_dir) =
            configured_or_discovered_workspace_dir(self.context.config, manifest_dir)
                .map_err(InstallError::FindWorkspaceDir)?
        else {
            return Ok(None);
        };
        let snapshot = WorkspaceManifestRollbackGuard::snapshot(
            &workspace_dir,
            &pnpm_catalogs_types::Catalogs::new(),
        )
        .map_err(InstallError::WriteWorkspaceManifest)?;
        let selected_projects = workspace_projects_override.or_else(|| {
            options.selection.as_ref().map(|s| s.all_projects)
        });
        // A frozen install cannot rewrite the lockfile, so it keeps the
        // entries the lockfile records even if no project on disk references them.
        let kept_catalogs = if self.lockfile_policy.frozen {
            self.context.lockfile
                .get()
                .map_err(InstallError::LoadWantedLockfile)?
                .and_then(lockfile_catalogs)
        } else {
            None
        };
        write_pruned_catalogs(
            self.context.config,
            self.context.manifest,
            &workspace_dir,
            selected_projects,
            kept_catalogs.as_ref(),
        )?;
        Ok(WorkspaceManifestRollbackGuard::new(snapshot))
    }
}

fn write_pruned_catalogs(
    config: &pnpm_config::Config,
    manifest: &pnpm_package_manifest::PackageManifest,
    workspace_dir: &Path,
    selected_projects: Option<&[pnpm_workspace::Project]>,
    kept_catalogs: Option<&pnpm_catalogs_types::Catalogs>,
) -> Result<(), InstallError> {
    if let Some(projects) = selected_projects {
        write_workspace_catalogs_selected(
            config,
            workspace_dir,
            &pnpm_catalogs_types::Catalogs::new(),
            kept_catalogs,
            projects,
        )
    } else {
        write_workspace_catalogs(
            config,
            Some(workspace_dir),
            &pnpm_catalogs_types::Catalogs::new(),
            kept_catalogs,
            manifest,
        )
    }
    .map_err(InstallError::WriteWorkspaceManifest)
}

#[derive(Clone, Copy)]
#[expect(clippy::struct_excessive_bools, reason = "the lockfile flags of an install")]
pub struct InstallLockfilePolicy {
    pub frozen: bool,
    pub prefer_frozen: Option<bool>,
    pub ignore_manifest_check: bool,
    /// Do not compare the settings the lockfile records with the current
    /// ones. A mismatch neither fails a frozen install nor makes the install
    /// resolve again. The current overrides still apply to the project
    /// manifests, so a changed override still makes them outdated.
    pub ignore_settings_check: bool,
    pub trust: bool,
    pub update_checksums: bool,
    pub excludes: PolicyExcludes,
    /// Turns off both repeat-install short-circuits: the workspace-state
    /// check before any install setup, and the "nothing to materialize"
    /// return once the lockfile has been verified against the manifests.
    pub disable_optimistic_repeat: bool,
}

impl InstallLockfilePolicy {
    /// The starting point a plain `install` and the install a `remove` runs
    /// share; the specialized entry points override what they change.
    #[must_use]
    pub fn plain(config: &Config) -> Self {
        Self {
            frozen: false,
            prefer_frozen: None,
            ignore_manifest_check: false,
            ignore_settings_check: false,
            trust: config.trust_lockfile,
            update_checksums: false,
            excludes: PolicyExcludes::Skip,
            disable_optimistic_repeat: false,
        }
    }
}

#[derive(Clone, Copy)]
#[expect(clippy::struct_excessive_bools, reason = "the execution switches of an install")]
pub struct InstallExecution {
    pub skip_runtimes: bool,
    pub mutation: crate::ProjectMutation,
    pub installs_only: bool,
    pub node_linker: pnpm_config::NodeLinker,
    pub lockfile_only: bool,
    pub dry_run: bool,
}

#[derive(Default)]
pub struct ResolutionInputs {
    pub update_seed_policy: UpdateSeedPolicy,
    pub local_filesystem_policy: pnpm_resolving_local_resolver::LocalFilesystemPolicy,
    pub preferred_versions_override: Option<PreferredVersionsOverride>,
    pub auth_override: Option<Arc<pnpm_network::AuthHeaders>>,
    pub observer: Option<Arc<dyn crate::ResolutionObserver>>,
    pub peer_issues_sink: Option<crate::PeerIssuesSink>,
    pub deps_requiring_build_sink: Option<crate::DepsRequiringBuildSink>,
}

fn reject_frozen_with_update_checksums(
    update_checksums: bool,
    frozen_lockfile: bool,
) -> Result<(), InstallError> {
    if update_checksums && frozen_lockfile {
        return Err(InstallError::FrozenLockfileWithUpdateChecksums);
    }
    Ok(())
}
