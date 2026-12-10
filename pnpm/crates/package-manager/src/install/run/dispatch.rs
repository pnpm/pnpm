use super::{
    super::{
        ContextLog,
        FreshnessCheckError,
        FreshnessScope,
        InstallError,
        InstallRunOptions,
        Lockfile,
        LogEvent,
        LogLevel,
        PackageManifest,
        PrepareModulesStateInputs,
        PrepareRunMode,
        PreparedModulesState,
        Reporter,
        Stage,
        StageLog,
        SummaryLog,
        check_lockfile_freshness,
        lockfile_freshness::{
            LockfileFreshnessInputs,
            UnresolvedOptionalDependency,
            check_importer_manifests_exist,
        },
        map_frozen_lockfile_error,
        prepare_modules_state,
        verify_lockfile_eagerly,
    },
    manifests::{
        RootHooksScope,
        run_root_hooks,
    },
    reject_frozen_with_update_checksums,
    run_pre_uninstall_hooks,
    settled::{
        Settled,
        SettledProjects,
    },
    up_to_date_scripts::finish_prepared,
};
use pnpm_config::Config;
use pnpm_reporter::{
    SkippedOptionalDependencyLog,
    SkippedOptionalPackage,
    SkippedOptionalReason,
};

/// Which path the install takes, and the modules state it starts from.
pub(super) struct Dispatched<'install> {
    pub(super) take_frozen_path: bool,
    /// Whether the root's `preinstall` is taken care of, so its run after
    /// linking starts at `install`.
    pub(super) root_preinstall_ran: bool,
    pub(super) modules: PreparedModulesState<'install>,
}
/// Decide between the frozen and the fresh path, once [`announce_import`]
/// has run. Returns `None` when the run is complete: a
/// `--lockfile-only` frozen install, or a modules state found up to date.
/// Consumes the lockfile verification override off `options`.
pub(super) async fn dispatch<'install, Reporter: self::Reporter + 'static>(
    settled: Settled<'_, '_>,
    options: &mut InstallRunOptions<'install, '_>,
    root_preinstall_ran: bool,
) -> Result<Option<Dispatched<'install>>, InstallError> {
    let Settled { install, mode, .. } = settled;
    run_pre_uninstall_hooks::<Reporter>(settled, options.selection.as_ref())?;
    // Dispatch priority, following the CLI + `preferFrozenLockfile`
    // semantics:
    //
    // 1. `--frozen-lockfile` flag → frozen path. Lockfile must exist
    //    and the freshness check (settings + per-importer specifier
    //    match) must pass, otherwise fail.
    //
    // 2. No flag, lockfile present, `prefer_frozen_lockfile == true`,
    //    and the freshness check passes → frozen path (same code as
    //    state 1). The `preferFrozenLockfile` fast path: when the
    //    lockfile matches the manifest, the install silently goes
    //    headless instead of re-resolving against the registry.
    //
    // 3. No flag, lockfile present, but either `prefer_frozen_lockfile`
    //    is off or the freshness check fails → fresh-resolve path,
    //    seeded from the existing lockfile so unrelated entries keep
    //    their pins (the `update: false` resolver mode).
    //
    // 4. No lockfile → fresh-resolve path with no seed, writes a
    //    brand-new `pnpm-lock.yaml`.
    //
    reject_frozen_with_update_checksums(
        install.lockfile_policy.update_checksums,
        install.lockfile_policy.frozen,
    )?;
    let take_frozen_path =
        decide_frozen_path::<Reporter>(&FrozenDispatch::new(settled, options.rebuild.as_ref()))
            .await?;

    let take_frozen_path = take_frozen_path
        && super::frozen_local_tarballs::local_tarballs_keep_frozen_path(
            settled,
            options.selection
                .as_ref()
                .and_then(|selection| selection.install.direct_dependency_filter),
        )
        .await?;
    super::auto_dedupe::suggest_recording_auto_dedupe::<Reporter>(settled, take_frozen_path);

    if take_frozen_path && mode.lockfile_only {
        finish_dispatched_lockfile::<Reporter>(
            settled,
            settled.verification.take_valid_override::<Reporter>(
                &settled.lockfiles.wanted,
                &mut options.verification,
            ),
        )
        .await?;
        return Ok(None);
    }

    prepare_dispatched_modules::<Reporter>(
        settled,
        options,
        Decided { take_frozen_path, root_preinstall_ran },
    )
    .await
}
/// What [`dispatch`] settled before it prepares the modules state.
#[derive(Clone, Copy)]
pub(super) struct Decided {
    pub(super) take_frozen_path: bool,
    pub(super) root_preinstall_ran: bool,
}
impl Decided {
    pub(super) fn with_modules(self, modules: PreparedModulesState<'_>) -> Dispatched<'_> {
        let Decided {
            take_frozen_path,
            root_preinstall_ran,
        } = self;
        Dispatched { take_frozen_path, root_preinstall_ran, modules }
    }
}
pub(super) async fn finish_dispatched_lockfile<Reporter: self::Reporter + 'static>(
    settled: Settled<'_, '_>,
    lockfile_verification_override: Option<super::super::LockfileVerificationOverride<'_>>,
) -> Result<(), InstallError> {
    let Settled {
        install,
        lockfiles,
        projects: SettledProjects { workspace, .. },
        ..
    } = settled;
    let lockfile = lockfiles.wanted.get().expect("frozen dispatch verified lockfile is present");
    verify_dispatched_lockfile::<Reporter>(settled, lockfile, lockfile_verification_override)
        .await?;
    if install.context.config.lockfile {
        lockfile
            .save_to_path_as(
                install.context.config.lockfile_format,
                &workspace.dirs.workspace_root.join(install.context.config.wanted_lockfile_name()),
                install.context.config.symlinked_lockfile(),
            )
            .map_err(InstallError::SaveWantedLockfile)?;
    }
    Reporter::emit(&LogEvent::Stage(StageLog {
        level: LogLevel::Debug,
        prefix: workspace.prefix.clone(),
        stage: Stage::ImportingDone,
    }));
    Reporter::emit(&LogEvent::Summary(SummaryLog {
        level: LogLevel::Debug,
        prefix: workspace.prefix.clone(),
        new_projects: None,
        project_names: None,
    }));
    Ok(())
}

async fn verify_dispatched_lockfile<Reporter: self::Reporter + 'static>(
    settled: Settled<'_, '_>,
    lockfile: &Lockfile,
    lockfile_verification_override: Option<super::super::LockfileVerificationOverride<'_>>,
) -> Result<(), InstallError> {
    if let Some(lockfile_verification_override) = lockfile_verification_override {
        return lockfile_verification_override.await.map_err(map_frozen_lockfile_error);
    }
    verify_lockfile_eagerly::<Reporter>(
        lockfile,
        &settled.verification.resolution_verifiers,
        (settled.verification.exotic_subdeps.clone(), settled.verification.local_policy.clone()),
        (settled.verification.cache_source(), &settled.install.context.config.cache_dir),
    )
    .await
}
pub(super) async fn prepare_dispatched_modules<'install, Reporter: self::Reporter + 'static>(
    settled: Settled<'_, '_>,
    options: &mut InstallRunOptions<'install, '_>,
    decided: Decided,
) -> Result<Option<Dispatched<'install>>, InstallError> {
    let Settled {
        install,
        owned,
        mode,
        loaded,
        lockfiles,
        projects,
        ..
    } = settled;
    let scope = projects.scope;
    let verification = settled.take_verification_inputs::<Reporter>(options);
    let prepared = prepare_modules_state::<Reporter>(PrepareModulesStateInputs {
        tree: settled.modules_tree(),
        lockfiles: crate::install::state_options::PreparedLockfiles {
            wanted: lockfiles.wanted.get(),
            current: loaded.current.as_ref(),
            importer_ids: scope.importers.requested_importer_ids.as_ref(),
        },
        projects: projects.metadata(),
        repeat: crate::install::state_options::RepeatInstallPolicy {
            frozen: decided.take_frozen_path,
            filtered: scope.importers.filtered_install,
            disable_optimistic_check: install.lockfile_policy.disable_optimistic_repeat,
            supported_architectures: owned.projects.supported_architectures.as_ref(),
            rebuild: options.rebuild.as_ref(),
            effective_node_version: mode.effective_node_version.as_deref(),
        },
        verification,
        write: lockfiles.write_policy(options.save.lockfile),
        mode: PrepareRunMode {
            resolve_only: mode.resolve_only,
            installs_only: install.execution.installs_only,
            records_workspace_state: options.save.workspace_state,
        },
    })
    .await?;
    let script_options = (options.selection.as_ref(), options.rebuild.as_ref());
    finish_prepared::<Reporter>(settled, script_options, decided, prepared).await
}
/// `@pnpm/cli.default-reporter` renders these fields in the install header;
/// `currentLockfileExists` flips after the virtual-store lockfile is written.
fn emit_context_log<Reporter: self::Reporter>(config: &Config, current_lockfile_exists: bool) {
    Reporter::emit(&LogEvent::Context(ContextLog {
        level: LogLevel::Debug,
        current_lockfile_exists,
        store_dir: config.store_dir.display().to_string(),
        virtual_store_dir: config
            .virtual_store_dir()
            .to_string_lossy()
            .into_owned(),
    }));
}
/// Announce the install and run `pnpm:devPreinstall`. Returns whether the
/// root's `preinstall` is taken care of.
pub(super) fn announce_import<Reporter: self::Reporter>(
    settled: Settled<'_, '_>,
    options: &InstallRunOptions<'_, '_>,
) -> Result<bool, InstallError> {
    let Settled {
        install,
        owned,
        mode,
        loaded,
        projects: SettledProjects { workspace, project_manifests, .. },
        ..
    } = settled;
    emit_context_log::<Reporter>(install.context.config, loaded.current.is_some());
    // `pnpm:devPreinstall` runs ahead of everything the install does
    // with the lockfile (including the frozen path's freshness
    // check) because what it prepares is an input to resolution and
    // linking. What skips it:
    //
    // - `resolve_only`, which materializes nothing for the hook to
    //   prepare. pnpm reaches the same outcome by having
    //   `--lockfile-only` (and `--dry-run`, which sets it) imply
    //   `ignoreScripts`.
    // - A rebuild, which resolves and links nothing.
    // - An install that excludes `devDependencies`, such as `--prod`.
    // - `ignore_manifest_check`, which covers `pacquet fetch` (pnpm's
    //   `ignorePackageManifest`, installing from the lockfile alone)
    //   and the TypeScript CLI delegating a frozen materialization,
    //   which already ran the hook before handing the install over.
    // - [`DEV_PREINSTALL_ALREADY_RAN_ENV`], the delegating CLI's
    //   marker for the one path that carries no flag of its own.
    let root_preinstall_ran = run_root_hooks::<Reporter>(&RootHooksScope {
        config: install.context.config,
        workspace_root: &workspace.dirs.workspace_root,
        project_manifests,
        resolve_only: mode.resolve_only,
        ignore_manifest_check: install.lockfile_policy.ignore_manifest_check,
        scripts: crate::install::state_options::ProjectScriptSelection {
            mutation: install.execution.mutation,
            manifest_dir: workspace.dirs.manifest_dir,
            workspace: options.selection.as_ref(),
            rebuild: options.rebuild.as_ref(),
            include_dev: mode.included.dev_dependencies,
        },
        dedicated_dev_preinstall: owned.projects.dedicated
            .as_ref()
            .map(|dedicated| &dedicated.dev_preinstall),
    })?;
    Reporter::emit(&LogEvent::Stage(StageLog {
        level: LogLevel::Debug,
        prefix: workspace.prefix.clone(),
        stage: Stage::ImportingStarted,
    }));
    tracing::info!(target: "pnpm::install", "Start all");
    Ok(root_preinstall_ran)
}
/// What the frozen-vs-fresh dispatch decides on.
pub(super) struct FrozenDispatch<'a> {
    dry_run: bool,
    frozen_lockfile: bool,
    lockfile_had_conflicts: bool,
    update_checksums: bool,
    prefer_frozen_lockfile: bool,
    lockfile: Option<&'a Lockfile>,
    lockfile_synthesized_from_current: bool,
    freshness: LockfileFreshnessInputs<'a, 'a>,
}

impl<'a> FrozenDispatch<'a> {
    pub(super) fn new(
        settled: Settled<'a, '_>,
        rebuild: Option<&'a crate::RebuildOptions>,
    ) -> Self {
        let Settled { install, mode, lockfiles, .. } = settled;
        // Only the dedupe record opens the auto-frozen path, so the fast
        // update, which writes back the importer of a new dependency-free
        // project, did not run.
        let fast_update_skipped = !mode.prefer_frozen_lockfile && settled.trusts_dedupe_record();
        Self {
            dry_run: install.execution.dry_run,
            frozen_lockfile: install.lockfile_policy.frozen,
            lockfile_had_conflicts: settled.loaded.wanted.had_conflicts,
            update_checksums: install.lockfile_policy.update_checksums,
            prefer_frozen_lockfile: mode.prefer_frozen_lockfile || fast_update_skipped,
            lockfile: lockfiles.wanted.get(),
            lockfile_synthesized_from_current: lockfiles.wanted.synthesized_from_current(),
            freshness: settled
                .freshness_inputs()
                .for_rebuild(rebuild)
                .requiring_every_importer(fast_update_skipped && !install.lockfile_policy.frozen),
        }
    }
}
/// `take_frozen_path` is true for both state 1 (`--frozen-lockfile`) and state
/// 2 (auto-frozen via `preferFrozenLockfile`). The freshness check fires for
/// both, fatal for state 1, fall-through for state 2.
///
/// `--dry-run` always takes the fresh-resolve path: it must compute the
/// would-be lockfile to diff against the existing one, and the frozen
/// freshness gate would otherwise abort on a stale lockfile instead of
/// reporting the change.
pub(super) async fn decide_frozen_path<Reporter: self::Reporter>(
    dispatch: &FrozenDispatch<'_>,
) -> Result<bool, InstallError> {
    if dispatch.dry_run {
        return Ok(false);
    }
    if dispatch.frozen_lockfile {
        return frozen_path::<Reporter>(dispatch).await;
    }
    // The wanted lockfile was only usable because its Git conflict markers
    // were merged away in memory; `pnpm-lock.yaml` still holds them. Only
    // the fresh-resolve path writes the merge back, so an install that was
    // not explicitly told to keep the lockfile frozen takes it.
    if dispatch.lockfile_had_conflicts {
        return Ok(false);
    }
    if dispatch.update_checksums {
        return Ok(false);
    }
    let Some(lockfile) = dispatch.lockfile else { return Ok(false) };
    // Auto-frozen via `preferFrozenLockfile`. Skip when the user opted out
    // (`--no-prefer-frozen-lockfile` / `preferFrozenLockfile: false`).
    if !dispatch.prefer_frozen_lockfile
        || lockfile.lockfile_version.major
            != dispatch.freshness.config.lockfile_format.version().major
    {
        return Ok(false);
    }
    auto_frozen_path(dispatch, lockfile).await
}
/// The `--frozen-lockfile` dispatch: a stale lockfile fails the install, and
/// so does a missing one while any project has dependencies.
async fn frozen_path<Reporter: self::Reporter>(
    dispatch: &FrozenDispatch<'_>,
) -> Result<bool, InstallError> {
    let Some(lockfile) = dispatch.lockfile else {
        if no_project_has_dependencies(dispatch.freshness.manifests) {
            return Ok(false);
        }
        return Err(InstallError::NoLockfile);
    };
    // Run the freshness gates; on failure surface a fatal InstallError via
    // `FreshnessCheckError`'s `From` impl. The check is run for its side
    // effect (the typed outcome), the borrowed lockfile / manifests are
    // consumed again inside the frozen branch below.
    //
    // pnpm's importer-set gate sits in the auto-frozen branch of
    // `isFrozenInstallPossible`, which an explicit `--frozen-lockfile`
    // short-circuits past, so a project removed from the workspace
    // patterns does not fail the install there. One whose directory
    // remains without a manifest does.
    let freshness = LockfileFreshnessInputs {
        scope: FreshnessScope {
            frozen_lockfile: true,
            prune_stale_importers: false,
            ..dispatch.freshness.scope
        },
        ..dispatch.freshness
    };
    let skipped = check_lockfile_freshness(lockfile, &freshness).await.map_err(InstallError::from)?;
    if dispatch.freshness.scope.prune_stale_importers {
        check_importer_manifests_exist(lockfile, &freshness).map_err(InstallError::from)?;
    }
    report_unresolved_optional_dependencies::<Reporter>(&skipped);
    Ok(true)
}
/// A missing lockfile has nothing to be out of date with while no project
/// declares a dependency, so `--frozen-lockfile` lets the install resolve
/// and write one.
fn no_project_has_dependencies(manifests: &[(String, &PackageManifest)]) -> bool {
    manifests
        .iter()
        .all(|(_, manifest)| !crate::install_state::manifest_has_runtime_deps(manifest))
}
fn report_unresolved_optional_dependencies<Reporter: self::Reporter>(
    skipped: &[UnresolvedOptionalDependency],
) {
    for item in skipped {
        Reporter::emit(&LogEvent::SkippedOptionalDependency(SkippedOptionalDependencyLog {
            level: LogLevel::Debug,
            details: None,
            package: SkippedOptionalPackage::ResolutionFailure {
                name: Some(item.alias.clone()),
                version: Some(item.specifier.clone()),
                bare_specifier: item.specifier.clone(),
            },
            parents: Some(Vec::new()),
            prefix: item.prefix.clone(),
            reason: SkippedOptionalReason::ResolutionFailure,
        }));
    }
}
/// Consult the freshness gate for an auto-frozen install. A `Stale` /
/// `NoImporter` outcome routes to the fresh-resolve path; a malformed
/// `pnpm.overrides` is a user-config error that surfaces regardless of
/// dispatch.
pub(super) async fn auto_frozen_path(
    dispatch: &FrozenDispatch<'_>,
    lockfile: &Lockfile,
) -> Result<bool, InstallError> {
    match check_lockfile_freshness(lockfile, &dispatch.freshness).await {
        // Even an up-to-date lockfile may not go frozen: a custom resolver's
        // `shouldRefreshResolution` can force the fresh-resolve path. The
        // hook's verdict blocks the frozen install. A lockfile synthesized
        // from the current snapshot skips the check (it only gates on a
        // non-empty wanted lockfile). A throwing hook aborts the install.
        Ok(_) => {
            // An unchecksummed `readPackage` hook can change dependency
            // manifests without changing the regular freshness inputs.
            if !dispatch.freshness.config.ignore_pnpmfile {
                let current =
                    pnpm_hooks::untracked_read_package_hook(dispatch.freshness.pnpmfile_hook)
                        .await
                        .map_err(InstallError::from)?;
                if crate::install::untracked_read_package_hook_may_have_changed(
                    lockfile.untracked_pnpmfile_read_package_hook(),
                    current,
                ) {
                    return Ok(false);
                }
            }
            Ok(dispatch.lockfile_synthesized_from_current
                || dispatch.freshness.config.ignore_pnpmfile
                || !crate::check_custom_resolver_force_resolve::force_resolve_from_pnpmfile(
                    lockfile,
                    dispatch.freshness.pnpmfile_hook.map(std::convert::AsRef::as_ref),
                )
                .await
                .map_err(InstallError::CustomResolverForceResolve)?)
        }
        Err(error @ (FreshnessCheckError::Stale(_) | FreshnessCheckError::NoImporter { .. })) => {
            tracing::info!(
                target: "pnpm::install",
                reason = %error,
                "lockfile not usable as-is; falling through to a fresh resolve",
            );
            Ok(false)
        }
        Err(
            error @ (FreshnessCheckError::InvalidCatalog(_)
            | FreshnessCheckError::InvalidOverrides(_)
            | FreshnessCheckError::CalcPatchHashes(_)
            | FreshnessCheckError::InvalidPackageExtensionSelector(_)
            | FreshnessCheckError::ReadPackageHook(_)),
        ) => Err(error.into()),
    }
}

impl<'r> Settled<'r, '_> {
    fn take_verification_inputs<'install, Reporter: self::Reporter + 'static>(
        self,
        options: &mut InstallRunOptions<'install, '_>,
    ) -> crate::install::state_options::LockfileVerificationInputs<'r, 'install> {
        let trust_lockfile =
            options.save.effective_trust_lockfile(self.install.lockfile_policy.trust);
        crate::install::state_options::LockfileVerificationInputs {
            verifiers: &self.verification.resolution_verifiers,
            exotic_subdeps: &self.verification.exotic_subdeps,
            source: self.verification.cache_source(),
            local_policy: self.verification.local_policy.clone(),
            override_check: self.verification.take_valid_override::<Reporter>(
                &self.lockfiles.wanted,
                &mut options.verification,
            ),
            trust_lockfile,
        }
    }

    fn modules_tree(self) -> crate::install::state_options::ModulesTreeContext<'r> {
        crate::install::state_options::ModulesTreeContext {
            config: self.install.context.config,
            workspace_root: &self.projects.workspace.dirs.workspace_root,
            node_linker: self.install.execution.node_linker,
            included: self.mode.included,
        }
    }

    fn freshness_inputs(self) -> LockfileFreshnessInputs<'r, 'r> {
        let Self {
            install,
            loaded,
            lockfiles,
            projects: SettledProjects { workspace, scope, .. },
            ..
        } = self;
        super::wanted::freshness_inputs(
            install,
            (workspace, scope),
            loaded,
            &lockfiles.manifest_freshness_inputs,
        )
    }
}
