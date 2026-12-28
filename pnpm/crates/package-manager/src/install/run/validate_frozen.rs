//! Pre-clean frozen-lockfile validation and hook reuse for `pnpm ci`.
//!
//! Runs every read-only gate that rejects an invalid, missing, or outdated
//! frozen lockfile before `pnpm ci` removes `node_modules`, and returns the
//! hooked manifests and `preResolution` result so the subsequent install runs
//! each hook once.

mod checks;
#[cfg(test)]
mod tests;

use super::{
    super::{
        Install,
        InstallError,
        InstallManifestOptions,
        InstallRunOptions,
    },
    RunExecution,
    Verification,
    lockfile_load::{
        Loaded,
        join_current_lockfile_load,
        load_hooked_manifests,
        load_wanted_lockfile,
        spawn_current_lockfile_load,
    },
    manifests::HookedManifests,
    mode::RunMode,
    pre_resolution::run_pre_resolution_hook_and_enrich,
    reject_frozen_with_update_checksums,
    settled::Settled,
    wanted::settle_wanted_lockfile,
    workspace::{
        InstallScope,
        InstallWorkspace,
        report_install_scope_cycles,
        workspace_projects,
    },
};
use crate::{
    LockfileVerificationOverride,
    WorkspaceInstallSelection,
};
use checks::verify_settled_frozen_path;
use pnpm_lockfile::Lockfile;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_reporter::LogEvent;
use std::{
    collections::HashSet,
    marker::PhantomData,
    path::PathBuf,
    sync::Arc,
};

/// Whether `pnpm ci`'s cleanup step removes or preserves the virtual store's
/// current lockfile (`<install_state_dir>/lock.yaml`).
#[derive(Debug, Clone, Copy)]
pub enum FrozenVirtualStoreClean {
    RemovesVirtualStore,
    PreservesVirtualStore,
}

/// Hooked manifests, `preResolution` output, and verification state produced
/// by [`Install::prepare_frozen`], consumed by [`Install::run_prepared`] or
/// [`Install::run_selected_prepared`].
pub struct PreparedFrozenInstall {
    pnpmfile_hook: Option<Arc<dyn pnpm_hooks::PnpmfileHooks>>,
    manifests: HookedManifests,
    pre_resolution: PreparedPreResolution,
    verified_wanted: Option<Arc<Lockfile>>,
    reconciled: Option<Arc<Lockfile>>,
    had_conflicts: bool,
    verified_policy: Option<serde_json::Map<String, serde_json::Value>>,
}

struct VerifiedSettledFrozen {
    pre_resolution: PreparedPreResolution,
    verified_policy: Option<serde_json::Map<String, serde_json::Value>>,
    reconciled: Option<Arc<Lockfile>>,
}

pub(crate) struct PreparedFrozenRun {
    pub(crate) scanned: bool,
    pub(crate) manifests: Option<HookedManifests>,
    pub(crate) pre_resolution: Option<PreparedPreResolution>,
}

/// Whether the install of a shared deploy runs the `preResolution` hook.
#[derive(Clone, Copy)]
pub enum DeployPreResolution {
    Run,
    /// The hook already ran on the lockfile the deploy was generated from.
    AlreadyApplied,
}

impl DeployPreResolution {
    pub(crate) fn prepared_run(self) -> Option<PreparedFrozenRun> {
        match self {
            Self::Run => None,
            Self::AlreadyApplied => Some(PreparedFrozenRun {
                scanned: false,
                manifests: None,
                pre_resolution: Some(PreparedPreResolution::default()),
            }),
        }
    }
}

#[derive(Default)]
pub(crate) struct PreparedPreResolution {
    pub(crate) hooked_wanted: Option<Lockfile>,
    pub(crate) hooked_current: Option<Lockfile>,
}

struct SilentReporter;

impl pnpm_reporter::Reporter for SilentReporter {
    fn emit(_: &LogEvent) {}
}

pub(super) type DeployDirs<'a> = &'a (dyn Fn(&Lockfile) -> HashSet<PathBuf> + Sync);

/// The command a frozen lockfile is validated for.
#[derive(Clone, Copy)]
pub(super) enum FrozenValidationPurpose<'a> {
    Ci(FrozenVirtualStoreClean),
    /// A deploy accepts whatever a frozen install does, so the settings its
    /// source lockfile is held to are the ones `preResolution` leaves in it.
    Deploy(Option<DeployDirs<'a>>),
}

impl<'a> FrozenValidationPurpose<'a> {
    fn reads_current_lockfile(self) -> bool {
        matches!(self, Self::Ci(FrozenVirtualStoreClean::PreservesVirtualStore))
    }

    fn deploy_dirs(self) -> Option<DeployDirs<'a>> {
        match self {
            Self::Ci(_) => None,
            Self::Deploy(dirs) => dirs,
        }
    }
}

struct HookOnlyReporter<Inner>(PhantomData<Inner>);

impl<Inner: pnpm_reporter::Reporter> pnpm_reporter::Reporter for HookOnlyReporter<Inner> {
    fn emit(event: &LogEvent) {
        if matches!(event, LogEvent::Hook(_)) {
            Inner::emit(event);
        }
    }
}

impl<'a, DependencyGroupList> Install<'a, DependencyGroupList>
where
    DependencyGroupList: IntoIterator<Item = DependencyGroup>,
{
    /// Validate that the wanted lockfile exists, matches every project's
    /// manifest and settings, and passes local tarball and resolution-policy
    /// checks without writing or removing anything on disk. Returns the
    /// lockfile that passed. `Reporter` receives only `pnpm:hook` events.
    ///
    /// `deploy_dirs` picks the projects to check from a lockfile that the
    /// `preResolution` hook changed. Without it, `selection` stands.
    pub async fn validate_frozen<Reporter: pnpm_reporter::Reporter + 'static>(
        self,
        selection: Option<WorkspaceInstallSelection<'_>>,
        deploy_dirs: Option<DeployDirs<'_>>,
    ) -> Result<Option<Arc<Lockfile>>, InstallError> {
        self.prepare_frozen_inner::<SilentReporter, Reporter>(
            selection,
            FrozenValidationPurpose::Deploy(deploy_dirs),
        )
        .await
        .map(|prepared| {
            prepared.pre_resolution.hooked_wanted
                .map(Arc::new)
                .or(prepared.reconciled)
                .or(prepared.verified_wanted)
        })
    }

    /// Validate non-frozen preflight invariants (mode compatibility, workspace
    /// cycles, and raw project manifests) for `pnpm ci --fix-lockfile` before
    /// `node_modules` is cleaned.
    pub fn validate_preflight(
        mut self,
        selection: Option<WorkspaceInstallSelection<'_>>,
    ) -> Result<(), InstallError> {
        self.execution.dry_run = false;
        let options = InstallRunOptions { selection, ..Default::default() };
        let (install, mut owned) = self.split();
        let mode = RunMode::settle(install, &owned, &options)?;
        owned.projects.dependency_groups = super::super::project_dependency_groups(std::mem::take(
            &mut owned.projects.dependency_groups,
        ));
        let mut workspace =
            InstallWorkspace::discover::<SilentReporter>(install, &mut owned, &options)?;
        let loaded_workspace_projects = workspace.loaded_workspace.projects.take();
        let execution = RunExecution {
            install,
            owned,
            prefetch_downloads: None,
            store_verification: None,
            mode,
            workspace,
            options,
            loaded_workspace_projects: loaded_workspace_projects.as_deref(),
        };
        execution.validate_preflight_only()
    }

    /// Validate every frozen-lockfile precondition before `pnpm ci` cleans
    /// `node_modules` and return [`PreparedFrozenInstall`] for reuse.
    pub async fn prepare_frozen<Reporter: pnpm_reporter::Reporter + 'static>(
        self,
        selection: Option<WorkspaceInstallSelection<'_>>,
        virtual_store_clean: FrozenVirtualStoreClean,
    ) -> Result<PreparedFrozenInstall, InstallError> {
        let config = self.context.config;
        let prepared = self.prepare_frozen_inner::<Reporter, Reporter>(
            selection,
            FrozenValidationPurpose::Ci(virtual_store_clean),
        ).await?;
        if let Some(lockfile) = prepared.pre_resolution.hooked_wanted
            .as_ref()
            .or(prepared.reconciled.as_deref())
            .or(prepared.verified_wanted.as_deref())
        {
            crate::security_scanner::scan::<Reporter>(
                prepared.pnpmfile_hook.as_deref(),
                lockfile,
                config,
                super::mode::prompts_are_answerable(),
            )
            .await
            .map_err(InstallError::SecurityScanner)?;
        }
        Ok(prepared)
    }

    async fn prepare_frozen_inner<
        ManifestReporter: pnpm_reporter::Reporter + 'static,
        Reporter: pnpm_reporter::Reporter + 'static,
    >(
        mut self,
        selection: Option<WorkspaceInstallSelection<'_>>,
        purpose: FrozenValidationPurpose<'_>,
    ) -> Result<PreparedFrozenInstall, InstallError> {
        self.lockfile_policy.frozen = true;
        self.execution.dry_run = false;
        let options = InstallRunOptions { selection, ..Default::default() };
        let (install, mut owned) = self.split();
        let mode = RunMode::settle(install, &owned, &options)?;
        owned.projects.dependency_groups = super::super::project_dependency_groups(std::mem::take(
            &mut owned.projects.dependency_groups,
        ));
        let mut workspace =
            InstallWorkspace::discover::<SilentReporter>(install, &mut owned, &options)?;
        let loaded_workspace_projects = workspace.loaded_workspace.projects.take();
        Box::pin(
            RunExecution {
                install,
                owned,
                prefetch_downloads: None,
                store_verification: None,
                mode,
                workspace,
                options,
                loaded_workspace_projects: loaded_workspace_projects.as_deref(),
            }
            .prepare_frozen::<ManifestReporter, Reporter>(purpose),
        )
        .await
    }

    /// Execute the install reusing artifacts from [`Self::prepare_frozen`].
    pub async fn run_prepared<Reporter: pnpm_reporter::Reporter + 'static>(
        mut self,
        prepared: Option<PreparedFrozenInstall>,
    ) -> Result<(), InstallError> {
        let options = self.prepare_run_options(prepared, None);
        Box::pin(self.run_inner::<Reporter>(options)).await
    }

    /// Execute a selected workspace install reusing [`Self::prepare_frozen`].
    pub async fn run_selected_prepared<Reporter: pnpm_reporter::Reporter + 'static>(
        mut self,
        selection: WorkspaceInstallSelection<'_>,
        prepared: Option<PreparedFrozenInstall>,
    ) -> Result<(), InstallError> {
        let options = self.prepare_run_options(prepared, Some(selection));
        Box::pin(self.run_inner::<Reporter>(options)).await
    }

    fn prepare_run_options<'selection>(
        &mut self,
        prepared: Option<PreparedFrozenInstall>,
        selection: Option<WorkspaceInstallSelection<'selection>>,
    ) -> InstallRunOptions<'a, 'selection> {
        let Some(prepared) = prepared else {
            return InstallRunOptions { selection, ..Default::default() };
        };
        let same_lockfile = matches_verified_lockfile(self.context.lockfile, &prepared);
        let scanned = same_lockfile && prepared.pnpmfile_hook.is_some();
        if let Some(hook) = prepared.pnpmfile_hook {
            self.projects.pnpmfile_hook_override = Some(hook);
        }
        let prepared_policy = same_lockfile.then_some(prepared.verified_policy).flatten();
        let lockfile_verification_override = prepared_policy
            .is_some()
            .then(|| Box::pin(async { Ok(()) }) as LockfileVerificationOverride<'a>);
        InstallRunOptions {
            selection,
            verification: crate::install::InstallVerificationOptions {
                override_check: lockfile_verification_override,
                prepared_policy,
                extra_workspace_dirs: Vec::new(),
            },
            manifests: InstallManifestOptions {
                prepared_frozen: Some(PreparedFrozenRun {
                    scanned,
                    manifests: Some(prepared.manifests),
                    pre_resolution: same_lockfile.then_some(prepared.pre_resolution),
                }),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

fn matches_verified_lockfile(
    source: pnpm_lockfile::MaybeLazyLockfile<'_>,
    prepared: &PreparedFrozenInstall,
) -> bool {
    let Ok(merged_conflicts) = source.merged_conflict_files() else {
        return false;
    };
    if (merged_conflicts > 0) != prepared.had_conflicts {
        return false;
    }
    if let (Some(verified), Ok(Some(shared))) = (&prepared.verified_wanted, source.shared()) {
        return Arc::ptr_eq(verified, &shared) || **verified == *shared;
    }
    match (&prepared.verified_wanted, source.get()) {
        (Some(verified), Ok(Some(current))) => verified.as_ref() == current,
        (None, Ok(None)) => true,
        _ => false,
    }
}

impl<'a> RunExecution<'a> {
    fn validate_preflight_only(&self) -> Result<(), InstallError> {
        let scope = self.select_scope();
        report_install_scope_cycles::<SilentReporter>(
            self.install.context.config,
            &self.workspace,
            self.options.selection.as_ref(),
            (
                self.install.execution.mutation,
                workspace_projects(self.loaded_workspace_projects, self.options.selection.as_ref()),
            ),
        )?;
        self.validate_project_manifests(&scope.project_manifests)
    }

    async fn prepare_frozen<
        ManifestReporter: pnpm_reporter::Reporter + 'static,
        Reporter: pnpm_reporter::Reporter + 'static,
    >(
        mut self,
        purpose: FrozenValidationPurpose<'_>,
    ) -> Result<PreparedFrozenInstall, InstallError> {
        let scope = self.select_scope();
        let mut loaded =
            self.load_for_frozen_validation::<ManifestReporter>(&scope, purpose).await?;
        let verified_wanted = loaded.wanted.shared
            .as_ref()
            .map(Arc::clone)
            .or_else(|| loaded.wanted.lockfile.cloned().map(Arc::new));
        let had_conflicts = loaded.wanted.had_conflicts;
        let manifests = std::mem::take(&mut loaded.manifests);
        let VerifiedSettledFrozen {
            pre_resolution,
            verified_policy,
            reconciled,
        } = {
            let project_manifests = manifests.view(&scope.project_manifests);
            self.validate_project_manifests(&project_manifests)?;
            self.verify_settled_frozen::<Reporter>(
                &scope,
                &mut loaded,
                &project_manifests,
                purpose.deploy_dirs(),
            )
            .await?
        };
        Ok(PreparedFrozenInstall {
            pnpmfile_hook: loaded.pnpmfile_hook,
            manifests,
            pre_resolution,
            verified_wanted,
            reconciled,
            had_conflicts,
            verified_policy,
        })
    }

    async fn load_for_frozen_validation<Reporter: pnpm_reporter::Reporter + 'static>(
        &mut self,
        scope: &InstallScope<'_>,
        purpose: FrozenValidationPurpose<'_>,
    ) -> Result<Loaded<'a>, InstallError> {
        reject_frozen_with_update_checksums(
            self.install.lockfile_policy.update_checksums,
            self.install.lockfile_policy.frozen,
        )?;
        self.validate_preflight_only()?;
        let current_task = purpose
            .reads_current_lockfile()
            .then(|| spawn_current_lockfile_load(self.install.context.config));
        let wanted = load_wanted_lockfile::<SilentReporter>(
            self.install.context.lockfile,
            self.install.lockfile_policy.frozen,
            (&self.workspace.dirs.workspace_root, &self.workspace.prefix),
        )?;
        self.validate_raw_wanted_before_hooks(scope, wanted.lockfile, purpose).await?;
        let (pnpmfile_hook, manifests) = load_hooked_manifests::<HookOnlyReporter<Reporter>>(
            self.install,
            &mut self.owned,
            &self.workspace,
            scope,
            &self.options.manifests.hooked_paths,
        )
        .await?;
        let current = finish_current_lockfile_load::<Reporter>(
            current_task,
            self.install.context.config,
            &self.workspace.prefix,
        )
        .await;
        Ok(Loaded { wanted, current, early_host_detection: None, pnpmfile_hook, manifests })
    }

    async fn verify_settled_frozen<Reporter: pnpm_reporter::Reporter + 'static>(
        self,
        scope: &InstallScope<'_>,
        loaded: &mut Loaded<'_>,
        project_manifests: &[(PathBuf, &PackageManifest)],
        deploy_dirs: Option<DeployDirs<'_>>,
    ) -> Result<VerifiedSettledFrozen, InstallError> {
        let mut lockfiles = settle_wanted_lockfile::<SilentReporter>(
            self.install,
            &self.mode,
            &self.workspace,
            scope,
            loaded,
            project_manifests,
            self.options.selection.as_ref(),
        )
        .await?;
        let mut verification =
            Verification::set_up(&self, loaded, &lockfiles, (scope, project_manifests))?;
        let hooked_current = run_pre_resolution_hook_and_enrich::<HookOnlyReporter<Reporter>>(
            self.install,
            &self.workspace,
            (loaded, &mut lockfiles.wanted),
            &mut verification,
        )
        .await?;
        lockfiles.refresh_deploy_scope(
            deploy_dirs,
            &self.workspace.dirs.workspace_root,
            project_manifests,
        );
        verification.sync_derived_lockfile_path(&lockfiles.wanted, loaded);
        let settled = Settled::new(
            (self.install, &self.owned, &self.mode, &self.workspace),
            (loaded, &lockfiles, &verification),
            (scope, project_manifests),
        );
        let lockfile_verified =
            verify_settled_frozen_path(settled, self.direct_dependency_filter()).await?;
        let checked_policy = !self.install.lockfile_policy.trust && lockfile_verified;
        let verified_policy = checked_policy.then(|| verification.policy_snapshot());
        let pre_resolution =
            PreparedPreResolution { hooked_wanted: lockfiles.wanted.take_hooked(), hooked_current };
        let reconciled = lockfiles.wanted.into_reconciled().map(Arc::new);
        Ok(VerifiedSettledFrozen { pre_resolution, verified_policy, reconciled })
    }
}

impl Verification {
    fn policy_snapshot(&self) -> serde_json::Map<String, serde_json::Value> {
        pnpm_lockfile_verification::snapshot_verification_policy(
            &self.resolution_verifiers,
            &self.exotic_subdeps,
        )
    }
}

async fn finish_current_lockfile_load<Reporter: pnpm_reporter::Reporter + 'static>(
    current_task: Option<
        tokio::task::JoinHandle<Result<Option<Lockfile>, pnpm_lockfile::LoadLockfileError>>,
    >,
    config: &pnpm_config::Config,
    prefix: &str,
) -> Option<Lockfile> {
    let task = current_task?;
    join_current_lockfile_load::<HookOnlyReporter<Reporter>>(task, config, prefix).await
}
