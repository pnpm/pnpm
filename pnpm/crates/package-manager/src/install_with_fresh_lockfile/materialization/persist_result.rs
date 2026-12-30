use super::{
    super::{
        InstallWithFreshLockfileResult,
        errors::InstallWithFreshLockfileError,
        on_disk::{
            OnDiskOutput,
            finish_early_materialization,
        },
        persist::{
            HookedLockfile,
            after_all_resolved,
            persist_fresh_lockfile,
        },
    },
    FreshMaterialization,
};
use pnpm_lockfile::Lockfile;
use pnpm_reporter::Reporter;

impl<Reporter: self::Reporter + 'static> FreshMaterialization<'_, Reporter> {
    pub(super) async fn strict_peer_failure(
        &mut self,
        built_lockfile: &Lockfile,
    ) -> Option<Box<crate::InstallError>> {
        let failure = self.strict_peers
            .take()?
            .failure::<Reporter>(
                built_lockfile,
                &self.resolved.graph.peer_issue_importer_ids,
                self.install.drivers.config,
            )
            .await?;
        Some(Box::new(failure))
    }

    /// The strict verdict on the tree `node_modules` now holds. A rejection
    /// forgets the state that vouched for the previous tree right away, so
    /// no later failure of this install can leave it behind.
    async fn reject_linked_tree(
        &mut self,
        built_lockfile: &Lockfile,
    ) -> Option<Box<crate::InstallError>> {
        let state_root = self.strict_peers.as_ref()?.workspace.lockfile_dir;
        let error = self.strict_peer_failure(built_lockfile).await?;
        crate::install::forget_installed_state::<Reporter>(state_root, self.install.drivers.config);
        Some(error)
    }

    /// Runs `afterAllResolved` on the lockfile the install is going to save.
    /// Called before anything is linked, so a hook that rejects the lockfile
    /// leaves `node_modules` alone. `None` when the install saves no lockfile.
    pub(super) async fn hooked_lockfile(
        &self,
        built_lockfile: &Lockfile,
    ) -> Result<Option<HookedLockfile>, InstallWithFreshLockfileError> {
        if !self.install.drivers.config.lockfile || !self.install.execution.save_lockfile {
            return Ok(None);
        }
        after_all_resolved(
            built_lockfile,
            self.resolved.hooks.after_all_resolved_hook.as_ref(),
            self.resolved.hooks.after_all_resolved_log.clone(),
        )
        .await
        .map(Some)
    }

    /// The slots placed during resolution that the link phase can keep. An
    /// `afterAllResolved` hook is code of the project that ran after they were
    /// placed and may have changed them, so none are kept then.
    pub(super) async fn collect_placed_slots(
        &self,
        hooked: Option<&HookedLockfile>,
        wanted: &Lockfile,
        skipped: &pnpm_deps_restorer::SkippedSnapshots,
    ) -> pnpm_deps_restorer::PlacedSlots {
        let placed = finish_early_materialization(
            self.resolved.early_materializer.as_deref(),
            wanted.snapshots.as_ref(),
            skipped,
            self.install.drivers.logged_methods,
        )
        .await;
        match hooked {
            Some(HookedLockfile::Replaced(_)) => pnpm_deps_restorer::PlacedSlots::new(),
            Some(HookedLockfile::Unchanged) | None => placed,
        }
    }

    /// Removes the slots populated for a lockfile the hook rejected, except
    /// those the installed tree uses. Without a current lockfile nothing says
    /// which those are, so all of them stay.
    pub(super) async fn discard_early_materialization(&self) {
        let Some(current) = self.install.prior.lockfile else { return };
        finish_early_materialization(
            self.resolved.early_materializer.as_deref(),
            current.snapshots.as_ref(),
            &crate::SkippedSnapshots::new(),
            self.install.drivers.logged_methods,
        )
        .await;
    }

    pub(super) async fn persist_result(
        mut self,
        built_lockfile: Lockfile,
        hooked: Option<HookedLockfile>,
        on_disk: OnDiskOutput,
    ) -> Result<InstallWithFreshLockfileResult, InstallWithFreshLockfileError> {
        let strict_failure = self.reject_linked_tree(&built_lockfile).await;
        let save_lockfile = self.install.execution.save_lockfile && strict_failure.is_none();
        let persisted = persist_fresh_lockfile(
            built_lockfile,
            hooked.as_ref().filter(|_| save_lockfile),
            self.install.drivers.config,
            self.install.projects.lockfile_dir,
        )?;
        if save_lockfile
            && !self.install.execution.dry_run
            && let Some(prune) = self.resolved.patches.prune.take()
        {
            prune.run::<Reporter>().map_err(InstallWithFreshLockfileError::PruneUnusedPatches)?;
        }
        Ok(InstallWithFreshLockfileResult {
            hoisted: on_disk.hoisted,

            peer_issues: crate::ResolvedPeerIssues {
                importer_ids: self.resolved.graph.peer_issue_importer_ids,
                strict_failure,
            },
            wanted_lockfile: persisted.lockfile,
            saved_lockfile: persisted.saved_lockfile,
            ignored_builds: on_disk.ignored_builds,
            deferred_builds: on_disk.deferred_builds,
            skipped: on_disk.skipped,
            store_index_teardown: self.stores.writer_task,
        })
    }
}
