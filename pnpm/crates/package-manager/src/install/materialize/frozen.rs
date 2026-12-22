use super::{
    super::{
        InstallError,
        errors::map_frozen_lockfile_error,
    },
    FrozenScope,
    MaterializationInputs,
    MaterializationOutput,
    MaterializationWorkspace,
    Materialized,
    initial_materialization_ids,
    scope::{
        anchored_project_manifests,
        announce_headless_install,
        frozen_project_anchor_ids,
        present_builds_since,
        previously_skipped,
        prior_unbuilt_builds,
        settle_frozen_verification,
    },
};
use crate::InstallFrozenLockfile;
use pnpm_lockfile::{
    Lockfile,
    LockfileEntries,
};
use pnpm_reporter::Reporter;

impl<'a> MaterializationInputs<'a, '_> {
    fn groups(&self, lockfile: &Lockfile) -> crate::GroupSelection {
        crate::GroupSelection::classify(
            lockfile,
            self.modules.included,
            self.install.context.config.peer_edge_options(),
        )
    }

    fn frozen_lockfiles<'b>(
        &'b self,
        scope: &'b FrozenScope<'a>,
        lockfile: &'b Lockfile,
    ) -> pnpm_deps_restorer::FrozenLockfileInputs<'b> {
        pnpm_deps_restorer::FrozenLockfileInputs {
            wanted: scope.lockfile(),
            verified: lockfile,
            source: self.lockfiles.verification.cache_source(),
            current: self.lockfiles.current,
            current_entries: LockfileEntries::of_previous_install(self.lockfiles.current),
            resolution_verifiers: self.workspace.importers.requested_ids
                .map(|_| &[][..])
                .unwrap_or(self.lockfiles.verification.resolution_verifiers.as_slice()),
            policies: pnpm_deps_restorer::FrozenVerificationPolicies {
                exotic_subdeps: &self.lockfiles.verification.exotic_subdeps,
                local_policy: Some(&self.lockfiles.verification.local_policy),
            },
            planned_canonical_fetches: Some(&self.lockfiles.verification.planned_canonical_fetches),
        }
    }

    fn take_frozen_seed<'b>(
        &mut self,
        frozen_verification_override: Option<crate::LockfileVerificationOverride<'b>>,
    ) -> pnpm_deps_restorer::FrozenInstallSeed<'b> {
        pnpm_deps_restorer::FrozenInstallSeed {
            early_host_detection: self.execution.early_host_detection.take(),
            node_version: self.execution.effective_node_version.take(),
            skipped: self.modules.modules_manifest.map(|manifest| {
                manifest.skipped.clone()
            }),
            lockfile_verification_override: frozen_verification_override,
            known_requires_build: self.resolution.known_requires_build.take(),
        }
    }

    fn frozen_installer<'b>(
        &'b mut self,
        scope: &'b FrozenScope<'a>,
        lockfile: &'b Lockfile,
        frozen_verification_override: Option<crate::LockfileVerificationOverride<'b>>,
        prior_unbuilt_builds: &'b pnpm_deps_restorer::UnbuiltBuilds,
        previously_skipped: &'b pnpm_deps_restorer::SkippedSnapshots,
    ) -> InstallFrozenLockfile<'b> {
        let seed = self.take_frozen_seed(frozen_verification_override);
        InstallFrozenLockfile {
            drivers: pnpm_deps_restorer::FrozenInstallDrivers {
                config: self.install.context.config,
                http_client: self.install.context.http_client,
                pnpmfile_hook: self.resolution.pnpmfile_hook.as_ref(),
                tarball_mem_cache: Some(&self.downloads.tarball_mem_cache),
                fetch_caches: self.downloads.fetch_caches.as_ref(),
            },
            lockfiles: self.frozen_lockfiles(scope, lockfile),
            platform: pnpm_deps_restorer::FrozenPlatformOptions {
                supported_architectures: self.execution.supported_architectures,
                runtime_provisioning: cfg!(feature = "runtime-provisioning"),
                skip_runtimes: self.install.execution.skip_runtimes,
                ignore_local_packages: self.install.execution.mutation
                    == crate::ProjectMutation::Fetch,
                node_linker: self.install.execution.node_linker,
            },
            prior: pnpm_deps_restorer::PriorMaterialization {
                rebuild: self.modules.rebuild,
                hoisted_dependencies: self.modules.prior_hoisted_dependencies,
                hoisted_locations: self.modules.prior_hoisted_locations,
                present_builds: present_builds_since(&self.modules, self.install.context.config),
                unbuilt_builds: prior_unbuilt_builds,
                previously_skipped,
                prune: self.modules.prune,
                relink_every_slot_bin: self.modules.prior_changes.moved,
            },
            projects: pnpm_deps_restorer::FrozenProjectInputs {
                workspace_root: self.workspace.workspace_root,
                requester: self.execution.prefix,
                dependency_groups: &self.workspace.dependency_groups,
                groups: &scope.installer_groups,
                manifests: &scope.project_manifests,
                package_map_manifests: self.workspace.project_manifests,
            },
            seed,

            logged_methods: self.modules.logged_methods,
        }
    }

    pub(super) async fn frozen<Reporter: self::Reporter + 'static>(
        mut self,
    ) -> Result<MaterializationOutput, InstallError> {
        let lockfile = self.lockfiles.wanted.expect("dispatch verified lockfile is present");
        announce_headless_install::<Reporter>(
            lockfile,
            self.modules.rebuild,
            self.install.lockfile_policy.ignore_manifest_check
                && !self.install.execution.mutation.is_full_install(),
            self.execution.prefix,
        );
        let scope = self.workspace.frozen_scope(
            lockfile,
            self.hoisted_prior(),
            self.groups(lockfile),
            self.install.lockfile_policy.ignore_manifest_check,
        )?;
        assert_supported_lockfile_major(scope.lockfile());

        let verification = &self.lockfiles.verification;
        let frozen_verification_override = settle_frozen_verification::<Reporter>(
            self.workspace.importers.requested_ids,
            self.lockfiles.verification_override.take(),
            lockfile,
            &verification.resolution_verifiers,
            (verification.exotic_subdeps.clone(), verification.local_policy.clone()),
            (verification.cache_source(), &self.install.context.config.cache_dir),
        )
        .await?;
        let prior_unbuilt = prior_unbuilt_builds(self.modules.modules_manifest);
        let prior_skipped = previously_skipped(self.modules.modules_manifest);
        let frozen_result = self
            .frozen_installer(
                &scope,
                lockfile,
                frozen_verification_override,
                &prior_unbuilt,
                &prior_skipped,
            )
            .run::<Reporter>()
            .await
            // Surface a verification failure as the same top-level
            // `LockfileVerification` variant the eager paths use, rather
            // than nesting it under `FrozenLockfile`, the concurrent gate
            // is the same gate, run alongside the fetch.
            .map_err(map_frozen_lockfile_error)?;
        Ok(MaterializationOutput::from_frozen(frozen_result, (scope.groups, scope.narrowed)))
    }
}

fn assert_supported_lockfile_major(lockfile: &Lockfile) {
    let major = lockfile.lockfile_version.major;
    let supported = matches!(major, 9 | 12 | 13);
    debug_assert!(supported);
}

impl<'a> MaterializationWorkspace<'a> {
    fn frozen_scope(
        &self,
        lockfile: &Lockfile,
        hoisted_prior: Option<&Lockfile>,
        groups: crate::GroupSelection,
        ignore_manifest_check: bool,
    ) -> Result<FrozenScope<'a>, InstallError> {
        let skipped = crate::SkippedSnapshots::new();
        let narrowed = self.importers.narrow(lockfile, self.workspace_root)?;
        let lockfile = narrowed.as_ref().unwrap_or(lockfile);
        let closure = if let Some(selected) = self.importers.requested_ids {
            crate::selected_materialization_closure(
                lockfile,
                self.workspace_root,
                selected,
                Some(self.importers.real_ids),
                hoisted_prior,
                &groups,
                &skipped,
            )
        } else {
            let ids = (!ignore_manifest_check).then_some(self.importers.real_ids);
            let initial = initial_materialization_ids(lockfile, ids, None, None);
            crate::materialization_closure(
                lockfile,
                self.workspace_root,
                &initial,
                &groups,
                &skipped,
            )
        };
        let anchors = frozen_project_anchor_ids(
            self.importers.requested_ids,
            self.importers.real_ids,
            &closure,
        );
        let project_manifests =
            anchored_project_manifests(self.project_manifests, self.workspace_root, &anchors);
        let installer_groups = if self.importers.requested_ids.is_some() && hoisted_prior.is_some()
        {
            crate::GroupSelection::all()
        } else {
            groups.clone()
        };
        Ok(FrozenScope { closure, project_manifests, groups, installer_groups, narrowed })
    }
}

impl MaterializationOutput {
    fn from_frozen(
        frozen_result: pnpm_deps_restorer::InstallFrozenLockfileOutput,
        (groups, narrowed_lockfile): (crate::GroupSelection, Option<Lockfile>),
    ) -> Self {
        MaterializationOutput {
            materialized: Materialized {
                hoisted: frozen_result.hoisted,
                ignored_builds: frozen_result.ignored_builds,
                deferred_builds: frozen_result.deferred_builds,

                install_skipped: frozen_result.skipped,
                peer_issues: crate::ResolvedPeerIssues::default(),
                fresh_lockfile: None,
                groups: Some(groups),
                narrowed_lockfile: narrowed_lockfile.map(Box::new),
            },
            store_index_teardown: frozen_result.store_index_teardown,
        }
    }
}
