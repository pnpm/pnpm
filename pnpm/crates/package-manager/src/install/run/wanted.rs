use super::{
    super::{
        FreshnessScope,
        InstallError,
        lockfile_freshness::{
            DependencyManifestSources,
            FastUpdateLockfileOptions,
            LockfileFreshnessInputs,
            check_lockfile_freshness,
            try_fast_update_lockfile,
        },
    },
    InstallView,
    lockfile_load::Loaded,
    manifests::manifest_freshness_inputs,
    mode::RunMode,
    workspace::{
        InstallScope,
        InstallWorkspace,
    },
};
use crate::prune_merged_branch_lockfile::prune_merged_branch_lockfile;
use pnpm_config::Config;
use pnpm_lockfile::Lockfile;
use pnpm_package_manifest::PackageManifest;
use pnpm_reporter::Reporter;
use std::{
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// The wanted lockfile as the run resolves against it: the loaded one, or
/// what synthesis, the branch fold, the fast update and the `preResolution`
/// hook made of it. Each later layer stands in for the ones below when it
/// applied.
#[derive(Default)]
pub(super) struct WantedLockfile<'a> {
    /// The on-disk `pnpm-lock.yaml`, the dry-run diff's baseline.
    pub(super) loaded: Option<&'a Lockfile>,
    synthesized: Option<Lockfile>,
    merged_branch: Option<Lockfile>,
    fast_updated: Option<Lockfile>,
    hooked: Option<Lockfile>,
}
impl WantedLockfile<'_> {
    pub(super) fn get(&self) -> Option<&Lockfile> {
        self.hooked
            .as_ref()
            .or(self.fast_updated.as_ref())
            .or(self.merged_branch.as_ref())
            .or(self.synthesized.as_ref())
            .or(self.loaded)
    }

    pub(super) fn synthesized_from_current(&self) -> bool {
        self.synthesized.is_some()
    }

    /// The loader's `Arc` handle, forwarded only while the loaded document
    /// still is the wanted lockfile: every other layer replaces it, and a
    /// consumer must never seed from a superseded document.
    pub(super) fn loader_handle(&self, shared: Option<Arc<Lockfile>>) -> Option<Arc<Lockfile>> {
        shared.filter(|shared| {
            self.get()
                .is_some_and(|lockfile| std::ptr::eq(lockfile, Arc::as_ptr(shared)))
        })
    }

    pub(super) fn was_fast_updated(&self) -> bool {
        self.fast_updated.is_some()
    }

    pub(super) fn set_hooked(&mut self, lockfile: Lockfile) {
        self.hooked = Some(lockfile);
    }

    pub(super) fn is_hooked(&self) -> bool {
        self.hooked.is_some()
    }

    pub(super) fn take_hooked(&mut self) -> Option<Lockfile> {
        self.hooked.take()
    }

    pub(super) fn into_reconciled(self) -> Option<Lockfile> {
        self.fast_updated.or(self.merged_branch).or(self.synthesized)
    }

    pub(super) fn matches_single_on_disk_file(&self, loaded: &Loaded<'_>) -> bool {
        self.loaded.is_some()
            && self.synthesized.is_none()
            && self.merged_branch.is_none()
            && self.fast_updated.is_none()
            && self.hooked.is_none()
            && !loaded.wanted.had_conflicts
            && loaded.wanted.pre_merge_importers.is_none()
    }
}
/// The wanted lockfile settled, with the manifests the freshness gates
/// compare it against.
pub(super) struct Lockfiles<'a> {
    pub(super) wanted: WantedLockfile<'a>,
    pub(super) manifest_freshness_inputs: Vec<(String, &'a PackageManifest)>,
}
impl<'a> Lockfiles<'a> {
    pub(super) fn refresh_deploy_scope(
        &mut self,
        deploy_dirs: Option<super::validate_frozen::DeployDirs<'_>>,
        workspace_root: &Path,
        projects: &[(PathBuf, &'a PackageManifest)],
    ) {
        if let (Some(dirs), Some(hooked)) = (deploy_dirs, &self.wanted.hooked) {
            self.manifest_freshness_inputs =
                crate::install::workspace_state::selected_manifest_freshness_inputs(
                    workspace_root,
                    projects,
                    &dirs(hooked),
                );
        }
    }

    fn new(
        loaded: Option<&'a Lockfile>,
        workspace_root: &Path,
        project_manifests: &[(PathBuf, &'a PackageManifest)],
        selection: Option<&crate::WorkspaceInstallSelection<'_>>,
    ) -> Self {
        Self {
            wanted: WantedLockfile {
                loaded,
                synthesized: None,
                merged_branch: None,
                fast_updated: None,
                hooked: None,
            },
            manifest_freshness_inputs: manifest_freshness_inputs(
                workspace_root,
                project_manifests,
                selection,
            ),
        }
    }
}
pub(super) async fn settle_wanted_lockfile<'a: 'w, 'w, Reporter: self::Reporter + 'static>(
    install: InstallView<'a>,
    mode: &RunMode,
    workspace: &InstallWorkspace<'_>,
    scope: &InstallScope<'_>,
    loaded: &Loaded<'a>,
    project_manifests: &'w [(PathBuf, &'w PackageManifest)],
    selection: Option<&crate::WorkspaceInstallSelection<'_>>,
) -> Result<Lockfiles<'w>, InstallError> {
    let mut lockfiles = Lockfiles::new(
        loaded.wanted.lockfile,
        &workspace.dirs.workspace_root,
        project_manifests,
        selection,
    );
    lockfiles.wanted.synthesized = synthesize_wanted(
        install,
        mode,
        workspace,
        scope,
        loaded,
        &lockfiles.manifest_freshness_inputs,
    )
    .await;
    reconcile_branch_lockfile(&mut lockfiles, loaded, install.context.config);
    if may_fast_update_with_hooks(install, mode, loaded, lockfiles.wanted.get()).await? {
        lockfiles.wanted.fast_updated =
            try_fast_update_lockfile::<Reporter>(FastUpdateLockfileOptions {
                lockfile: lockfiles.wanted.get(),
                project_manifests,
                freshness: freshness_inputs(
                    install,
                    (workspace, scope),
                    loaded,
                    &lockfiles.manifest_freshness_inputs,
                ),
            })
            .await;
    }
    Ok(lockfiles)
}
/// The freshness gates' inputs for `manifests`, scoped the way an
/// unfrozen install scopes them.
pub(super) fn freshness_inputs<'r>(
    install: InstallView<'r>,
    (workspace, scope): (&'r InstallWorkspace<'_>, &'r InstallScope<'_>),
    loaded: &'r Loaded<'_>,
    manifests: &'r [(String, &'r PackageManifest)],
) -> LockfileFreshnessInputs<'r, 'r> {
    LockfileFreshnessInputs {
        lockfile_dir: &workspace.dirs.workspace_root,
        manifests,
        workspace_packages: workspace.workspace_packages.as_deref(),
        dependency_manifests: DependencyManifestSources {
            declared: scope.declared_manifests().as_slice(),
            injected: scope.dependency_manifests.as_ref(),
            workspace_projects: scope.workspace_projects.as_deref(),
        },
        config: install.context.config,
        catalogs: &workspace.catalogs,
        pnpmfile_hook: loaded.pnpmfile_hook.as_ref(),
        scope: FreshnessScope {
            fetch_only: install.execution.mutation == crate::ProjectMutation::Fetch,
            ignore_manifest_check: install.lockfile_policy.ignore_manifest_check,
            ignore_settings_check: install.lockfile_policy.ignore_settings_check,
            prune_stale_importers: scope.prune_stale_importers,
            allow_missing_dependency_free_importers: true,
            frozen_lockfile: false,
            patches_only: false,
            locked_registries: workspace.loaded_workspace.locked_registry_routes.as_ref(),
        },
    }
}
// Every subsequent freshness check and write must use the reconciled branch fold.
pub(super) fn reconcile_branch_lockfile(
    lockfiles: &mut Lockfiles<'_>,
    loaded: &Loaded<'_>,
    config: &Config,
) {
    lockfiles.wanted.merged_branch = loaded.wanted.pre_merge_importers
        .zip(lockfiles.wanted.get())
        .and_then(|(pre_merge_importers, lockfile)| {
            prune_merged_branch_lockfile(
                lockfile,
                pre_merge_importers,
                &lockfiles.manifest_freshness_inputs,
                config.auto_install_peers,
            )
        });
}
// A current snapshot that still satisfies manifests can regenerate an absent wanted lockfile.
pub(super) async fn synthesize_wanted(
    install: InstallView<'_>,
    mode: &RunMode,
    workspace: &InstallWorkspace<'_>,
    scope: &InstallScope<'_>,
    loaded: &Loaded<'_>,
    manifest_freshness_inputs: &[(String, &PackageManifest)],
) -> Option<Lockfile> {
    synthesize_lockfile_from_current(
        loaded.current.as_ref(),
        SynthesizeScope {
            lockfile_is_absent: loaded.wanted.lockfile.is_none(),
            frozen_lockfile: install.lockfile_policy.frozen,
            prefer_frozen_lockfile: mode.prefer_frozen_lockfile,
            modules_dir: &install.context.config.modules_dir,
            freshness: freshness_inputs(
                install,
                (workspace, scope),
                loaded,
                manifest_freshness_inputs,
            ),
        },
    )
    .await
}
/// What decides whether the current lockfile may stand in for a missing
/// `pnpm-lock.yaml`.
pub(super) struct SynthesizeScope<'a> {
    lockfile_is_absent: bool,
    frozen_lockfile: bool,
    prefer_frozen_lockfile: bool,
    modules_dir: &'a Path,
    freshness: LockfileFreshnessInputs<'a, 'a>,
}
/// Synthesize the wanted lockfile from `<install_state_dir>/lock.yaml` when
/// `pnpm-lock.yaml` is absent and the materialized snapshot still satisfies
/// the manifest. The install then skips resolution and regenerates
/// `pnpm-lock.yaml` from the synthesized object. Only a snapshot
/// `.modules.yaml` vouches for stands in.
pub(super) async fn synthesize_lockfile_from_current(
    current_lockfile: Option<&Lockfile>,
    scope: SynthesizeScope<'_>,
) -> Option<Lockfile> {
    let current = current_lockfile?;
    if !scope.lockfile_is_absent
        || scope.frozen_lockfile
        || !scope.prefer_frozen_lockfile
        || !modules_vouch_for_current(scope.modules_dir)
    {
        return None;
    }
    check_lockfile_freshness(current, &scope.freshness).await.ok().map(|()| current.clone())
}

/// Whether `.modules.yaml` vouches for the current lockfile: present,
/// readable, and not marked rejected by `strictPeerDependencies`. Without
/// it, nothing says the snapshot passed a peer check.
fn modules_vouch_for_current(modules_dir: &Path) -> bool {
    pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(modules_dir)
        .ok()
        .flatten()
        .is_some_and(|modules| !modules.rejected_by_strict_peers.unwrap_or(false))
}

/// Whether the fast update may run for this install. It cannot preserve
/// subtrees when an unchecksummed `readPackage` hook may have changed them.
/// Nor can it run when `ignorePnpmfile` leaves the pnpmfile unloaded and
/// the lockfile records a `pnpmfileChecksum`: the freshness gates leave
/// that checksum uncompared, so the rewrite would keep it over edits the
/// pnpmfile never saw. Such a run resolves instead, and records no
/// checksum (<https://github.com/pnpm/pnpm/issues/10944>). A
/// `preResolution` hook also rules it out, as in pnpm: the hook may change
/// the lockfile the update would start from.
async fn may_fast_update_with_hooks(
    install: InstallView<'_>,
    mode: &RunMode,
    loaded: &Loaded<'_>,
    lockfile: Option<&Lockfile>,
) -> Result<bool, InstallError> {
    if !may_fast_update_lockfile(install, mode.prefer_frozen_lockfile, loaded.wanted.had_conflicts)
    {
        return Ok(false);
    }
    let Some(lockfile) = lockfile else { return Ok(false) };
    if install.context.config.ignore_pnpmfile
        && loaded.pnpmfile_hook.is_none()
        && lockfile.pnpmfile_checksum.is_some()
    {
        return Ok(false);
    }
    if let Some(hook) = loaded.pnpmfile_hook.as_ref()
        && hook.has_pre_resolution().await.map_err(InstallError::PreResolutionHook)?
    {
        return Ok(false);
    }
    let current = pnpm_hooks::untracked_read_package_hook(loaded.pnpmfile_hook.as_ref())
        .await
        .map_err(InstallError::from)?;
    Ok(!crate::install::untracked_read_package_hook_may_have_changed(
        lockfile.untracked_pnpmfile_read_package_hook(),
        current,
    ))
}

/// A lockfile whose Git conflict markers were merged away has to be
/// written back, and only a resolution writes it, so the fast update is
/// off the table for it, as it is for every other input the update
/// cannot account for.
pub(super) fn may_fast_update_lockfile(
    install: InstallView<'_>,
    prefer_frozen_lockfile: bool,
    lockfile_had_conflicts: bool,
) -> bool {
    !lockfile_had_conflicts
        && !install.lockfile_policy.frozen
        && !install.execution.dry_run
        && prefer_frozen_lockfile
        && install.execution.mutation.may_fast_update_lockfile()
}
