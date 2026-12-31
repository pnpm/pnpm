use super::super::{
    InstallError,
    modules_state::unapproved_recorded_ignored_builds,
};
use crate::{
    OptimisticRepeatInstallCheck,
    UpdateSeedPolicy,
    install_state::{
        Decision as OptimisticRepeatInstallDecision,
        RepeatInstallCheck,
        RepeatInstallOptions,
    },
};
use pnpm_config::Config;
use pnpm_modules_yaml::Host;
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
    Reporter,
    SummaryLog,
};
use pnpm_store_dir::StoreOperationLock;
use std::path::Path;

/// Take the store lock the install holds for its whole run, inside a
/// `pnpm::install` span of its own that shows how long the wait took.
pub(super) fn lock_store<Reporter: self::Reporter>(
    config: &Config,
) -> Result<StoreOperationLock, InstallError> {
    let _span = tracing::debug_span!(target: "pnpm::install", "lock_store").entered();
    config
        .lock_store_for_use(pnpm_reporter::emit_global_warning::<Reporter>)
        .map_err(InstallError::StoreLock)
}

/// Everything the optimistic repeat-install short-circuit consults.
pub(super) struct UpToDateCheck<'a> {
    pub(super) workspace: OptimisticRepeatInstallCheck<'a>,
    /// The projects the install covers.
    pub(super) scope: crate::install_state::Scope<'a>,
    pub(super) mutation: crate::ProjectMutation,
    pub(super) update_seed_policy: &'a UpdateSeedPolicy,
    pub(super) frozen_lockfile: bool,
    /// `--lockfile-only` or `--dry-run`: nothing is linked, so the project is
    /// not registered in the store.
    pub(super) resolve_only: bool,
    pub(super) disable_optimistic_repeat_install: bool,
}
impl UpToDateCheck<'_> {
    /// Whether a `--frozen-lockfile` install has no lockfile to install from.
    /// The repeat-install check would restore the file from the current
    /// lockfile, and a frozen install must not write it.
    fn frozen_lockfile_missing(&self) -> bool {
        self.frozen_lockfile
            && self.workspace.config.lockfile
            && !self.workspace.lockfile.is_loaded_or_on_disk()
    }
}
/// Whether nothing has changed since the previous successful install
/// (settings, workspace structure, manifest mtimes), so the whole pipeline can
/// be skipped and pnpm's "Already up to date" log emitted. The fast path runs
/// before any of the install setup (no lockfile reads, no verifier fan-out, no
/// `getContext`).
///
/// Only a full `pnpm install` may short-circuit. `add` and `remove` mutate
/// the manifest in memory and persist it after this run returns, so the
/// on-disk mtimes the check reads still describe the pre-mutation project,
/// without this gate a fresh workspace state would read as "nothing changed →
/// already up to date" and the mutation would never be resolved or
/// materialized. `pnpm update` is excluded through its seed policy: a
/// compatible bump leaves the manifest byte-identical, which the check would
/// likewise read as up to date and skip the registry re-resolution. A
/// `--frozen-lockfile` install never short-circuits: it always goes through
/// the dispatch so a `NoLockfile` or `OutdatedLockfile` error still fires
/// when the lockfile is missing or stale. It only skips the projects' own
/// lifecycle scripts when nothing changed.
///
/// A `--filter` narrowing does not disqualify the run: the check holds the
/// selected projects and the workspace projects they depend on, which is all a
/// filtered install would materialize.
pub(super) fn repeat_install_verdict(
    check: &UpToDateCheck<'_>,
    repeat_install: RepeatInstallCheck,
) -> Result<RepeatInstallVerdict, InstallError> {
    if !check.resolve_only {
        register_workspace_in_store(check.workspace.config, check.workspace.workspace_root)?;
    }
    let eligible = check.mutation.is_full_install()
        && matches!(check.update_seed_policy, UpdateSeedPolicy::KeepAll)
        && !check.workspace.config.force
        && !check.disable_optimistic_repeat_install;
    if !eligible || check.frozen_lockfile_missing() {
        return Ok(RepeatInstallVerdict::Changed);
    }
    let options =
        RepeatInstallOptions { scope: check.scope, frozen_lockfile: check.frozen_lockfile };
    if let OptimisticRepeatInstallDecision::Skipped { reason } =
        repeat_install(&check.workspace, options)
    {
        tracing::debug!(
            target: "pnpm::install",
            reason,
            "repeat-install fast path skipped; running the full install",
        );
        return Ok(RepeatInstallVerdict::Changed);
    }
    if crate::agent_skills::agent_skill_targets_changed(
        check.workspace.config,
        check.workspace.workspace_root,
    ) {
        return Ok(RepeatInstallVerdict::Changed);
    }
    if check.frozen_lockfile {
        return Ok(RepeatInstallVerdict::UnchangedFrozen);
    }
    Ok(if build_state_allows_short_circuit(check)? {
        RepeatInstallVerdict::Unchanged
    } else {
        RepeatInstallVerdict::Changed
    })
}
/// What [`repeat_install_verdict`] found.
#[derive(Debug, Clone, Copy)]
pub(super) enum RepeatInstallVerdict {
    /// The install runs in full.
    Changed,
    /// The install short-circuits with "Already up to date".
    Unchanged,
    /// A `--frozen-lockfile` install that changed nothing. It still runs, but
    /// the projects do not run their own lifecycle scripts.
    UnchangedFrozen,
}
/// Whether the recorded build state lets the fast path stand.
///
/// `strictDepBuilds` stays enforced across reruns:
/// an install that already recorded unapproved ignored builds must keep
/// failing until they are approved, not exit 0 via the fast path. An
/// `allowBuilds` change that newly permits one is already caught by
/// `settings_match` (the policy is part of the workspace state), which reports
/// drift and skips this branch, so the full install runs and rebuilds it.
///
/// A corrupt / unreadable `.modules.yaml` can't prove there are no recorded
/// ignored builds, so under strict mode the fast path is refused rather than
/// short-circuiting on a swallowed read error.
pub(super) fn build_state_allows_short_circuit(
    check: &UpToDateCheck<'_>,
) -> Result<bool, InstallError> {
    check_strict_dep_builds_for_fast_path(check.workspace.config)
}

/// Whether the builds `.modules.yaml` records allow the fast path to stand:
/// `strictDepBuilds` finds no unapproved build, and no build an
/// `--ignore-scripts` install withheld is waiting in a global virtual store.
/// A global virtual store keeps a withheld build's package in the slot of
/// the unbuilt package, so only the full install moves the project to the
/// slot of the built one.
pub(crate) fn check_strict_dep_builds_for_fast_path(config: &Config) -> Result<bool, InstallError> {
    let runs_withheld_builds = config.enable_global_virtual_store && !config.ignore_scripts;
    if !config.strict_dep_builds && !runs_withheld_builds {
        return Ok(true);
    }
    match pnpm_modules_yaml::read_repeat_install_state::<Host>(&config.modules_dir) {
        Ok(Some(modules)) if runs_withheld_builds && !modules.pending_builds.is_empty() => {
            Ok(false)
        }
        Ok(Some(_)) if !config.strict_dep_builds => Ok(true),
        Ok(Some(modules)) => {
            match unapproved_recorded_ignored_builds(modules.ignored_builds.as_ref(), config) {
                Ok(Some(package_names)) => Err(InstallError::IgnoredBuilds { package_names }),
                Ok(None) => Ok(true),
                // Unreadable state or a malformed `allowBuilds`: can't trust the
                // fast path, run the full install.
                Err(_) => Ok(false),
            }
        }
        Ok(None) => Ok(true),
        Err(_) => Ok(false),
    }
}

/// Whether an embedder's in-memory hooks differ from the ones the wanted
/// lockfile records: a different `pnpmfileChecksum`, or an untracked
/// `readPackage` hook that appeared or went away. The repeat-install check
/// detects a changed pnpmfile by its mtime, which in-memory hooks do not
/// have. An unchanged untracked hook does not count, as an unchanged
/// pnpmfile does not. An unreadable lockfile or hook counts as changed. A
/// missing lockfile leaves nothing to compare.
async fn pnpmfile_hook_override_changed(
    hooks: Option<std::sync::Arc<dyn pnpm_hooks::PnpmfileHooks>>,
    lockfile: pnpm_lockfile::MaybeLazyLockfile<'_>,
) -> bool {
    let Some(hooks) = hooks else { return false };
    let (recorded_checksum, recorded_untracked) = match lockfile.get() {
        Ok(Some(lockfile)) => {
            (lockfile.pnpmfile_checksum.clone(), lockfile.untracked_pnpmfile_read_package_hook())
        }
        Ok(None) => return false,
        Err(_) => return true,
    };
    recorded_checksum != hooks.calculate_pnpmfile_checksum().await
        || hooks
            .untracked_read_package_hook()
            .await
            .map_or(true, |current| current != recorded_untracked)
}

/// Reports a run the repeat-install fast path finished.
pub(super) fn report_already_up_to_date<Reporter: self::Reporter>(
    prefix: String,
) -> super::InstallRunOutcome {
    Reporter::emit(&LogEvent::Pnpm(PnpmLog {
        level: LogLevel::Info,
        message: "Already up to date".to_string(),
        prefix: prefix.clone(),
    }));
    Reporter::emit(&LogEvent::Summary(SummaryLog {
        level: LogLevel::Debug,
        prefix,
        new_projects: None,
        project_names: None,
    }));
    super::InstallRunOutcome::AlreadyUpToDate
}

/// Register the workspace root in the store's project registry, once per
/// install, with or without the global virtual store. The repeat-install
/// fast paths call it before they short-circuit, so a project installed
/// unregistered still gets an entry. Store prune walks the workspace's
/// `node_modules` to find every installed package, so one entry per
/// workspace is enough.
///
/// Store prune removes every global virtual store slot that no registered
/// project links to, so a global virtual store install fails when it cannot
/// register, see [`register_global_virtual_store_user`]. A hoisted install
/// writes no slots, so it registers like one without the global virtual store. Into a frozen store,
/// which is externally managed and may be read-only, it only logs the
/// failure. Other installs register best-effort and log a failure, because
/// hard links keep their store files. Loaded installs register the directory
/// holding their store manifest, which prune reads, and require durable
/// registration because their blobs have no project hardlinks to protect them.
pub(crate) fn register_workspace_in_store(
    config: &Config,
    workspace_root: &Path,
) -> Result<(), InstallError> {
    if config.node_linker == pnpm_config::NodeLinker::Loaded {
        return register_loaded_install(config, workspace_root);
    }
    if config.enable_global_virtual_store && config.node_linker != pnpm_config::NodeLinker::Hoisted
    {
        return register_global_virtual_store_install(config, workspace_root);
    }
    if config.frozen_store {
        return Ok(());
    }
    // Create the store root before calling `register_project` so its
    // `path_contains` guard can canonicalize the path instead of falling
    // through to a literal comparison that wrongly matches against
    // `<workspace>/../pacquet-store/v11`-shaped relative store paths
    // (resolved-on-disk: outside the workspace; lexical: starts with the
    // workspace prefix).
    if let Err(error) = std::fs::create_dir_all(pnpm_store_dir::StoreDir::root(&config.store_dir)) {
        tracing::warn!(
            target: "pnpm::install",
            ?error,
            "Failed to ensure store root exists before project registry write; install continues",
        );
    }
    if let Err(error) = pnpm_store_dir::register_project(&config.store_dir, workspace_root) {
        tracing::warn!(
            target: "pnpm::install",
            ?error,
            "Failed to register workspace root in the store project registry; install continues",
        );
    }
    Ok(())
}

fn register_loaded_install(config: &Config, workspace_root: &Path) -> Result<(), InstallError> {
    if config.frozen_store {
        return Ok(());
    }
    let loader_dir = config.store_loader_dir(workspace_root);
    std::fs::create_dir_all(&loader_dir)
        .map_err(|error| InstallError::CreateStoreLoaderDir { dir: loader_dir.clone(), error })?;
    pnpm_store_dir::register_loaded_project(&config.store_dir, &loader_dir)
        .map_err(InstallError::RegisterProject)
}

fn register_global_virtual_store_install(
    config: &Config,
    workspace_root: &Path,
) -> Result<(), InstallError> {
    let registered = register_global_virtual_store_user(config, workspace_root);
    if !config.frozen_store {
        return registered;
    }
    if let Err(error) = registered {
        tracing::warn!(
            target: "pnpm::install",
            ?error,
            "Failed to register workspace root in the frozen store's project registry; install continues",
        );
    }
    Ok(())
}

/// Register `workspace_root`, even when the store is inside it, which prune's
/// walk skips. Register a modules directory other than
/// `<workspace_root>/node_modules` too: prune's walk of the workspace misses
/// one outside it or under a hidden directory, and no setting may record it.
fn register_global_virtual_store_user(
    config: &Config,
    workspace_root: &Path,
) -> Result<(), InstallError> {
    pnpm_store_dir::register_loaded_project(&config.store_dir, workspace_root)
        .map_err(InstallError::RegisterProject)?;
    if config.modules_dir == workspace_root.join("node_modules") {
        return Ok(());
    }
    std::fs::create_dir_all(&config.modules_dir)
        .map_err(|error| InstallError::CreateModulesDirForRegistry {
            dir: config.modules_dir.clone(),
            error,
        })?;
    pnpm_store_dir::register_loaded_project(&config.store_dir, &config.modules_dir)
        .map_err(InstallError::RegisterProject)
}

impl super::RunExecution<'_> {
    /// The repeat-install check for this run. An embedder's changed in-memory
    /// hooks count as a change the check cannot see.
    pub(super) async fn repeat_install_verdict(
        &mut self,
        scope: &super::workspace::InstallScope<'_>,
    ) -> Result<RepeatInstallVerdict, InstallError> {
        let embedder_hooks = self.owned.projects.pnpmfile_hook_override.clone();
        self.check_custom_fetcher_reuse().await?;
        let verdict = scope.repeat_install_verdict(
            self.install,
            &self.owned,
            &self.mode,
            &self.workspace,
            self.options.repeat_install,
        )?;
        let changed = match verdict {
            RepeatInstallVerdict::Changed => true,
            RepeatInstallVerdict::Unchanged | RepeatInstallVerdict::UnchangedFrozen => false,
        };
        if changed
            || self.malformed_declaration_blocks_repeat_install(scope)
            || pnpmfile_hook_override_changed(embedder_hooks, self.install.context.lockfile).await
        {
            return Ok(RepeatInstallVerdict::Changed);
        }
        Ok(verdict)
    }
}
