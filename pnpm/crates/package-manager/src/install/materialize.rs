pub(super) use scope::initial_materialization_ids;

mod frozen;
mod missing_projects;
mod scope;
use super::{
    InstallError,
    build_workspace_packages_map,
    errors::{
        map_fresh_lockfile_error,
        map_frozen_lockfile_error,
    },
    run::InstallView,
};
use crate::{
    HoistedDependencies,
    InstallWithFreshLockfile,
    RebuildOptions,
    install_with_fresh_lockfile::{
        FreshInputs,
        OwnedInputs,
    },
};
use pnpm_catalogs_types::Catalogs;
use pnpm_lockfile::Lockfile;
use pnpm_modules_yaml::IncludedDependencies;
use pnpm_network::ThrottledClient;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_reporter::Reporter;
use pnpm_resolving_resolver_base::ResolutionVerifier;
use pnpm_tarball::MemCache;
use scope::{
    importer_manifests_by_id,
    lockfile_specifier_manifests_by_id,
    present_builds_since,
    previously_skipped,
    prior_unbuilt_builds,
    record_auto_dedupe_baseline,
    record_fresh_lockfile_verified,
};
use std::{
    collections::{
        BTreeMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::{
        Arc,
        atomic::AtomicU8,
    },
};

pub(super) struct MaterializationInputs<'a, 'install> {
    pub(super) install: InstallView<'a>,
    pub(super) overrides_root_dir: Option<&'install Path>,
    pub(super) resolution: MaterializationResolution<'a>,
    pub(super) lockfiles: MaterializationLockfiles<'a, 'install>,
    pub(super) workspace: MaterializationWorkspace<'a>,
    pub(super) modules: MaterializationModules<'a>,
    pub(super) execution: MaterializationExecution<'a>,
    pub(super) downloads: MaterializationDownloads,
}

pub(super) struct MaterializationWorkspace<'a> {
    pub(super) dependency_groups: Vec<DependencyGroup>,
    pub(super) project_manifests: &'a [(PathBuf, &'a PackageManifest)],
    pub(super) lockfile_specifier_project_manifests: Option<Vec<(PathBuf, PackageManifest)>>,
    pub(super) workspace_packages: WorkspacePackageSource<'a>,
    pub(super) importers: MaterializationImporters<'a>,
    pub(super) workspace_root: &'a Path,
    pub(super) catalogs: &'a Catalogs,
}

/// The importers a materialization installs.
pub(super) struct MaterializationImporters<'a> {
    pub(super) requested_ids: Option<&'a HashSet<String>>,
    pub(super) real_ids: &'a HashSet<String>,
    pub(super) direct_dependency_filter: Option<&'a crate::DirectDependencyFilter>,
}

impl MaterializationImporters<'_> {
    /// `lockfile`, whose importer ids are relative to `lockfile_root`,
    /// narrowed by [`Self::direct_dependency_filter`]. `None` without a
    /// filter.
    fn narrow(
        &self,
        lockfile: &Lockfile,
        lockfile_root: &Path,
    ) -> Result<Option<Lockfile>, InstallError> {
        self.direct_dependency_filter
            .map(|filter| filter.narrow(lockfile, lockfile_root))
            .transpose()
            .map_err(InstallError::UnmatchedDependencySelector)
    }
}

/// Where a fresh resolve takes its workspace-package index from.
pub(super) enum WorkspacePackageSource<'a> {
    /// Built once by the command for all its per-project installs.
    Shared(Arc<pnpm_resolving_resolver_base::WorkspacePackages>),
    /// Built from these projects, only when the fresh resolve runs.
    Projects(Option<&'a [pnpm_workspace::Project]>),
}

impl WorkspacePackageSource<'_> {
    fn into_packages(self) -> Option<Arc<pnpm_resolving_resolver_base::WorkspacePackages>> {
        match self {
            Self::Shared(packages) => Some(packages),
            Self::Projects(projects) => build_workspace_packages_map(projects).map(Arc::new),
        }
    }
}

pub(super) struct MaterializationModules<'a> {
    pub(super) included: IncludedDependencies,
    pub(super) rebuild: Option<&'a RebuildOptions>,
    pub(super) modules_manifest: Option<&'a pnpm_modules_yaml::ModulesLayout>,
    pub(super) prior_hoisted_dependencies: Option<&'a HoistedDependencies>,
    pub(super) prior_hoisted_locations: Option<&'a pnpm_deps_restorer::HoistedLocations>,
    pub(super) prune: pnpm_deps_restorer::PruneTreeOptions<'a>,
    pub(super) prior_changes: crate::install::state_options::PriorTreeChanges,
    pub(super) logged_methods: &'a AtomicU8,
}

pub(super) struct MaterializationExecution<'a> {
    pub(super) effective_node_version: Option<String>,
    pub(super) take_frozen_path: bool,
    pub(super) supported_architectures:
        Option<&'a pnpm_package_is_installable::SupportedArchitectures>,
    /// A host detection spawned right after the wanted lockfile parse;
    /// see [`pnpm_deps_restorer::materialization_plan::HostDetection::spawn`].
    /// Handed to whichever install path runs.
    pub(super) early_host_detection:
        Option<pnpm_deps_restorer::materialization_plan::HostDetection>,
    pub(super) resolve_only: Option<crate::install::state_options::ResolveOnly>,
    pub(super) can_prompt: bool,
    pub(super) save_lockfile: bool,
    pub(super) prefix: &'a str,
}

pub(super) struct MaterializationDownloads {
    pub(super) tarball_mem_cache: Arc<MemCache>,
    /// See `FreshFetchingInputs::prefetch_downloads`.
    pub(super) prefetch_downloads: Option<Arc<crate::PrefetchDownloads>>,
    /// See `FreshFetchingInputs::store_verification`.
    pub(super) store_verification: Option<Arc<crate::StoreVerification>>,
    pub(super) http_client_arc: Arc<ThrottledClient>,
    pub(super) fetch_caches: Option<pnpm_deps_restorer::SharedFetchCaches>,
    pub(super) tool_resolver: Option<crate::SharedToolResolver>,
}

pub(super) struct MaterializationLockfiles<'a, 'install> {
    pub(super) wanted: Option<&'a Lockfile>,
    /// An `Arc` handle to the same document as [`Self::wanted`], when
    /// the lazy loader holds one. Lets the fresh path seed the resolver
    /// without deep-copying a workspace-scale lockfile; `None` falls
    /// back to the copy.
    pub(super) wanted_shared: Option<Arc<Lockfile>>,
    pub(super) merge_wanted: Option<&'a Lockfile>,
    pub(super) current: Option<&'a Lockfile>,
    /// See `LoadedWorkspace::locked_registry_routes`.
    pub(super) locked_registries: Option<&'a std::collections::BTreeMap<String, String>>,
    pub(super) verification_override: Option<crate::LockfileVerificationOverride<'install>>,
    pub(super) verification: super::run::Verification,
}

pub(super) struct MaterializationResolution<'a> {
    pub(super) pnpmfile_hook: Option<Arc<dyn pnpm_hooks::PnpmfileHooks>>,
    pub(super) deploy_manifest_hook: bool,
    pub(super) manifest_spec_bumps: Option<&'a crate::ManifestSpecBumps>,
    pub(super) known_requires_build: Option<pnpm_deps_restorer::RequiresBuildBySnapshot>,
    pub(super) lockfile_check_sink: Option<crate::LockfileCheckSink>,
    /// `None` unless `strictPeerDependencies` can fail this run.
    pub(super) strict_peers: Option<crate::peer_dependency_issues::StrictPeerCheck<'a>>,
    pub(super) inputs: crate::install::run::ResolutionInputs,
}

/// The store-index writer's wind-down task; see
/// [`MaterializationOutput::store_index_teardown`].
pub(super) type StoreIndexTeardown =
    tokio::task::JoinHandle<Result<(), pnpm_store_dir::StoreIndexError>>;

/// What the install put on disk and what its resolution decided.
pub(super) struct Materialized {
    pub hoisted: pnpm_deps_restorer::InstalledHoistedState,
    pub(super) ignored_builds: Vec<String>,
    pub(super) deferred_builds: Vec<String>,
    pub(super) install_skipped: crate::SkippedSnapshots,
    /// Empty on the frozen path, which resolves nothing and so also
    /// leaves `fresh_lockfile` `None`.
    pub(super) peer_issues: crate::ResolvedPeerIssues,
    pub(super) fresh_lockfile: Option<Lockfile>,
    /// The frozen path's peer classification of the wanted lockfile, which
    /// the current lockfile is filtered with. `None` on the fresh path.
    pub(super) groups: Option<crate::GroupSelection>,
    /// See [`FrozenScope::narrowed`]. The current lockfile records this
    /// graph, which is what the install materialized.
    pub(super) narrowed_lockfile: Option<Box<Lockfile>>,
}

pub(super) struct MaterializationOutput {
    pub(super) materialized: Materialized,
    /// The store-index writer task, already winding down (both install
    /// paths dropped every writer handle before returning). The caller
    /// awaits it after the tail writes it can overlap with, the full
    /// rationale lives at the await site in `run.rs`.
    pub(super) store_index_teardown: StoreIndexTeardown,
}

pub(super) async fn materialize<Reporter: self::Reporter + 'static>(
    inputs: MaterializationInputs<'_, '_>,
) -> Result<MaterializationOutput, InstallError> {
    if inputs.execution.take_frozen_path {
        inputs.frozen::<Reporter>().await
    } else {
        inputs.fresh::<Reporter>().await
    }
}

/// What a frozen install materializes: the closure of the importers it
/// installs for, and the project manifests the bin links anchor on.
struct FrozenScope<'a> {
    closure: crate::MaterializationClosure,
    project_manifests: Vec<(PathBuf, &'a PackageManifest)>,
    /// The peer classification of the wanted lockfile, shared by every walk
    /// of this install.
    groups: crate::GroupSelection,
    /// The group selection handed to `InstallFrozenLockfile`: when a
    /// `--filter` hoisted install retains prior importers, `closure` has
    /// already applied `--no-optional` to the selected importers while
    /// keeping prior optional snapshots on unselected ones.
    installer_groups: crate::GroupSelection,
    /// The wanted lockfile narrowed by
    /// [`MaterializationImporters::direct_dependency_filter`].
    narrowed: Option<Lockfile>,
}

impl FrozenScope<'_> {
    fn lockfile(&self) -> &Lockfile {
        &self.closure.lockfile
    }
}

impl<'a, 'install> MaterializationInputs<'a, 'install> {
    /// The current lockfile when the layout is hoisted. See
    /// [`crate::selected_materialization_ids`].
    fn hoisted_prior(&self) -> Option<&'a Lockfile> {
        self.lockfiles.current.filter(|_| {
            self.install.execution.node_linker == pnpm_config::NodeLinker::Hoisted
        })
    }

    fn fresh_prior<'b>(
        &self,
        prior_unbuilt_builds: &'b pnpm_deps_restorer::UnbuiltBuilds,
        previously_skipped: &'b pnpm_deps_restorer::SkippedSnapshots,
    ) -> crate::install_with_fresh_lockfile::FreshPriorInstall<'b>
    where
        'a: 'b,
    {
        crate::install_with_fresh_lockfile::FreshPriorInstall {
            lockfile: self.lockfiles.current,
            hoisted_dependencies: self.modules.prior_hoisted_dependencies,
            hoisted_locations: self.modules.prior_hoisted_locations,
            unbuilt_builds: prior_unbuilt_builds,
            previously_skipped,
            present_builds: present_builds_since(&self.modules, self.install.context.config),
            prune: self.modules.prune,
            relink_every_slot_bin: self.modules.prior_changes.moved,
        }
    }

    /// `--update-checksums`, implied when the lockfile pins another hash than
    /// `lockfile.integrityTarget` names, since none of its hashes may carry
    /// forward.
    fn update_checksums(&self) -> bool {
        self.install.lockfile_policy.update_checksums
            || self.lockfiles.wanted.is_some_and(|lockfile| {
                lockfile.integrity_target() != self.install.context.config.lockfile_integrity_target
            })
    }

    fn fresh_inputs<'b>(
        &self,
        dependency_groups: &'b [DependencyGroup],
        resolution_verifiers: &'b [Arc<dyn ResolutionVerifier>],
        prior_unbuilt_builds: &'b pnpm_deps_restorer::UnbuiltBuilds,
        previously_skipped: &'b pnpm_deps_restorer::SkippedSnapshots,
    ) -> FreshInputs<'b>
    where
        'a: 'b,
        'install: 'b,
    {
        FreshInputs {
            update_checksums: self.update_checksums(),
            resolution_verifiers,
            drivers: crate::install_with_fresh_lockfile::FreshInstallDrivers {
                http_client: self.install.context.http_client,
                config: self.install.context.config,
                logged_methods: self.modules.logged_methods,
            },
            projects: crate::install_with_fresh_lockfile::FreshInstallProjects {
                dependency_groups,
                included: self.modules.included,
                requester: self.execution.prefix,
                lockfile_dir: self.workspace.workspace_root,
                supported_architectures: self.execution.supported_architectures,
                is_full_install: self.install.execution.mutation.is_full_install(),
                real_ids: self.workspace.importers.requested_ids.map(|_| {
                    self.workspace.importers.real_ids
                }),
                selected_ids: self.workspace.importers.requested_ids,
            },
            execution: self.fresh_execution(),
            manifests: crate::install_with_fresh_lockfile::FreshManifestOptions {
                deploy_hook: self.resolution.deploy_manifest_hook,
                overrides_root_dir: self.overrides_root_dir,
                spec_bumps: self.resolution.manifest_spec_bumps,
            },
            prior: self.fresh_prior(prior_unbuilt_builds, previously_skipped),
            lockfiles: crate::install_with_fresh_lockfile::FreshLockfileSeeds {
                wanted: self.lockfiles.wanted,
                merge_wanted: self.lockfiles.merge_wanted,
                locked_registries: self.lockfiles.locked_registries,
            },
        }
    }

    fn fresh_execution(&self) -> crate::install_with_fresh_lockfile::FreshInstallExecution {
        crate::install_with_fresh_lockfile::FreshInstallExecution {
            locked_package_policy: if self.install.lockfile_policy.trust {
                pnpm_resolving_resolver_base::LockedPackagePolicy::Trust
            } else {
                pnpm_resolving_resolver_base::LockedPackagePolicy::Verify
            },
            node_linker: self.install.execution.node_linker,
            resolve_only: self.execution.resolve_only,
            skip_runtimes: self.install.execution.skip_runtimes,
            dry_run: self.install.execution.dry_run,
            can_prompt: self.execution.can_prompt,
            policy_excludes: self.install.lockfile_policy.excludes,
            save_lockfile: self.execution.save_lockfile,
        }
    }

    fn into_owned_inputs(
        self,
        lockfile_verification_gate: Option<crate::LockfileVerificationGate>,
        exotic_subdeps: pnpm_lockfile_verification::ExoticSubdepsPolicy,
    ) -> OwnedInputs {
        OwnedInputs {
            wanted_lockfile_shared: self.lockfiles.wanted_shared,
            node_version: self.execution.effective_node_version,
            early_host_detection: self.execution.early_host_detection,
            pnpmfile_hook_override: self.resolution.pnpmfile_hook,
            lockfile: crate::install_with_fresh_lockfile::WantedLockfileHandles {
                verification_gate: lockfile_verification_gate,
                exotic_subdeps,
                check_sink: self.resolution.lockfile_check_sink,
            },
            resolution: self.resolution.inputs,
            fetching: crate::install_with_fresh_lockfile::FreshFetchingInputs {
                tarball_mem_cache: self.downloads.tarball_mem_cache,
                prefetch_downloads: self.downloads.prefetch_downloads,
                store_verification: self.downloads.store_verification,
                http_client_arc: self.downloads.http_client_arc,
                meta_cache: self.lockfiles.verification.meta_cache,
                fetch_caches: self.downloads.fetch_caches,
                tool_resolver: self.downloads.tool_resolver,
            },
            projects: crate::install_with_fresh_lockfile::FreshProjectInputs {
                lockfile_specifier_manifests: self.workspace
                    .lockfile_specifier_project_manifests
                    .map(|manifests| {
                        lockfile_specifier_manifests_by_id(manifests, self.workspace.workspace_root)
                    }),
                catalogs: self.workspace.catalogs.clone(),
                workspace_packages: self.workspace.workspace_packages.into_packages(),
            },
        }
    }

    /// Re-verify the existing lockfile alongside the fresh resolve,
    /// matching the pre-resolution gate: a committed lockfile that
    /// bypassed the policy locally is caught even though the resolver
    /// re-resolves from it. No-op when there's no lockfile
    /// (state 4) or verification is disabled. The pnpr override stays
    /// a blocking gate; it is a single round trip with nothing
    /// substantial to overlap.
    async fn start_fresh_verification<Reporter: self::Reporter>(
        &mut self,
    ) -> Result<Option<crate::LockfileVerificationGate>, InstallError> {
        if let Some(verification_override) = self.lockfiles
            .verification_override
            .take()
        {
            verification_override.await.map_err(map_frozen_lockfile_error)?;
            return Ok(None);
        }
        let shared_lockfile = self.lockfiles.wanted_shared
            .as_ref()
            .map(Arc::clone)
            .or_else(|| self.lockfiles.wanted.cloned().map(Arc::new));
        let Some(loaded_lockfile) = shared_lockfile else {
            return Ok(None);
        };
        pnpm_lockfile_verification::verify_lockfile_local_resolutions(
            &loaded_lockfile,
            Some(self.lockfiles.verification.local_policy.clone()),
        )
        .map_err(InstallError::LockfileVerification)?;
        Ok(self.spawn_fresh_verification_gate::<Reporter>(loaded_lockfile))
    }

    fn spawn_fresh_verification_gate<Reporter: self::Reporter>(
        &self,
        loaded_lockfile: Arc<Lockfile>,
    ) -> Option<crate::LockfileVerificationGate> {
        let replaced = self.resolution.inputs.update_seed_policy.replaced_fresh_lockfile_entries(
            &loaded_lockfile,
            self.workspace.importers.requested_ids,
            self.install.context.config,
            self.lockfiles.locked_registries,
        );
        let repairs_lockfile = matches!(
            self.resolution.inputs.update_seed_policy,
            crate::UpdateSeedPolicy::FixLockfile,
        );
        super::LockfileVerificationGate::spawn::<Reporter>(
            loaded_lockfile,
            &self.lockfiles.verification.resolution_verifiers,
            super::verification_gate::SpawnVerificationGateOptions {
                exotic_subdeps: self.lockfiles.verification.exotic_subdeps.clone(),
                cache_mode: if self.install.execution.dry_run {
                    pnpm_lockfile_verification::VerificationCacheMode::ReadOnly
                } else {
                    pnpm_lockfile_verification::VerificationCacheMode::ReadWrite
                },
                lockfile_source: self.lockfiles.verification.cache_source(),
                cache_dir: &self.install.context.config.cache_dir,
                replaced,
                repairs_lockfile,
                local_policy: self.lockfiles.verification.local_policy.clone(),
            },
        )
    }

    /// The importers the fresh resolve resolves: the projects on disk and the
    /// projects missing from disk.
    fn importer_manifests<'m>(
        &self,
        missing_projects: &'m [(String, PackageManifest)],
    ) -> BTreeMap<String, &'m PackageManifest>
    where
        'a: 'm,
    {
        let mut importer_manifests = importer_manifests_by_id(
            self.workspace.project_manifests,
            self.workspace.workspace_root,
        );
        importer_manifests.extend(
            missing_projects
                .iter()
                .map(|(importer_id, manifest)| (importer_id.clone(), manifest)),
        );
        importer_manifests
    }

    async fn fresh<Reporter: self::Reporter + 'static>(
        mut self,
    ) -> Result<MaterializationOutput, InstallError> {
        let lockfile_verification_gate = self.start_fresh_verification::<Reporter>().await?;
        let dependency_groups = std::mem::take(&mut self.workspace.dependency_groups);
        let resolution_verifiers =
            std::mem::take(&mut self.lockfiles.verification.resolution_verifiers);
        let exotic_subdeps = std::mem::take(&mut self.lockfiles.verification.exotic_subdeps);
        let cache_dir = self.install.context.config.cache_dir.as_path();
        let auto_dedupe_baseline = self.lockfiles.verification
            .auto_dedupe_baseline
            .take();
        let prior_unbuilt = prior_unbuilt_builds(self.modules.modules_manifest);
        let prior_skipped = previously_skipped(self.modules.modules_manifest);
        let missing_projects = self.missing_project_manifests()?;
        let fresh_result = InstallWithFreshLockfile {
            inputs: self.fresh_inputs(
                &dependency_groups,
                &resolution_verifiers,
                &prior_unbuilt,
                &prior_skipped,
            ),
            strict_peers: self.resolution.strict_peers.take(),
            importer_manifests: self.importer_manifests(&missing_projects),
            owned: self.into_owned_inputs(lockfile_verification_gate, exotic_subdeps.clone()),
        }
        .run::<Reporter>()
        .await
        .map_err(map_fresh_lockfile_error)?;
        record_fresh_lockfile_verified(
            &fresh_result,
            cache_dir,
            &resolution_verifiers,
            &exotic_subdeps,
        );
        record_auto_dedupe_baseline(&fresh_result, auto_dedupe_baseline.as_ref());
        Ok(fresh_materialization_output(fresh_result))
    }
}

fn fresh_materialization_output(
    fresh_result: crate::install_with_fresh_lockfile::InstallWithFreshLockfileResult,
) -> MaterializationOutput {
    MaterializationOutput {
        materialized: Materialized {
            hoisted: fresh_result.hoisted,
            ignored_builds: fresh_result.ignored_builds,
            deferred_builds: fresh_result.deferred_builds,
            install_skipped: fresh_result.skipped,
            peer_issues: fresh_result.peer_issues,
            fresh_lockfile: fresh_result.wanted_lockfile,
            groups: None,
            narrowed_lockfile: None,
        },
        store_index_teardown: fresh_result.store_index_teardown,
    }
}
