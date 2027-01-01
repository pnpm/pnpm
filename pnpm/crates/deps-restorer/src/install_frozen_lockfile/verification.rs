use super::{
    InstallFrozenLockfileError,
    LockfileVerificationOverride,
};
use crate::{
    AllowBuildPolicy,
    CheckVerdict,
    ConcurrentCheck,
    CreateVirtualStore,
    CreateVirtualStoreOutput,
    VirtualStoreLayout,
};
use pnpm_config::Config;
use pnpm_lockfile::{
    Lockfile,
    LockfileEntries,
};
use pnpm_lockfile_verification::{
    ExoticSubdepsPolicy,
    LocalResolutionPolicy,
    LockfileCacheSource,
    VerifyLockfileResolutionsOptions,
    verify_lockfile_resolutions,
};
use pnpm_reporter::Reporter;
use pnpm_resolving_resolver_base::ResolutionVerifier;
use std::{
    path::Path,
    sync::Arc,
};

/// The lockfile verification that runs alongside the fetch.
///
/// `precomputed` is a verdict the caller already has in flight; when it
/// is set the verifiers are not consulted. Empty `verifiers` with an
/// unenforced `exotic_subdeps` policy and no `precomputed` verdict means
/// `trustLockfile`, verification is a no-op.
pub(super) struct ConcurrentVerification<'a> {
    pub(super) lockfile: &'a Lockfile,
    pub(super) verifiers: &'a [Arc<dyn ResolutionVerifier>],
    pub(super) exotic_subdeps: ExoticSubdepsPolicy,
    pub(super) precomputed: Option<LockfileVerificationOverride<'a>>,
    pub(super) lockfile_source: Option<LockfileCacheSource<'a>>,
    pub(super) cache_dir: &'a Path,
    pub(super) local_policy: LocalResolutionPolicy,
}
/// Materialize the virtual store while verifying the lockfile, and
/// return the fetch's output once the lockfile is known trusted.
///
/// The verification is the fetch's concurrent check, so the verifiers'
/// per-entry registry round trips overlap the downloads. A rejected
/// lockfile aborts the fetch in flight, and the fetch drives the check
/// to its verdict before returning, so no dependency lifecycle script
/// can run on an unverified lockfile.
///
/// The verification verdict takes precedence over a fetch error, so an
/// unrelated fetch failure never masks a rejected lockfile: a fetch
/// failure waits for the verdict and only surfaces once the lockfile is
/// trusted.
pub(super) async fn fetch_verified<Reporter: self::Reporter>(
    create_virtual_store: CreateVirtualStore<'_>,
    verification: ConcurrentVerification<'_>,
) -> Result<CreateVirtualStoreOutput, InstallFrozenLockfileError> {
    let verifiers = verification.verifiers;
    let mut verdict = None;
    let check: ConcurrentCheck<'_> = Box::pin(async {
        let outcome = verification.run::<Reporter>().await;
        let decision = if outcome.is_ok() { CheckVerdict::Continue } else { CheckVerdict::Abort };
        verdict = Some(outcome);
        decision
    });
    let output = create_virtual_store.run_with_check::<Reporter>(Some(check)).await;
    verdict.expect("the fetch drives its concurrent check to its verdict")?;
    let output = output.map_err(InstallFrozenLockfileError::CreateVirtualStore)?;
    if output.fetch_failed.is_empty() {
        for verifier in verifiers {
            verifier.record_verified_fetches();
        }
    }
    Ok(output)
}
/// Load custom fetchers from the install's pnpmfiles, if any.
/// Returns `Ok(None)` when no pnpmfile exists or it exports no
/// fetchers, so the install path can skip the IPC overhead entirely.
/// A pnpmfile that fails to load or evaluate aborts the install, like
/// the custom-resolver load on the fresh-lockfile path.
pub(super) async fn load_custom_fetcher_session(
    hook: Option<&Arc<dyn pnpm_hooks::PnpmfileHooks>>,
    config: &Config,
) -> Result<Option<Arc<crate::CustomFetcherSession>>, InstallFrozenLockfileError> {
    let Some(hook) = hook else { return Ok(None) };
    let fetchers = hook
        .get_custom_fetchers()
        .await
        .map_err(|err| {
            tracing::error!(
                target: "pnpm::install",
                "Failed to get custom fetchers from pnpmfile: {err}",
            );
            InstallFrozenLockfileError::CustomFetcherHook(err)
        })?;
    if fetchers.is_empty() {
        return Ok(None);
    }
    Ok(Some(Arc::new(
        crate::CustomFetcherSession::with_config(fetchers, config)
            .map_err(InstallFrozenLockfileError::VersionPolicy)?,
    )))
}

impl ConcurrentVerification<'_> {
    async fn run<Reporter: self::Reporter>(self) -> Result<(), InstallFrozenLockfileError> {
        let ConcurrentVerification {
            lockfile,
            verifiers,
            exotic_subdeps,
            precomputed,
            lockfile_source,
            cache_dir,
            local_policy,
        } = self;
        if let Some(precomputed) = precomputed {
            return precomputed.await;
        }
        if verifiers.is_empty() && !exotic_subdeps.is_enforced() {
            return Ok(());
        }
        verify_lockfile_resolutions::<Reporter>(
            lockfile,
            verifiers,
            &VerifyLockfileResolutionsOptions {
                concurrency: None,
                lockfile_path: lockfile_source.map(|source| source.path),
                lockfile_stat: lockfile_source.and_then(|source| source.stat.cloned()),
                cache_dir: Some(cache_dir),
                replaced: None,
                repairs_lockfile: false,
                exotic_subdeps,
                local_policy: Some(local_policy),
            },
        )
        .await
        .map_err(InstallFrozenLockfileError::LockfileVerification)
    }
}

impl super::planning::FrozenInputs<'_> {
    // Validate path containment before cache construction can write to the store, even with trustLockfile.
    pub(super) fn verified_layout(
        &self,
        allow_build_policy: &AllowBuildPolicy,
        engine_name: Option<&str>,
        local_policy: pnpm_lockfile_verification::LocalResolutionPolicy,
    ) -> Result<VirtualStoreLayout, InstallFrozenLockfileError> {
        let install = self;
        let LockfileEntries { packages, snapshots } = install.entries();
        // Build the install-scoped slot-directory layout. When
        // `enable_global_virtual_store` is on the layout precomputes
        // each snapshot's `<scope>/<name>/<version>/<hash>` suffix
        // from [`pnpm_graph_hasher::calc_graph_node_hash`];
        // otherwise it falls through to the legacy
        // `to_virtual_store_name`-shaped flat name on every
        // `slot_dir` call. Either way every downstream consumer
        // (warm batch, cold batch, direct-dep symlinks, bin linker,
        // build module) routes through this one lookup.
        let phase_start = std::time::Instant::now();
        let layout = VirtualStoreLayout::new_cached(
            install.drivers.config,
            engine_name,
            install.layout_graph(snapshots, packages),
            Some(allow_build_policy),
            Some(install.projects.workspace_root),
            install.platform.supported_architectures,
        );
        tracing::info!(
            target: "pnpm::install::phase",
            phase = "virtual_store_layout",
            elapsed_ms = u64::try_from(phase_start.elapsed().as_millis()).unwrap_or(u64::MAX),
            "phase complete",
        );

        // Reject a lockfile whose dependency names, aliases, or
        // virtual-store slots would escape the project or the store once
        // joined into a filesystem path. Runs before any materialization
        // and before the warm-install skip filter, and unconditionally,
        // so it is not bypassed by `trustLockfile`, which disables the
        // resolution-verification fan-out where the offline name check
        // would otherwise run. The slot-containment half needs the
        // install-time `layout`, so it can't live in the verifier crate.
        pnpm_lockfile_verification::verify_lockfile_dependency_names(install.lockfiles.verified)
            .map_err(InstallFrozenLockfileError::LockfileVerification)?;
        pnpm_lockfile_verification::verify_lockfile_local_resolutions(
            install.lockfiles.verified,
            Some(local_policy),
        )
        .map_err(InstallFrozenLockfileError::LockfileVerification)?;
        pnpm_lockfile_verification::verify_lockfile_importer_snapshot_links(
            install.lockfiles.verified,
        )
        .map_err(InstallFrozenLockfileError::LockfileVerification)?;
        crate::validate_virtual_store_slot_containment(snapshots, &layout)
            .map_err(InstallFrozenLockfileError::LockfileVerification)?;

        Ok(layout)
    }
}
