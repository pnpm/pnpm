use super::{
    FreshInputs,
    OwnedInputs,
    errors::InstallWithFreshLockfileError,
    hook_log_fn,
    manifest_transforms,
    persist::fix_lockfile_copy,
    plan::{
        include_transitive_optional_dependencies,
        is_partial_workspace_selection,
    },
    resolution::{
        ManifestSlots,
        start_early_materialization,
    },
    resolver_setup,
    seed_policy::{
        UpdateSeedPolicy,
        update_reuse_scopes,
    },
};

mod stores;
use crate::store_init::init_store_dir_best_effort;
use pnpm_config::{
    Config,
    NodeLinker,
    TrustPolicy,
};
use pnpm_lockfile::Lockfile;
use pnpm_network::AuthHeaders;
use pnpm_reporter::Reporter;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::Arc,
};
use stores::open_stores;

/// What the setup phase hands the resolve phase: the registries, the
/// pick policy, the store handles and the resolver chain, plus what the
/// inputs and the resolution observer fix for the whole install.
pub(super) struct ResolverSetup {
    pub(super) workspace_packages: Option<Arc<pnpm_resolving_resolver_base::WorkspacePackages>>,
    pub(super) completion_observer: Option<Arc<dyn crate::ResolutionObserver>>,
    pub(super) observer: ObserverSettings,
    pub(super) shape: InstallShape,
    pub(super) policy: crate::resolution_policy::PickPolicy,
    pub(super) registries: resolver_setup::Registries,
    pub(super) stores: resolver_setup::StoreIndexHandles,
    pub(super) chain: resolver_setup::ResolverChain,
}
/// What the inputs fix about the install before anything resolves.
#[expect(clippy::struct_excessive_bools, reason = "facts the inputs fix about the install")]
pub(super) struct InstallShape {
    pub(super) is_hoisted: bool,
    pub(super) link_options: pnpm_cmd_shim::LinkBinsOptions,
    /// Whether the run materializes less than the resolve pass walked, so
    /// neither the prefetcher nor the early materializer can predict what the
    /// install imports. A `--filter` workspace selection narrows the
    /// importers; a `--prod` / `--dev` run narrows their dependency groups
    /// (pnpm/pnpm#881).
    pub(super) materializes_subset: bool,
    pub(super) verify_filtered_repair: bool,
    pub(super) include_transitive_optional_dependencies: bool,
}
impl InstallShape {
    fn derive(install: FreshInputs<'_>, update_seed_policy: &UpdateSeedPolicy) -> Self {
        let is_hoisted = matches!(install.execution.node_linker, NodeLinker::Hoisted);
        let partial_selection = is_partial_workspace_selection(
            install.projects.real_ids,
            install.projects.selected_ids,
        );
        Self {
            is_hoisted,
            link_options: crate::shim_link_options(
                install.drivers.config,
                install.execution.node_linker,
            ),
            materializes_subset: partial_selection || install.resolve_widened_groups(),
            verify_filtered_repair: matches!(update_seed_policy, UpdateSeedPolicy::FixLockfile)
                && partial_selection,
            include_transitive_optional_dependencies: include_transitive_optional_dependencies(
                install.projects.is_full_install,
                install.included(),
            ),
        }
    }
}
/// What the resolution observer fixes for the resolvers when one drives
/// the install. Overrides cannot take the fast update while an observer
/// must see every resolution.
pub(super) struct ObserverSettings {
    pub(super) package_version_guard:
        Option<Arc<dyn pnpm_resolving_resolver_base::PackageVersionGuard>>,
    minimum_release_age_exclude_override: Option<Vec<String>>,
    pub(super) can_fast_update_overrides: bool,
    pub(super) max_snapshots: Option<usize>,
    pub(super) cancel: pnpm_resolving_deps_resolver::ResolutionCancel,
}
impl ObserverSettings {
    fn of(observer: Option<&Arc<dyn crate::ResolutionObserver>>) -> Self {
        Self {
            package_version_guard: observer.and_then(|observer| observer.package_version_guard()),
            minimum_release_age_exclude_override: observer.and_then(|observer| {
                observer.minimum_release_age_exclude_override()
            }),
            can_fast_update_overrides: observer.is_none(),
            max_snapshots: observer.and_then(|observer| observer.max_snapshots()),
            cancel: pnpm_resolving_deps_resolver::ResolutionCancel::from_option(observer.and_then(
                |observer| observer.cancellation_check(),
            )),
        }
    }
}

fn take_auth(config: &Config, auth_override: &mut Option<Arc<AuthHeaders>>) -> Arc<AuthHeaders> {
    auth_override.take().unwrap_or_else(|| Arc::clone(&config.auth_headers))
}

fn take_resolution_observer(
    observer: &mut Option<Arc<dyn crate::ResolutionObserver>>,
) -> (
    Option<Arc<dyn crate::ResolutionObserver>>,
    ObserverSettings,
    Option<pnpm_tarball::SharedReportedProgressKeys>,
) {
    let observer = observer.take();
    let settings = ObserverSettings::of(observer.as_ref());
    let progress_reported = observer.as_ref().and_then(|observer| observer.progress_reported());
    (observer, settings, progress_reported)
}

/// Open the store, resolve the registries and build the resolver chain.
/// Consumes the auth override, the resolution observer, the workspace
/// packages and the pnpmfile override off `owned`.
pub(super) async fn set_up_resolvers<Reporter: self::Reporter + 'static>(
    install: FreshInputs<'_>,
    owned: &mut OwnedInputs,
) -> Result<ResolverSetup, InstallWithFreshLockfileError> {
    let shape = InstallShape::derive(install, &owned.resolution.update_seed_policy);
    // The pnpr override when supplied, else the config's npmrc headers;
    // shared by every registry-touching resolver below.
    let auth_headers = take_auth(install.drivers.config, &mut owned.resolution.auth_override);
    let (resolution_observer, observer, progress_reported) =
        take_resolution_observer(&mut owned.resolution.observer);

    let store_dir = &install.drivers.config.store_dir;
    // Eagerly create `files/00..ff` under the v11 store root so per-
    // tarball CAFS writes never pay a `create_dir_all` syscall on the
    // hot path.
    // See [`init_store_dir_best_effort`] for the error-degradation
    // policy shared with `create_virtual_store.rs`. Skipped under
    // `frozenStore`: the store is read-only and complete, so no
    // directory creation is attempted under its root.
    if !install.drivers.config.frozen_store {
        init_store_dir_best_effort(store_dir).await;
    }

    let registries = resolver_setup::resolve_registries(
        install.drivers.config,
        install.lockfiles.locked_registries,
    )?;

    // Shared with `pacquet add`'s explicit-spec pre-resolution via
    // [`PickPolicy`] so both pick the same version.
    let policy = crate::resolution_policy::PickPolicy::from_config_with_extra_excludes(
        install.drivers.config,
        observer.minimum_release_age_exclude_override.as_deref(),
    )
    .map_err(InstallWithFreshLockfileError::MinimumReleaseAgeExclude)?;

    // `caches` records, among other things, the package-status
    // progress emitted by resolve-time prefetches: `CreateVirtualStore`
    // still emits `resolved` later, but skips duplicate `fetched` /
    // `found_in_store` statuses for keys already reported here.
    let stores = open_stores(install, owned, progress_reported, store_dir).await;

    let chain = build_fresh_resolver_chain::<Reporter>(
        install,
        owned,
        &stores,
        &registries,
        &policy,
        &shape,
        ResolverAccess { auth_headers, observer: resolution_observer.clone() },
    )
    .await?;
    Ok(ResolverSetup {
        workspace_packages: owned.projects.workspace_packages.take(),
        completion_observer: resolution_observer,
        observer,
        shape,
        policy,
        registries,
        stores,
        chain,
    })
}
pub(super) struct ResolverAccess {
    auth_headers: Arc<AuthHeaders>,
    observer: Option<Arc<dyn crate::ResolutionObserver>>,
}
pub(super) async fn build_fresh_resolver_chain<Reporter: self::Reporter + 'static>(
    install: FreshInputs<'_>,
    owned: &mut OwnedInputs,
    stores: &resolver_setup::StoreIndexHandles,
    registries: &resolver_setup::Registries,
    policy: &crate::resolution_policy::PickPolicy,
    shape: &InstallShape,
    access: ResolverAccess,
) -> Result<resolver_setup::ResolverChain, InstallWithFreshLockfileError> {
    resolver_setup::build_resolver_chain::<Reporter>(resolver_setup::ResolverChainInputs {
        fetching: crate::install_with_fresh_lockfile::resolution_inputs::ResolverFetchContext {
            http_client: &owned.fetching.http_client_arc,
            git_sources: &stores.caches.git_source_cache,
            tarballs: &owned.fetching.tarball_mem_cache,
            auth_headers: &access.auth_headers,
            progress_reported: &stores.caches.progress_reported,
            prefetch: install.execution.fetches_into_store()
                || prefetch_downloads(install.execution.lockfile_only(), shape.materializes_subset),
            tracked: owned.fetching.prefetch_downloads.as_ref(),
            tool_resolver: owned.fetching.tool_resolver.as_ref(),
        },
        hooks: crate::install_with_fresh_lockfile::resolution_inputs::ResolverChainHooks {
            pnpmfile: owned.pnpmfile_hook_override.take(),
            observer: access.observer,
        },
        project: crate::install_with_fresh_lockfile::resolution_inputs::ResolverChainProject {
            root: install.projects.lockfile_dir,
            requester: install.projects.requester,
            supported_architectures: install.projects.supported_architectures,
            lockfile: install.lockfiles.wanted,
            local_filesystem_policy: owned.resolution.local_filesystem_policy,
        },
        registry: crate::install_with_fresh_lockfile::resolution_inputs::ResolverRegistryContext {
            named: &registries.by_scope,
            by_prefix: &registries.named,
            declared: &registries.declared,
            cache: &owned.fetching.meta_cache,
            full_metadata: policy.full_metadata,
            needs_full_metadata: Arc::clone(&policy.needs_full_metadata_for),
        },
        store: crate::install_with_fresh_lockfile::resolution_inputs::ResolverStoreContext {
            dir: &install.drivers.config.store_dir,
            index: stores.index.as_ref(),
            index_writer: &stores.writer,
            verified_files_cache: &stores.caches.verified_files,
        },
        config: install.drivers.config,
    })
    .await
}
/// The pnpmfile's hooks and the loggers that report their use.
pub(super) struct PnpmfileHooks {
    pub(super) pnpmfile_hook: Option<Arc<dyn pnpm_hooks::PnpmfileHooks>>,
    pub(super) read_package_log: Option<pnpm_hooks::HookLogFn>,
    pub(super) after_all_resolved_log: Option<pnpm_hooks::HookLogFn>,
}
impl PnpmfileHooks {
    fn load<Reporter: self::Reporter>(
        pnpmfile_hook: Option<Arc<dyn pnpm_hooks::PnpmfileHooks>>,
        lockfile_dir: &Path,
    ) -> Self {
        let log = |name: &'static str| {
            pnpmfile_hook.as_ref().map(|_| hook_log_fn::<Reporter>(lockfile_dir, name))
        };
        PnpmfileHooks {
            read_package_log: log("readPackage"),
            after_all_resolved_log: log("afterAllResolved"),
            pnpmfile_hook,
        }
    }
}
/// What resolution reads that is settled before the resolve pass runs.
///
/// Two views the pass reads borrow values this struct owns: the
/// manifests as the pnpmfile rewrote them, and the wanted lockfile as
/// `fix-lockfile` repaired it.
pub(super) struct ResolutionPrep<Reporter> {
    pub(super) early_materializer:
        Option<Arc<crate::early_materializer::EarlyMaterializer<Reporter>>>,
    pub(super) trust: TrustGate,
    pub(super) transforms: manifest_transforms::ManifestTransforms,
    pub(super) fixed_wanted_lockfile: Option<Lockfile>,
    pub(super) wanted_lockfile_shared: Option<Arc<Lockfile>>,
    pub(super) patches: Patches,
    pub(super) hooks: PnpmfileHooks,
    pub(super) reuse: UpdateReuseScopes,
}
/// The `trustPolicy='no-downgrade'` gate, threaded into every resolve so
/// the npm resolver re-applies it to freshly picked versions. Full
/// metadata is forced on under the policy, so the picker hands the
/// resolver the per-version `time` and trust evidence the check reads.
pub(super) struct TrustGate {
    pub(super) policy: Option<TrustPolicy>,
    pub(super) exclude: Option<pnpm_config::version_policy::PackageVersionPolicy>,
}
impl TrustGate {
    fn of(config: &Config) -> Result<Self, InstallWithFreshLockfileError> {
        Ok(Self {
            policy: resolver_trust_policy(config.trust_policy),
            exclude: config.trust_policy_exclude
                .as_deref()
                .filter(|patterns| !patterns.is_empty())
                .map(pnpm_config::version_policy::create_package_version_policy)
                .transpose()
                .map_err(InstallWithFreshLockfileError::TrustPolicyExclude)?,
        })
    }
}
/// `pnpm-workspace.yaml`'s `patchedDependencies`, resolved once per
/// install: the record grouped by package name that the resolver
/// consults at every per-node lookup to attach `(patch_hash=<hash>)` to
/// the matched package's `pkgIdWithPatchHash`, and the user's verbatim
/// keys mapped to their patch-file hashes for the lockfile's top-level
/// `patchedDependencies` block.
pub(super) struct Patches {
    pub(super) record: Option<Arc<pnpm_patching::PatchGroupRecord>>,
    pub(super) hashes: Option<BTreeMap<String, String>>,
    /// The unused entries [`Self::hashes`] no longer holds, to remove once
    /// the lockfile is saved.
    pub(super) prune: Option<crate::patch::UnusedPatchPrune>,
}
impl Patches {
    fn resolve(config: &Config) -> Result<Self, InstallWithFreshLockfileError> {
        Ok(Self {
            record: config
                .resolved_patched_dependencies()
                .map_err(InstallWithFreshLockfileError::ResolvePatchedDependencies)?
                .map(Arc::new),
            hashes: config
                .patched_dependency_hashes()
                .map_err(InstallWithFreshLockfileError::CalcPatchHashes)?,
            prune: None,
        })
    }

    /// Leave the `unused` patches that `unused: prune` removes out of the
    /// lockfile.
    pub(super) fn prune_unused(
        &mut self,
        config: &Config,
        unused: Vec<String>,
    ) -> Result<(), InstallWithFreshLockfileError> {
        let Some(prune) = crate::patch::UnusedPatchPrune::plan(config, unused)
            .map_err(InstallWithFreshLockfileError::PruneUnusedPatches)?
        else {
            return Ok(());
        };
        if let Some(hashes) = &mut self.hashes {
            hashes.retain(|key, _| !prune.patches().contains(key));
        }
        self.hashes = self.hashes
            .take()
            .filter(|hashes| !hashes.is_empty());
        self.prune = Some(prune);
        Ok(())
    }
}
/// Where lockfile reuse is suppressed: `pnpm update` must re-resolve
/// its targets (and their subtrees) to highest-in-range, and a custom
/// resolver may widen the scope to everything via
/// `shouldRefreshResolution`.
pub(super) struct UpdateReuseScopes {
    pub(super) scope: pnpm_resolving_deps_resolver::UpdateReuseScope,
    pub(super) by_importer: BTreeMap<String, pnpm_resolving_deps_resolver::UpdateReuseScope>,
}
impl UpdateReuseScopes {
    /// A throwing `shouldRefreshResolution` hook propagates and aborts.
    async fn settle(
        update_seed_policy: &UpdateSeedPolicy,
        custom_resolvers: &[Arc<dyn pnpm_hooks::CustomResolver>],
        wanted_lockfile: Option<&Lockfile>,
    ) -> Result<Self, InstallWithFreshLockfileError> {
        let (mut scope, mut by_importer) = update_reuse_scopes(update_seed_policy);
        if custom_resolver_forces_resolve(custom_resolvers, wanted_lockfile).await? {
            scope = pnpm_resolving_deps_resolver::UpdateReuseScope::None;
            by_importer.clear();
        }
        Ok(Self { scope, by_importer })
    }
}
/// Runs between the resolvers being built and the resolve pass. A custom
/// resolver may drop every reuse scope here.
pub(super) async fn prepare_resolution<'a, Reporter: self::Reporter + 'static>(
    install: FreshInputs<'a>,
    owned: &mut OwnedInputs,
    setup: &mut ResolverSetup,
    manifests: &mut ManifestSlots<'a>,
) -> Result<ResolutionPrep<Reporter>, InstallWithFreshLockfileError> {
    let config = install.drivers.config;
    let lockfile_dir = install.projects.lockfile_dir;
    let early_materializer = (!has_scanner(setup).await?)
        .then(|| start_early_materialization::<Reporter>(install, owned, setup))
        .flatten();
    let trust = TrustGate::of(config)?;
    let transforms = manifests.transform(
        config,
        &owned.projects.catalogs,
        lockfile_dir,
        install.manifests.deploy_hook,
        install.manifests.overrides_root_dir,
    )?;

    let fixed_wanted_lockfile =
        fix_lockfile_copy(&owned.resolution.update_seed_policy, install.lockfiles.wanted);
    let wanted_lockfile = fixed_wanted_lockfile.as_ref().or(install.lockfiles.wanted);
    // The repair copy above replaced the document, so the loader's
    // handle no longer describes `wanted_lockfile`.
    let wanted_lockfile_shared = fixed_wanted_lockfile
        .is_none()
        .then_some(owned.wanted_lockfile_shared.take())
        .flatten();
    let patches = Patches::resolve(config)?;

    // Kept past the resolver hand-off (which consumes `pnpmfile_hook`) so
    // the `afterAllResolved` hook can transform the lockfile before it is
    // written.
    let hooks = PnpmfileHooks::load::<Reporter>(setup.chain.pnpmfile_hook.take(), lockfile_dir);
    let reuse = UpdateReuseScopes::settle(
        &owned.resolution.update_seed_policy,
        &setup.chain.custom_resolvers,
        wanted_lockfile,
    )
    .await?;
    Ok(ResolutionPrep {
        early_materializer,
        trust,
        transforms,
        fixed_wanted_lockfile,
        wanted_lockfile_shared,
        patches,
        hooks,
        reuse,
    })
}
/// Whether a custom resolver's `shouldRefreshResolution` hook demands a full
/// re-resolve. A throwing hook propagates and aborts.
pub(super) async fn custom_resolver_forces_resolve(
    custom_resolvers_raw: &[Arc<dyn pnpm_hooks::CustomResolver>],
    wanted_lockfile: Option<&Lockfile>,
) -> Result<bool, InstallWithFreshLockfileError> {
    let Some(lockfile) = wanted_lockfile else { return Ok(false) };
    crate::check_custom_resolver_force_resolve::check_custom_resolver_force_resolve(
        custom_resolvers_raw,
        lockfile,
    )
    .await
    .map_err(InstallWithFreshLockfileError::CustomResolverForceResolve)
}
/// The hash of the project's `.pnpmfile.{cjs,mjs}` when it exports hooks,
/// `None` otherwise. Resolution has already spawned the pnpmfile worker
/// (every `readPackage` runs through it), so the gate query is cheap.
pub(super) async fn pnpmfile_checksum(
    after_all_resolved_hook: Option<&Arc<dyn pnpm_hooks::PnpmfileHooks>>,
) -> Option<String> {
    let hook = after_all_resolved_hook?;
    hook.calculate_pnpmfile_checksum().await
}
/// Whether the resolver prefetches the tarball of each package it resolves.
/// A lockfile-only resolve never fetches, and see
/// [`InstallShape::materializes_subset`] for the other case. A run that
/// fetches into the store (`FreshInstallExecution::fetches_into_store`)
/// prefetches regardless: the prefetch is its fetch.
pub(super) fn prefetch_downloads(lockfile_only: bool, materializes_subset: bool) -> bool {
    !lockfile_only && !materializes_subset
}
/// The trust policy the resolver enforces: `Off` means it enforces none.
pub(super) fn resolver_trust_policy(configured: TrustPolicy) -> Option<TrustPolicy> {
    match configured {
        TrustPolicy::Off => None,
        TrustPolicy::NoDowngrade => Some(TrustPolicy::NoDowngrade),
    }
}
pub(super) fn resolver_update_behavior(
    update_seed_policy: &UpdateSeedPolicy,
) -> pnpm_resolving_resolver_base::UpdateBehavior {
    if matches!(update_seed_policy, UpdateSeedPolicy::RefreshRevisions) {
        return pnpm_resolving_resolver_base::UpdateBehavior::Patches;
    }
    pnpm_resolving_resolver_base::UpdateBehavior::Off
}

async fn has_scanner(setup: &ResolverSetup) -> Result<bool, InstallWithFreshLockfileError> {
    let Some(hook) = &setup.chain.pnpmfile_hook else { return Ok(false) };
    hook.has_scanner().await.map_err(InstallWithFreshLockfileError::PnpmfileHook)
}
