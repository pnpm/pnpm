use super::{
    ImporterHoistState,
    OptionalPeerCandidates,
    RequiredRound,
    ResolveImporterError,
    missing_peers::partition_missing_peers,
};
use crate::{
    DirectDep,
    parent_pkg_aliases::ParentPkgAliases,
    peer_provider::{
        HoistPeersOptions,
        MissingPeerInfo,
        WorkspaceRootDep,
        hoist_peers,
        optional_peer_specifier,
    },
    resolve_dependency_tree::{
        DependencySpec,
        extend_tree_with_hoisted_peers,
    },
    resolve_peers::{
        HoistMissingScope,
        PeerDiscoveryResult,
        PeerHoistDiscovery,
        apply_hoist_missing_scope,
        index_missing_names,
    },
};
use pnpm_resolving_resolver_base::{
    PreferredVersions,
    Resolver,
};
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::{
    collections::BTreeMap,
    sync::Arc,
};

impl ImporterHoistState {
    /// Resolve the importer's missing *required* peers to a fixpoint,
    /// rebuilding the missing-*optional* buckets the round's
    /// [`Self::hoist_optional_round`] consumes. No-op when nothing may
    /// be hoisted (see [`super::hoist_state::ImporterHoistPolicy::should_hoist_peers`]); the final
    /// peer pass still reports every unmet peer as a warning.
    pub(crate) async fn run_required_round<Chain>(
        &mut self,
        resolver: &Chain,
        peer_discovery: &mut PeerHoistDiscovery,
    ) -> Result<(), ResolveImporterError>
    where
        Chain: Resolver + ?Sized,
    {
        if !self.policy.should_hoist_peers() {
            return Ok(());
        }
        if self.progress.discovery_converged
            && self.ctx.workspace().tree.children_rewrites()
                == self.progress.converged_children_rewrites
        {
            // See [`Self::discovery_converged`]: re-discovering an
            // unchanged importer reproduces the state its last round
            // converged to. Skipping keeps `all_missing_optional_peers`
            // intact for the next optional round.
            return Ok(());
        }
        self.begin_required_round();
        self.complete_required_round(resolver, peer_discovery).await
    }

    pub(crate) fn prepare_initial_required_round(
        &mut self,
        peer_discovery: &mut PeerHoistDiscovery,
    ) -> Option<RequiredRound> {
        if !self.policy.should_hoist_peers() {
            return None;
        }
        self.begin_required_round();
        Some(self.resolve_required_round(None, peer_discovery))
    }

    /// The caller snapshots the two context maps once per barrier and
    /// shares them across every importer's scope.
    pub(crate) fn apply_owner_missing_scope(
        &self,
        round: &mut RequiredRound,
        first_importer_by_pkg: &Arc<HashMap<String, String>>,
        first_walk_missing_by_pkg: &Arc<HashMap<String, HashSet<String>>>,
    ) {
        apply_hoist_missing_scope(
            &mut round.discovery,
            &HoistMissingScope {
                importer_id: self.importer_id.clone(),
                first_importer_by_pkg: Arc::clone(first_importer_by_pkg),
                first_walk_missing_by_pkg: Arc::clone(first_walk_missing_by_pkg),
            },
        );
    }

    pub(crate) async fn complete_initial_required_round<Chain>(
        &mut self,
        resolver: &Chain,
        round: RequiredRound,
        peer_discovery: &mut PeerHoistDiscovery,
    ) -> Result<(), ResolveImporterError>
    where
        Chain: Resolver + ?Sized,
    {
        let round = if self.ctx.workspace().tree.children_rewrites()
            == self.progress.walked_children_rewrites
        {
            round
        } else {
            self.next_required_round(peer_discovery)
        };
        peer_discovery.check_snapshot_limit()?;
        if !self.apply_required_round(resolver, round).await? {
            return Ok(());
        }
        self.complete_required_round(resolver, peer_discovery).await
    }

    pub(super) fn begin_required_round(&mut self) {
        // The hoist input must not see missing peers declared inside a
        // subtree owned by another importer's shared children context,
        // the owner walk's children report is reused there, so those
        // peers never reach a non-owner importer's hoist. The final peer
        // pass keeps the unscoped options so warnings stay complete.
        self.dependencies.all_missing_optional_peers.clear();
    }

    pub(super) fn resolve_required_round(
        &mut self,
        hoist_missing_scope: Option<Arc<HoistMissingScope>>,
        peer_discovery: &mut PeerHoistDiscovery,
    ) -> RequiredRound {
        let children_rewrites = self.ctx.workspace().tree.children_rewrites();
        let walk_was_full = self.progress.walked_direct_len == 0
            || children_rewrites != self.progress.walked_children_rewrites;
        let walk_from = if walk_was_full { 0 } else { self.progress.walked_direct_len };
        let discovery = {
            let mut opts = self.peers_opts();
            opts.scope.hoist_missing_scope = hoist_missing_scope;
            peer_discovery.discover(
                self.ctx.workspace(),
                &self.dependencies.direct,
                &self.dependencies.direct[walk_from..],
                opts,
            )
        };
        self.progress.walked_direct_len = self.dependencies.direct.len();
        self.progress.walked_children_rewrites = children_rewrites;
        let provider_pkg_ids = self.ctx
            .workspace()
            .tree
            .provider_pkg_ids(discovery.resolved_peer_providers_by_alias.values());
        self.ctx
            .workspace()
            .children
            .record_first_walk_missing(
                &self.importer_id,
                &index_missing_names(&discovery.missing_summaries),
            );
        RequiredRound { provider_pkg_ids, discovery, walk_was_full }
    }

    pub(super) async fn complete_required_round<Chain>(
        &mut self,
        resolver: &Chain,
        peer_discovery: &mut PeerHoistDiscovery,
    ) -> Result<(), ResolveImporterError>
    where
        Chain: Resolver + ?Sized,
    {
        loop {
            let round = self.next_required_round(peer_discovery);
            peer_discovery.check_snapshot_limit()?;
            if !self.apply_required_round(resolver, round).await? {
                return Ok(());
            }
        }
    }

    /// Merge `round`'s findings and hoist its missing required peers.
    /// `false` once discovery converged or nothing more could be hoisted.
    async fn apply_required_round<Chain>(
        &mut self,
        resolver: &Chain,
        round: RequiredRound,
    ) -> Result<bool, ResolveImporterError>
    where
        Chain: Resolver + ?Sized,
    {
        self.merge_missing_issues(&round.discovery, round.walk_was_full);
        let (missing_required, fresh_optional) = partition_missing_peers(
            &self.progress.merged_missing,
            &self.dependencies.parent_pkg_aliases,
            self.policy.peers.auto_install_peers_from_highest_match,
        );
        self.append_resolved_peer_providers(
            &round.discovery.resolved_peer_providers_by_alias,
            &round.provider_pkg_ids,
            &missing_required,
        );
        self.merge_fresh_optional_peers(fresh_optional);

        if missing_required.is_empty() {
            self.progress.discovery_converged = true;
            self.progress.converged_children_rewrites =
                self.ctx.workspace().tree.children_rewrites();
            return Ok(false);
        }
        self.hoist_missing_required(resolver, &missing_required).await
    }

    /// Hoist the missing required peers to the importer level and resolve
    /// them as direct deps. `false` when nothing could be hoisted.
    ///
    /// Both hoists bias toward the run-resolved preferred versions: the
    /// seed buckets for the missing names merged with every version
    /// resolved into the settled tree so far.
    pub(super) async fn hoist_missing_required<Chain>(
        &mut self,
        resolver: &Chain,
        missing_required: &BTreeMap<String, MissingPeerInfo>,
    ) -> Result<bool, ResolveImporterError>
    where
        Chain: Resolver + ?Sized,
    {
        let hoisted = self.pick_validated_hoisted_peers(missing_required)?;
        if hoisted.is_empty() {
            return Ok(false);
        }

        for name in hoisted.keys() {
            self.dependencies.parent_pkg_aliases.insert(name.clone());
            self.dependencies.all_missing_optional_peers.remove(name);
        }

        let new_wanted: Vec<DependencySpec> = hoisted
            .into_iter()
            .map(|(alias, bare_specifier)| hoisted_dependency(alias, bare_specifier))
            .collect();
        let new_direct = extend_tree_with_hoisted_peers(
            &self.ctx,
            resolver,
            new_wanted,
            &ParentPkgAliases::root(self.dependencies.parent_pkg_aliases.clone()),
        )
        .await?;
        self.dependencies.direct.extend(new_direct);
        Ok(true)
    }

    fn pick_validated_hoisted_peers(
        &self,
        missing_required: &BTreeMap<String, MissingPeerInfo>,
    ) -> Result<BTreeMap<String, String>, ResolveImporterError> {
        let missing_as_pairs: Vec<(String, MissingPeerInfo)> = missing_required
            .iter()
            .map(|(n, info)| (n.clone(), info.clone()))
            .collect();
        let names = || missing_as_pairs.iter().map(|(name, _)| name.as_str());
        let resolved_versions = self.ctx.run_resolved_versions(names());
        let hoist_preferred = self.required_peer_preferred_versions(names());
        let hoist_opts = self.hoist_peers_options(&hoist_preferred, &resolved_versions);
        let hoisted = hoist_peers(&hoist_opts, &missing_as_pairs);
        let reachability = crate::resolve_dependency_tree::HoistedPeerReachability::new(
            &self.ctx,
            &self.dependencies.direct,
        );
        for (alias, specifier) in &hoisted {
            crate::resolve_dependency_tree::validate_hoisted_peer_spec(
                &reachability,
                &hoist_opts,
                (&missing_as_pairs, alias, specifier),
            )?;
        }
        Ok(hoisted)
    }

    pub(super) fn hoist_peers_options<'a>(
        &'a self,
        all_preferred_versions: &'a PreferredVersions,
        resolved_versions: &'a HashMap<String, HashSet<String>>,
    ) -> HoistPeersOptions<'a> {
        HoistPeersOptions {
            auto_install_peers: self.policy.peers.auto_install_peers,
            all_preferred_versions,
            workspace_root_deps: self.hoist_root_deps(),
            override_bare_specifier: self.selection.override_bare_specifier.as_deref(),
            project_dir: &self.project_dir,
            resolved_versions,
            locked_versions: self.selection.locked_versions.versions(self.ctx.workspace()),
        }
    }

    /// The workspace root's own dependencies, when peers resolve from there.
    /// They bound what a hoist may install.
    pub(super) fn hoist_root_deps(&self) -> &[WorkspaceRootDep] {
        if self.policy.peers.resolve_peers_from_workspace_root {
            &self.dependencies.workspace_root_deps
        } else {
            &[]
        }
    }

    pub(super) fn next_required_round(
        &mut self,
        peer_discovery: &mut PeerHoistDiscovery,
    ) -> RequiredRound {
        self.resolve_required_round(
            Some(Arc::new(HoistMissingScope {
                importer_id: self.importer_id.clone(),
                first_importer_by_pkg: self.ctx.workspace().first_importer_by_pkg(),
                first_walk_missing_by_pkg: self.ctx
                    .workspace()
                    .children
                    .first_walk_missing_by_pkg(),
            })),
            peer_discovery,
        )
    }

    /// A full walk reports every missing peer again, so its issues replace the
    /// accumulated ones instead of adding to them.
    pub(super) fn merge_missing_issues(
        &mut self,
        discovery: &PeerDiscoveryResult,
        walk_was_full: bool,
    ) {
        if walk_was_full {
            self.progress.merged_missing.clear();
        }
        for (peer_name, issues) in &discovery.peer_dependency_issues.missing {
            self.progress.merged_missing
                .entry(peer_name.clone())
                .or_default()
                .extend(issues.iter().cloned());
        }
    }

    pub(super) fn merge_fresh_optional_peers(
        &mut self,
        fresh_optional: BTreeMap<String, Vec<String>>,
    ) {
        for (name, ranges) in fresh_optional {
            if self.dependencies.parent_pkg_aliases.contains(&name) {
                continue;
            }
            let bucket = self.dependencies.all_missing_optional_peers.entry(name).or_default();
            for range in ranges {
                if !bucket
                    .iter()
                    .any(|existing| existing == &range)
                {
                    bucket.push(range);
                }
            }
        }
    }

    pub(super) fn append_resolved_peer_providers(
        &mut self,
        providers: &BTreeMap<String, crate::NodeId>,
        provider_pkg_ids: &HashMap<crate::NodeId, Arc<str>>,
        missing_required: &BTreeMap<String, MissingPeerInfo>,
    ) {
        if !self.policy.peers.auto_install_peers {
            return;
        }
        for (alias, node_id) in providers {
            if self.dependencies.parent_pkg_aliases.contains(alias)
                || missing_required.contains_key(alias)
            {
                continue;
            }
            let Some(pkg_id) = provider_pkg_ids.get(node_id) else {
                continue;
            };
            self.dependencies.direct.push(DirectDep {
                alias: alias.clone(),
                node_id: node_id.clone(),
                id: Arc::clone(pkg_id),
            });
            self.dependencies.hoisted_peer_provider_node_ids.insert(node_id.clone());
            self.dependencies.parent_pkg_aliases.insert(alias.clone());
            self.dependencies.all_missing_optional_peers.remove(alias);
        }
    }
    /// Hoist this round's missing optional peers; `true` when any were
    /// installed (the workspace runs another round). No-op when nothing
    /// may be hoisted (see [`super::hoist_state::ImporterHoistPolicy::should_hoist_peers`]).
    pub(crate) async fn hoist_optional_round<Chain>(
        &mut self,
        resolver: &Chain,
        candidates: OptionalPeerCandidates,
    ) -> Result<bool, ResolveImporterError>
    where
        Chain: Resolver + ?Sized,
    {
        if !self.policy.should_hoist_peers()
            || self.dependencies.all_missing_optional_peers.is_empty()
        {
            return Ok(false);
        }
        let hoistable = self.hoistable_optional_peers(resolver, candidates).await?;
        let hoisted_optional = hoistable.versions;
        let rejected = &mut self.dependencies.rejected_optional_peers;
        rejected.retain(|name| !hoisted_optional.contains_key(name));
        rejected.extend(hoistable.rejected);
        if hoisted_optional.is_empty() {
            return Ok(false);
        }
        for name in hoisted_optional.keys() {
            self.dependencies.parent_pkg_aliases.insert(name.clone());
        }
        let new_wanted: Vec<DependencySpec> = hoisted_optional
            .into_iter()
            .map(|(alias, version)| {
                let bare_specifier = optional_peer_specifier(
                    &alias,
                    version,
                    self.hoist_root_deps(),
                    &self.dependencies.workspace_root_dep_versions,
                );
                hoisted_dependency(alias, bare_specifier)
            })
            .collect();
        let new_direct = extend_tree_with_hoisted_peers(
            &self.ctx,
            resolver,
            new_wanted,
            &ParentPkgAliases::root(self.dependencies.parent_pkg_aliases.clone()),
        )
        .await?;
        self.dependencies.direct.extend(new_direct);
        // The direct set changed; the next required round must
        // re-discover so the hoisted names leave the missing buckets.
        self.progress.discovery_converged = false;
        Ok(true)
    }
}

/// A hoisted peer as a direct dependency of the importer, left
/// non-optional even when the peer it satisfies was declared optional.
pub(super) fn hoisted_dependency(alias: String, bare_specifier: String) -> DependencySpec {
    DependencySpec { alias, bare_specifier, optional: false, injected: false }
}
