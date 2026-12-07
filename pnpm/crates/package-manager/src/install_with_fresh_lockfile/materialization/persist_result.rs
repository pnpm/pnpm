use super::{
    FreshMaterialization,
    InstallWithFreshLockfileError,
    InstallWithFreshLockfileResult,
    Lockfile,
    OnDiskOutput,
    Reporter,
    persist_fresh_lockfile,
};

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
    ) -> Option<crate::StrictPeerFailure> {
        let state_root = self.strict_peers.as_ref()?.workspace.lockfile_dir;
        let error = self.strict_peer_failure(built_lockfile).await?;
        let config = self.install.drivers.config;
        crate::install::forget_installed_state::<Reporter>(state_root, config);
        let wanted_lockfile =
            self.install.projects.lockfile_dir.join(config.wanted_lockfile_name());
        Some(crate::StrictPeerFailure {
            error,
            record_installed: config.lockfile && wanted_lockfile.is_file(),
        })
    }

    pub(super) async fn persist_result(
        mut self,
        built_lockfile: Lockfile,
        on_disk: OnDiskOutput,
    ) -> Result<InstallWithFreshLockfileResult, InstallWithFreshLockfileError> {
        let strict_failure = self.reject_linked_tree(&built_lockfile).await;
        let save_lockfile = self.install.execution.save_lockfile && strict_failure.is_none();
        let persisted = persist_fresh_lockfile(
            built_lockfile,
            self.install.drivers.config,
            self.install.projects.lockfile_dir,
            save_lockfile,
            (
                self.resolved.hooks.after_all_resolved_hook.as_ref(),
                self.resolved.hooks.after_all_resolved_log.clone(),
            ),
        )
        .await?;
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
