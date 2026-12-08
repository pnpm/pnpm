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
        mut self,
        resolver: &Chain,
    ) -> Result<ResolveWorkspaceResult, ResolveImporterError>
    where
        Chain: Resolver + ?Sized,
    {
        share_root_deps(&mut self.initialized.states)?;
        let hoist_start = std::time::Instant::now();
        run_hoist_rounds(
            resolver,
            &mut self.initialized.states,
            &self.workspace,
            self.settings.max_snapshots,
            &self.settings.cancel,
        )
        .await?;
        tracing::info!(target: "pnpm::install::phase", phase = "resolve.hoist_rounds", elapsed_ms = hoist_start.elapsed().as_millis() as u64, "phase complete");
        let finish_start = std::time::Instant::now();
        let result = finish(&self.settings, self.workspace, self.initialized, self.time);
        tracing::info!(target: "pnpm::install::phase", phase = "resolve.finish", elapsed_ms = finish_start.elapsed().as_millis() as u64, "phase complete");
        result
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
    let init_start = std::time::Instant::now();
    let initialized =
        init_importers(resolver, sorted, dependency_groups, &cutoff, &settings, &workspace).await?;
    tracing::info!(target: "pnpm::install::phase", phase = "resolve.init_importers", elapsed_ms = init_start.elapsed().as_millis() as u64, "phase complete");
    Ok(ResolvedWorkspaceDependencies { workspace, settings, initialized, time: cutoff.time })
}
