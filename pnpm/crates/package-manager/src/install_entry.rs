//! The public ways to run an [`Install`]. They sit above both `install` and
//! `optimistic_repeat_install`, so they are what hands an install the
//! repeat-install fast path.

use crate::{
    LockfileCheckSink,
    LockfileVerificationOverride,
    RebuildOptions,
    ResolvedPackages,
    install::{
        DeployPreResolution,
        Install,
        InstallError,
        InstallManifestOptions,
        InstallRunOptions,
        InstallSaveOptions,
        InstallVerificationOptions,
        ProjectMutation,
        WorkspaceInstallSelection,
    },
    optimistic_repeat_install::check_optimistic_repeat_install_in,
};
use pnpm_config::Config;
use pnpm_lockfile::MaybeLazyLockfile;
use pnpm_network::ThrottledClient;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_reporter::Reporter;
use pnpm_tarball::MemCache;
use std::{
    collections::HashSet,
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
    /// Create a full install using the resolved configuration and no per-run overrides.
    /// Policy exclusions are not persisted unless the caller explicitly enables it.
    pub fn new(
        tarball_mem_cache: Arc<MemCache>,
        resolved_packages: &'a ResolvedPackages,
        http_client: (&'a ThrottledClient, Arc<ThrottledClient>),
        config: &'a Config,
        manifest: &'a PackageManifest,
        lockfile: MaybeLazyLockfile<'a>,
        dependency_groups: DependencyGroupList,
    ) -> Self {
        Self {
            lockfile_policy: crate::InstallLockfilePolicy::plain(config),
            execution: crate::InstallExecution {
                skip_runtimes: config.skip_runtimes,
                mutation: ProjectMutation::InstallWorkspace,
                installs_only: true,
                node_linker: config.node_linker,
                lockfile_only: false,
                dry_run: false,
            },
            resolution: crate::ResolutionInputs::default(),
            context: crate::InstallInvocation {
                http_client: http_client.0,
                config,
                manifest,
                emit_initial_manifest: true,
                lockfile,
                lockfile_path: None,
            },
            fetching: crate::InstallFetching {
                tarball_mem_cache,
                resolved_packages,
                http_client_arc: http_client.1,
            },
            projects: crate::InstallProjects {
                dependency_groups,
                supported_architectures: config.supported_architectures.clone(),
                catalogs_override: None,
                pnpmfile_hook_override: None,
                workspace_projects_override: None,
                dedicated: None,
                discovered_workspace: None,
            },
        }
    }

    /// Execute the subroutine.
    pub async fn run<Reporter: self::Reporter + 'static>(self) -> Result<(), InstallError> {
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions::default())).await
    }

    /// Execute `pnpm prune`, enabling extraneous direct-dependency
    /// removal and optional workspace project selection.
    pub async fn run_prune<Reporter: self::Reporter + 'static>(
        self,
        selection: Option<WorkspaceInstallSelection<'_>>,
    ) -> Result<(), InstallError> {
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            selection,
            manifests: InstallManifestOptions {
                prune_direct_dependencies: true,
                ..Default::default()
            },
            ..Default::default()
        }))
        .await
    }

    /// Resolve a dry run and return the diff without printing the text report.
    pub async fn preview<Reporter: self::Reporter + 'static>(
        self,
        selection: Option<WorkspaceInstallSelection<'_>>,
    ) -> Result<crate::InstallPreviewDiff, InstallError> {
        self.preview_with_tool_resolver::<Reporter>(selection, None).await
    }

    pub(crate) async fn preview_with_tool_resolver<Reporter: self::Reporter + 'static>(
        mut self,
        selection: Option<WorkspaceInstallSelection<'_>>,
        tool_resolver: Option<crate::SharedToolResolver>,
    ) -> Result<crate::InstallPreviewDiff, InstallError> {
        self.execution.dry_run = true;
        self.lockfile_policy.disable_optimistic_repeat = true;
        let preview = std::sync::OnceLock::new();
        Box::pin(self.run_inner_with_tool_resolver::<Reporter>(
            InstallRunOptions {
                selection,
                save: InstallSaveOptions { preview: Some(&preview), ..Default::default() },
                ..Default::default()
            },
            tool_resolver,
        ))
        .await?;
        Ok(preview.into_inner().unwrap_or_default())
    }

    /// Execute as a check: the run resolves the wanted lockfile afresh as a
    /// lockfile-only install, overriding the caller's frozen-lockfile and
    /// repeat-install policies.
    /// It writes no lockfile and returns the text it would have written, for
    /// the caller to compare with the lockfile on disk. `None` when the run
    /// resolves no lockfile to write. pnpm's `lockfileCheck`.
    pub async fn run_lockfile_check<Reporter: self::Reporter + 'static>(
        mut self,
        selection: Option<WorkspaceInstallSelection<'_>>,
    ) -> Result<Option<String>, InstallError> {
        // Only the fresh lockfile-only path hands the lockfile to the sink;
        // the frozen paths save it and the repeat-install path skips it.
        self.execution.lockfile_only = true;
        self.lockfile_policy.frozen = false;
        self.lockfile_policy.prefer_frozen = Some(false);
        self.lockfile_policy.disable_optimistic_repeat = true;
        let sink = LockfileCheckSink::default();
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            selection,
            save: InstallSaveOptions {
                lockfile_check: Some(Arc::clone(&sink)),
                ..InstallSaveOptions::default()
            },
            ..Default::default()
        }))
        .await?;
        let resolved = sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        Ok(resolved)
    }

    pub(crate) async fn run_with_lockfile_specifier_project_manifests<
        Reporter: self::Reporter + 'static,
    >(
        self,
        lockfile_specifier_project_manifests: Vec<(PathBuf, PackageManifest)>,
        read_package_hooked_manifest_paths: HashSet<PathBuf>,
    ) -> Result<(), InstallError> {
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            manifests: InstallManifestOptions {
                specifier_manifests: Some(lockfile_specifier_project_manifests),
                hooked_paths: read_package_hooked_manifest_paths,
                ..Default::default()
            },
            ..Default::default()
        }))
        .await
    }

    pub async fn run_with_prompt_eligibility<Reporter: self::Reporter + 'static>(
        self,
        can_prompt: bool,
    ) -> Result<(), InstallError> {
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            prompt_eligibility_override: Some(can_prompt),
            ..Default::default()
        }))
        .await
    }

    pub async fn run_with_lockfile_verification<Reporter: self::Reporter + 'static>(
        self,
        lockfile_verification_override: LockfileVerificationOverride<'a>,
    ) -> Result<(), InstallError> {
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            verification: InstallVerificationOptions {
                override_check: Some(lockfile_verification_override),
                ..Default::default()
            },
            ..Default::default()
        }))
        .await
    }

    pub async fn run_selected<Reporter: self::Reporter + 'static>(
        self,
        selection: WorkspaceInstallSelection<'_>,
    ) -> Result<(), InstallError> {
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            selection: Some(selection),
            ..Default::default()
        }))
        .await
    }

    pub(crate) async fn run_selected_with_lockfile_specifier_project_manifests<
        Reporter: self::Reporter + 'static,
    >(
        self,
        selection: WorkspaceInstallSelection<'_>,
        lockfile_specifier_project_manifests: Vec<(PathBuf, PackageManifest)>,
        read_package_hooked_manifest_paths: HashSet<PathBuf>,
    ) -> Result<(), InstallError> {
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            selection: Some(selection),
            manifests: InstallManifestOptions {
                specifier_manifests: Some(lockfile_specifier_project_manifests),
                hooked_paths: read_package_hooked_manifest_paths,
                ..Default::default()
            },
            ..Default::default()
        }))
        .await
    }

    /// `pnpm update`'s install: the same run as [`Self::run`], with the
    /// declared ranges of `bumps`'s targets moved onto the versions the
    /// resolve settles on. See [`crate::ManifestSpecBumps`].
    pub async fn run_with_manifest_spec_bumps<Reporter: self::Reporter + 'static>(
        self,
        bumps: &'a crate::ManifestSpecBumps,
    ) -> Result<(), InstallError> {
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            manifests: InstallManifestOptions { spec_bumps: Some(bumps), ..Default::default() },
            ..Default::default()
        }))
        .await
    }

    /// [`Self::run_selected`] with the range rewrites of
    /// [`Self::run_with_manifest_spec_bumps`].
    pub async fn run_selected_with_manifest_spec_bumps<Reporter: self::Reporter + 'static>(
        self,
        selection: WorkspaceInstallSelection<'_>,
        bumps: &'a crate::ManifestSpecBumps,
    ) -> Result<(), InstallError> {
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            selection: Some(selection),
            manifests: InstallManifestOptions { spec_bumps: Some(bumps), ..Default::default() },
            ..Default::default()
        }))
        .await
    }

    pub async fn run_selected_with_lockfile_verification<Reporter: self::Reporter + 'static>(
        self,
        selection: WorkspaceInstallSelection<'_>,
        lockfile_verification_override: LockfileVerificationOverride<'a>,
    ) -> Result<(), InstallError> {
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            verification: InstallVerificationOptions {
                override_check: Some(lockfile_verification_override),
                ..Default::default()
            },
            selection: Some(selection),
            ..Default::default()
        }))
        .await
    }

    pub async fn run_with_known_requires_build<Reporter: self::Reporter + 'static>(
        self,
        known_requires_build: Option<pnpm_deps_restorer::RequiresBuildBySnapshot>,
    ) -> Result<(), InstallError> {
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            manifests: InstallManifestOptions { known_requires_build, ..Default::default() },
            ..Default::default()
        }))
        .await
    }

    pub async fn run_selected_with_known_requires_build<Reporter: self::Reporter + 'static>(
        self,
        selection: WorkspaceInstallSelection<'_>,
        known_requires_build: Option<pnpm_deps_restorer::RequiresBuildBySnapshot>,
    ) -> Result<(), InstallError> {
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            selection: Some(selection),
            manifests: InstallManifestOptions { known_requires_build, ..Default::default() },
            ..Default::default()
        }))
        .await
    }

    pub async fn run_pnpr_link<Reporter: self::Reporter + 'static>(
        mut self,
        selection: Option<WorkspaceInstallSelection<'_>>,
        lockfile_verification_override: Option<LockfileVerificationOverride<'a>>,
        known_requires_build: Option<pnpm_deps_restorer::RequiresBuildBySnapshot>,
        recorded_trust_lockfile: bool,
    ) -> Result<(), InstallError> {
        self.lockfile_policy.trust = true;
        self.lockfile_policy.disable_optimistic_repeat =
            recorded_trust_lockfile != self.context.config.trust_lockfile;
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            verification: InstallVerificationOptions {
                override_check: lockfile_verification_override,
                ..Default::default()
            },
            selection,
            save: InstallSaveOptions {
                recorded_trust_lockfile: Some(recorded_trust_lockfile),
                ..InstallSaveOptions::default()
            },
            manifests: InstallManifestOptions { known_requires_build, ..Default::default() },
            ..Default::default()
        }))
        .await
    }

    /// Execute a shared-lockfile `pnpm deploy` frozen install, preserving
    /// workspace-project status for sibling workspace packages rewritten to `file:`.
    pub async fn run_shared_deploy<Reporter: self::Reporter + 'static>(
        self,
        extra_workspace_dirs: Vec<String>,
        pre_resolution: DeployPreResolution,
    ) -> Result<(), InstallError> {
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            manifests: InstallManifestOptions {
                prepared_frozen: pre_resolution.prepared_run(),
                ..Default::default()
            },
            verification: InstallVerificationOptions { extra_workspace_dirs, ..Default::default() },
            ..Default::default()
        }))
        .await
    }

    /// Execute the install a legacy `pnpm deploy` runs in its target
    /// directory: the deployed manifest is the sole root importer, while
    /// workspace discovery stays anchored at the source workspace so
    /// `workspace:` dependencies still resolve to their projects.
    ///
    /// The source workspace also still owns `pnpm-lock.yaml` and
    /// `node_modules/.pnpm-workspace-state-v1.json`, and this install
    /// describes the deployed project rather than the workspace, so
    /// nothing is written to either (pnpm's `saveLockfile: false`).
    pub async fn run_legacy_deploy<Reporter: self::Reporter + 'static>(
        mut self,
        overrides_root_dir: &'a Path,
        extra_workspace_dirs: Vec<String>,
    ) -> Result<(), InstallError> {
        self.execution.mutation = ProjectMutation::Deploy;
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            verification: InstallVerificationOptions { extra_workspace_dirs, ..Default::default() },
            root_manifest_as_workspace_root: true,
            save: InstallSaveOptions {
                lockfile: false,
                workspace_state: false,
                ..InstallSaveOptions::default()
            },
            manifests: InstallManifestOptions {
                deploy_hook: true,
                overrides_root_dir: Some(overrides_root_dir),
                ..Default::default()
            },
            ..Default::default()
        }))
        .await
    }

    /// Execute as a forced rebuild: take the frozen path against the
    /// already-resolved lockfile + materialized `node_modules`, bypass the
    /// "up to date" short-circuit, and re-run the lifecycle scripts of the
    /// selected packages (or every build-needing package when
    /// `rebuild.selected_names` is `None`). Drives `pnpm rebuild` and
    /// the rebuild step of `pnpm approve-builds`.
    ///
    /// # Panics
    ///
    /// Panics unless `frozen_lockfile` is set: a rebuild must take the
    /// frozen path, since the fresh-resolve path drops the rebuild
    /// selection and would silently degrade to a plain install.
    pub async fn run_rebuild<Reporter: self::Reporter + 'static>(
        self,
        rebuild: RebuildOptions,
    ) -> Result<(), InstallError> {
        assert!(self.lockfile_policy.frozen, "run_rebuild requires frozen_lockfile = true");
        Box::pin(self.run_inner::<Reporter>(rebuild_run_options(rebuild))).await
    }

    /// Execute a forced rebuild limited to the selected workspace importers.
    ///
    /// # Panics
    ///
    /// Panics unless `frozen_lockfile` is set, as [`Self::run_rebuild`] does.
    pub async fn run_selected_rebuild<Reporter: self::Reporter + 'static>(
        self,
        selection: WorkspaceInstallSelection<'_>,
        rebuild: RebuildOptions,
    ) -> Result<(), InstallError> {
        assert!(
            self.lockfile_policy.frozen,
            "run_selected_rebuild requires frozen_lockfile = true",
        );
        Box::pin(self.run_inner::<Reporter>(InstallRunOptions {
            selection: Some(selection),
            ..rebuild_run_options(rebuild)
        }))
        .await
    }
}
impl Default for InstallRunOptions<'_, '_> {
    fn default() -> Self {
        InstallRunOptions {
            repeat_install: check_optimistic_repeat_install_in,
            verification: InstallVerificationOptions::default(),
            rebuild: None,
            selection: None,
            root_manifest_as_workspace_root: false,
            save: InstallSaveOptions::default(),
            prompt_eligibility_override: None,
            manifests: InstallManifestOptions::default(),
        }
    }
}

/// A rebuild runs the build scripts over the tree as the last install left
/// it, so it does not record itself as an install: the workspace state keeps
/// describing the install whose layout the tree has, as in the TypeScript
/// CLI, where only the install commands write it.
fn rebuild_run_options<'install, 'selection>(
    rebuild: RebuildOptions,
) -> InstallRunOptions<'install, 'selection> {
    InstallRunOptions {
        rebuild: Some(rebuild),
        save: InstallSaveOptions { workspace_state: false, ..InstallSaveOptions::default() },
        ..Default::default()
    }
}
