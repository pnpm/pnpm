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
    ProjectSnapshot,
};
use pnpm_resolving_resolver_base::parse_strict_semver_range;
use std::collections::BTreeMap;

impl SeededImporter {
    pub(super) async fn upgrade_direct_peers<Chain: Resolver + ?Sized>(
        &self,
        resolver: &Chain,
        direct: &mut [DirectDep],
    ) -> Result<(), ResolveImporterError> {
        let Some(lockfile) = self.ctx.workspace().wanted_lockfile() else { return Ok(()) };
        let Some(prior) = lockfile.importers.get(&self.importer_id) else { return Ok(()) };
        if self.retained.len() == self.seeds.initial_wanted.len()
            && self.settings.peers.explicitly_requested_direct_dependencies.is_empty()
        {
            return Ok(());
        }
        let candidates = self.newly_unmet_peers(lockfile, prior, direct);
        if candidates.is_empty() {
            return Ok(());
        }
        let parents = ParentPkgAliases::root(self.seeds.parent_pkg_aliases.clone());
        for (alias, locked) in candidates {
            let Some(index) = direct
                .iter()
                .position(|dep| dep.alias == alias)
            else {
                continue;
            };
            let wanted = self.seeds.initial_wanted
                .iter()
                .find(|spec| spec.alias == alias)
                .expect("every direct dependency has an importer specifier");

            let Some(constraint) = upgrade_range(
                self.ctx.workspace(),
                direct,
                &direct[index],
                &wanted.bare_specifier,
                &locked,
            ) else {
                continue;
            };
            let spec = DependencySpec { bare_specifier: constraint, ..wanted.clone() };
            if let Some(upgrade) =
                self.resolve_direct_upgrade(resolver, spec, &locked, &parents).await?
            {
                direct[index] = upgrade;
            }
        }
        Ok(())
    }

    async fn resolve_direct_upgrade<Chain: Resolver + ?Sized>(
        &self,
        resolver: &Chain,
        spec: DependencySpec,
        locked: &Version,
        parents: &std::sync::Arc<ParentPkgAliases>,
    ) -> Result<Option<DirectDep>, ResolveImporterError> {
        let candidate = resolve_direct_dependency_detached(
            &self.ctx,
            resolver,
            spec.clone(),
            &self.importer_id,
            parents,
        )
        .await?;
        let Some(candidate) = candidate else { return Ok(None) };
        let Some(key) = &candidate.package.name_ver else { return Ok(None) };
        if candidate.policy_violation.is_some()
            || key.name.to_string() != spec.alias
            || !parse_strict_semver_range(&spec.bare_specifier)
                .is_some_and(|range| range.satisfies(&key.suffix))
            || key.suffix <= *locked
        {
            return Ok(None);
        }
        let mut replacement = walk_direct_dependencies(
            &self.ctx,
            resolver,
            vec![spec],
            Some(&self.importer_id),
            parents,
        )
        .await?;
        Ok(replacement.pop())
    }

    fn newly_unmet_peers(
        &self,
        lockfile: &Lockfile,
        prior: &ProjectSnapshot,
        direct: &[DirectDep],
    ) -> BTreeMap<String, Version> {
        let mut candidates = BTreeMap::new();
        for consumer in direct {
            let Ok(alias) = consumer.alias.parse() else { continue };
            if self.retained.contains(&alias)
                && !self.settings.peers.explicitly_requested_direct_dependencies.contains(
                    &consumer.alias,
                )
            {
                continue;
            }
            let Some(previous) = locked_consumer_metadata(lockfile, prior, &alias) else {
                continue;
            };
            self.ctx
                .workspace()
                .inspect_package(&consumer.id, |package| {
                    candidates.extend(
                        package.peer_set
                            .taken()
                            .iter()
                            .filter_map(|(peer, requirement)| {
                                let version = self.newly_excluded_pin(
                                    prior,
                                    peer,
                                    &requirement.version,
                                    previous,
                                )?;
                                Some((peer.clone(), version.clone()))
                            }),
                    );
                });
        }
        candidates
    }

    fn newly_excluded_pin<'lock>(
        &self,
        prior: &'lock ProjectSnapshot,
        peer: &str,
        required: &str,
        previous: &pnpm_lockfile::PackageMetadata,
    ) -> Option<&'lock Version> {
        let name = peer.parse().ok()?;
        if !self.retained.contains(&name) {
            return None;
        }
        let locked = importer_dep(prior, &name)?.version.ver_peer()?.registry_version()?;
        if parse_strict_semver_range(required)?.satisfies(locked) {
            return None;
        }
        let previous_range = previous.peer_dependencies
            .as_ref()
            .and_then(|peers| peers.get(peer));
        previous_range
            .is_none_or(|old| {
                parse_strict_semver_range(old).is_some_and(|range| range.satisfies(locked))
            })
            .then_some(locked)
    }
}

fn locked_consumer_metadata<'lock>(
    lockfile: &'lock Lockfile,
    prior: &ProjectSnapshot,
    alias: &pnpm_lockfile::PkgName,
) -> Option<&'lock pnpm_lockfile::PackageMetadata> {
    let key = importer_dep(prior, alias)?.version.resolved_key(alias)?;
    lockfile.packages
        .as_ref()?
        .get(&key.without_peer())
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
        .collect();
    ranges.extend([declared, floor.as_str()]);
    intersect_ranges(&ranges)
}
