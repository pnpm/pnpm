use super::{
    DependencySpec,
    DirectDep,
    ParentPkgAliases,
    ResolveImporterError,
    Resolver,
    SeededImporter,
    intersect_ranges,
    resolve_direct_dependency_detached,
    walk_direct_dependencies,
};
use crate::{
    WorkspaceTreeCtx,
    lockfile_reuse::importer_dep,
};
use node_semver::Version;
use pnpm_lockfile::{
    Lockfile,
    PackageMetadata,
    PkgName,
    PkgNameVerPeer,
    ProjectSnapshot,
};
use pnpm_resolving_resolver_base::parse_strict_semver_range;
use rustc_hash::FxHashSet as HashSet;
use std::{
    collections::BTreeMap,
    sync::Arc,
};

/// The state of one importer's upgrade pass.
struct UpgradePass<'lock> {
    lockfile: &'lock Lockfile,
    prior: &'lock ProjectSnapshot,
    parents: Arc<ParentPkgAliases>,
    wanted: Vec<DependencySpec>,
    /// Aliases already moved above their locked versions. Their new peer
    /// ranges are checked like those of a changed dependency.
    upgraded: HashSet<String>,
}

impl SeededImporter {
    /// Moves a locked direct dependency above its locked version when the
    /// peer range of a changed or upgraded direct dependency newly excludes
    /// it. Each walk of the direct dependencies applies one upgrade, so the
    /// next candidate sees the peer ranges of the previous one. An alias moves
    /// at most once, which bounds the walks by the number of direct
    /// dependencies.
    pub(super) async fn upgrade_direct_peers<Chain: Resolver + ?Sized>(
        &self,
        resolver: &Chain,
        direct: &mut Vec<DirectDep>,
    ) -> Result<(), ResolveImporterError> {
        let Some(lockfile) = self.ctx.workspace().wanted_lockfile() else { return Ok(()) };
        let Some(prior) = lockfile.importers.get(&self.importer_id) else { return Ok(()) };
        if self.retained.len() == self.seeds.initial_wanted.len()
            && self.settings.peers.explicitly_requested_direct_dependencies.is_empty()
        {
            return Ok(());
        }
        let mut pass = UpgradePass {
            lockfile,
            prior,
            parents: ParentPkgAliases::root(self.seeds.parent_pkg_aliases.clone()),
            wanted: self.seeds.initial_wanted.clone(),
            upgraded: HashSet::default(),
        };
        while let Some((index, spec)) = self.next_upgrade(resolver, &pass, direct).await? {
            pass.upgraded.insert(spec.alias.clone());
            pass.wanted[index] = spec;
            *direct = walk_direct_dependencies(
                &self.ctx,
                resolver,
                pass.wanted.clone(),
                Some(&self.importer_id),
                &pass.parents,
            )
            .await?;
        }
        Ok(())
    }

    /// The position in [`UpgradePass::wanted`] and the constrained specifier
    /// of the first provider that resolves above its locked version.
    async fn next_upgrade<Chain: Resolver + ?Sized>(
        &self,
        resolver: &Chain,
        pass: &UpgradePass<'_>,
        direct: &[DirectDep],
    ) -> Result<Option<(usize, DependencySpec)>, ResolveImporterError> {
        for (alias, locked) in self.newly_unmet_peers(pass, direct) {
            let Some((index, spec)) = self.constrained_spec(pass, direct, &alias, &locked) else {
                continue;
            };
            if self.resolves_above(resolver, &spec, &locked, &pass.parents).await? {
                return Ok(Some((index, spec)));
            }
        }
        Ok(None)
    }

    fn constrained_spec(
        &self,
        pass: &UpgradePass<'_>,
        direct: &[DirectDep],
        alias: &str,
        locked: &Version,
    ) -> Option<(usize, DependencySpec)> {
        let index = pass.wanted
            .iter()
            .position(|spec| spec.alias == alias)?;
        let provider = direct
            .iter()
            .find(|dep| dep.alias == alias)?;
        let wanted = &pass.wanted[index];
        let constraint =
            upgrade_range(self.ctx.workspace(), direct, provider, &wanted.bare_specifier, locked)?;
        Some((index, DependencySpec { bare_specifier: constraint, ..wanted.clone() }))
    }

    async fn resolves_above<Chain: Resolver + ?Sized>(
        &self,
        resolver: &Chain,
        spec: &DependencySpec,
        locked: &Version,
        parents: &Arc<ParentPkgAliases>,
    ) -> Result<bool, ResolveImporterError> {
        let candidate = resolve_direct_dependency_detached(
            &self.ctx,
            resolver,
            spec.clone(),
            &self.importer_id,
            parents,
        )
        .await?;
        let Some(candidate) = candidate else { return Ok(false) };
        if candidate.policy_violation.is_some() {
            return Ok(false);
        }
        let Some(key) = &candidate.package.name_ver else { return Ok(false) };
        Ok(key.name.to_string() == spec.alias
            && key.suffix > *locked
            && parse_strict_semver_range(&spec.bare_specifier)
                .is_some_and(|range| range.satisfies(&key.suffix)))
    }

    fn newly_unmet_peers(
        &self,
        pass: &UpgradePass<'_>,
        direct: &[DirectDep],
    ) -> BTreeMap<String, Version> {
        let mut candidates = BTreeMap::new();
        for consumer in direct {
            let Ok(alias) = consumer.alias.parse() else { continue };
            if self.is_changed_consumer(pass, &alias, &consumer.alias) {
                self.collect_unmet_peers_under(pass, consumer, &alias, &mut candidates);
            }
        }
        candidates
    }

    /// Adds the peers of `consumer` and of its descendants that bind to the
    /// importer's provider and newly exclude its locked version.
    fn collect_unmet_peers_under(
        &self,
        pass: &UpgradePass<'_>,
        consumer: &DirectDep,
        alias: &PkgName,
        candidates: &mut BTreeMap<String, Version>,
    ) {
        let workspace = self.ctx.workspace();
        let retained_peers = workspace
            .peers_taken_under(&consumer.id)
            .into_iter()
            .filter(|peer| {
                peer.parse()
                    .is_ok_and(|name| self.retained.contains(&name))
            });
        for peer in retained_peers {
            let takers = workspace.importer_scope_peer_takers([Arc::clone(&consumer.id)], &peer);
            for (id, required) in takers {
                let previous = if id == consumer.id {
                    locked_consumer_metadata(pass, alias)
                } else {
                    locked_package_metadata(pass, workspace, &id)
                };
                if let Some(locked) =
                    self.newly_excluded_pin(pass.prior, &peer, &required, previous)
                {
                    candidates.insert(peer.clone(), locked.clone());
                }
            }
        }
    }

    fn is_changed_consumer(&self, pass: &UpgradePass<'_>, alias: &PkgName, raw: &str) -> bool {
        !self.retained.contains(alias)
            || self.settings.peers.explicitly_requested_direct_dependencies.contains(raw)
            || pass.upgraded.contains(raw)
    }

    /// The locked version of the direct dependency `peer` when `required`
    /// excludes it and the consumer's locked entry, if any, accepted it.
    fn newly_excluded_pin<'lock>(
        &self,
        prior: &'lock ProjectSnapshot,
        peer: &str,
        required: &str,
        previous: Option<&PackageMetadata>,
    ) -> Option<&'lock Version> {
        let name = peer.parse().ok()?;
        if !self.retained.contains(&name) {
            return None;
        }
        let locked = importer_dep(prior, &name)?.version.ver_peer()?.registry_version()?;
        if parse_strict_semver_range(required)?.satisfies(locked) {
            return None;
        }
        let previous_range = previous
            .and_then(|metadata| metadata.peer_dependencies.as_ref())
            .and_then(|peers| peers.get(peer));
        previous_range
            .is_none_or(|old| {
                parse_strict_semver_range(old).is_some_and(|range| range.satisfies(locked))
            })
            .then_some(locked)
    }
}

fn locked_consumer_metadata<'lock>(
    pass: &UpgradePass<'lock>,
    alias: &PkgName,
) -> Option<&'lock PackageMetadata> {
    let key = importer_dep(pass.prior, alias)?.version.resolved_key(alias)?;
    pass.lockfile.packages
        .as_ref()?
        .get(&key.without_peer())
}

/// The lockfile entry of the same name and version as the package `pkg_id`.
fn locked_package_metadata<'lock>(
    pass: &UpgradePass<'lock>,
    workspace: &WorkspaceTreeCtx,
    pkg_id: &str,
) -> Option<&'lock PackageMetadata> {
    let key =
        workspace.inspect_package(pkg_id, |package| package.result().package.name_ver.clone())??;
    let key = PkgNameVerPeer::new(key.name, key.suffix.to_string().parse().ok()?);
    pass.lockfile.packages.as_ref()?.get(&key)
}

fn upgrade_range(
    workspace: &WorkspaceTreeCtx,
    direct: &[DirectDep],
    provider: &DirectDep,
    declared: &str,
    locked: &Version,
) -> Option<String> {
    let is_locked = workspace.inspect_package(&provider.id, |current| {
        current.name().as_ref() == provider.alias
            && current
                .result()
                .package
                .name_ver
                .as_ref()
                .is_some_and(|key| key.suffix == *locked)
    })?;
    if !is_locked || !parse_strict_semver_range(declared)?.satisfies(locked) {
        return None;
    }
    let floor = format!(">{locked}");
    let peer_ranges = workspace.importer_provider_ranges(direct, &provider.alias);
    let mut ranges: Vec<_> = peer_ranges
        .iter()
        .map(String::as_str)
        // An empty peer range accepts any version, but the range intersection rejects it.
        .filter(|range| !range.trim().is_empty())
        .collect();
    ranges.extend([declared, floor.as_str()]);
    intersect_ranges(&ranges)
}
