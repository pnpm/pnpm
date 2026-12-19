mod stale_peer_pins;

use self::stale_peer_pins::release_stale_peer_pins;
use super::{
    ResolveWorkspaceResult,
    finish::finish,
    hoist_waves::run_hoist_rounds,
    importers::{
        InitializedImporters,
        init_importers,
        share_root_deps,
        sorted_importers,
    },
    options::{
        PassSettings,
        WorkspaceImporter,
        WorkspaceResolveOptions,
    },
    time_based::time_cutoff,
};
use crate::{
    resolve_dependency_tree::WorkspaceTreeCtx,
    resolve_importer::{
        ResolveImporterError,
        ResolveImporterOptions,
    },
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_resolving_resolver_base::{
    PreferredVersions,
    Resolver,
};
use std::{
    collections::BTreeMap,
    sync::Arc,
};

/// A dependency tree before automatic peer installation and peer-context resolution.
/// Dropping an intermediate tree avoids all peer processing for that tree.
pub struct ResolvedWorkspaceDependencies {
    workspace: Arc<WorkspaceTreeCtx>,
    settings: PassSettings,
    initialized: InitializedImporters,
    time: BTreeMap<String, String>,
}

impl ResolvedWorkspaceDependencies {
    /// Concrete versions for reachable package names with multiple versions.
    /// Reads the tree's cached version index without creating a peer-resolved graph.
    #[must_use]
    pub fn duplicate_versions(&self) -> PreferredVersions {
        self.workspace.duplicate_versions()
    }

    /// Install missing peers, then resolve peer contexts once for the settled tree.
    pub async fn resolve_peers<Chain>(
        self,
        resolver: &Chain,
    ) -> Result<ResolveWorkspaceResult, ResolveImporterError>
    where
        Chain: Resolver + ?Sized,
    {
        self.install_missing_peers(resolver).await?.resolve_peers()
    }

    /// Install missing peers without resolving peer contexts, so the caller can
    /// inspect the versions the installed peers bring in.
    pub async fn install_missing_peers<Chain>(
        mut self,
        resolver: &Chain,
    ) -> Result<WorkspaceDependenciesWithPeers, ResolveImporterError>
    where
        Chain: Resolver + ?Sized,
    {
        share_root_deps(&mut self.initialized.states)?;
        run_hoist_rounds(
            resolver,
            &mut self.initialized.states,
            &self.workspace,
            self.settings.max_snapshots,
            &self.settings.cancel,
        )
        .await?;
        Ok(WorkspaceDependenciesWithPeers(self))
    }
}

/// A dependency tree with its missing peers installed, before peer-context resolution.
pub struct WorkspaceDependenciesWithPeers(ResolvedWorkspaceDependencies);

impl WorkspaceDependenciesWithPeers {
    /// [`ResolvedWorkspaceDependencies::duplicate_versions`], including the
    /// dependencies of installed peers.
    #[must_use]
    pub fn duplicate_versions(&self) -> PreferredVersions {
        self.0.duplicate_versions()
    }

    /// Resolve peer contexts once for the settled tree.
    pub fn resolve_peers(self) -> Result<ResolveWorkspaceResult, ResolveImporterError> {
        let ResolvedWorkspaceDependencies {
            workspace,
            settings,
            initialized,
            time,
        } = self.0;
        finish(&settings, workspace, initialized, time)
    }
}

/// Resolve regular dependencies without installing missing peers or constructing peer contexts.
/// Call [`ResolvedWorkspaceDependencies::resolve_peers`] after version convergence has settled.
pub async fn resolve_workspace_dependencies<'a, Chain, BuildImporterOptions>(
    resolver: &Chain,
    importers: &[WorkspaceImporter<'a>],
    dependency_groups: &[DependencyGroup],
    opts: WorkspaceResolveOptions,
    per_importer_options: BuildImporterOptions,
) -> Result<ResolvedWorkspaceDependencies, ResolveImporterError>
where
    Chain: Resolver + ?Sized,
    BuildImporterOptions: FnMut(&WorkspaceImporter<'a>) -> ResolveImporterOptions,
{
    let (mut workspace, settings) = opts.split();
    let mut sorted = sorted_importers(importers, per_importer_options, &settings);
    if settings.peers.auto_install_peers {
        release_stale_peer_pins(&mut workspace, &mut sorted);
    }
    let cutoff = time_cutoff(resolver, &sorted, dependency_groups, &settings).await;
    let initialized =
        init_importers(resolver, sorted, dependency_groups, &cutoff, &settings, &workspace).await?;
    Ok(ResolvedWorkspaceDependencies { workspace, settings, initialized, time: cutoff.time })
}
