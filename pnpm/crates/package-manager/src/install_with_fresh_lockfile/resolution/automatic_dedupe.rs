use super::super::resolve;
use pnpm_config::Config;
use pnpm_lockfile::Lockfile;
use pnpm_lockfile_preferred_versions::add_weight_to_version_selector;
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    Stage,
    StageLog,
};
use pnpm_resolving_deps_resolver::{
    ResolveWorkspaceResult,
    ResolvedWorkspaceDependencies,
    UpdateTargets,
};
use pnpm_resolving_resolver_base::{
    EXISTING_VERSION_SELECTOR_WEIGHT,
    PreferredVersions,
    VersionSelectorEntry,
    VersionSelectorType,
    VersionSelectorWithWeight,
    pinned_by_lockfile,
};
use std::{
    collections::{
        BTreeMap,
        HashMap,
        HashSet,
    },
    sync::Arc,
};

/// Reopen duplicate names while the normal reuse gate handles changed requirements.
/// Newly discovered versions extend these targets in the next resolution round.
pub(super) fn targets(
    config: &Config,
    lockfile: Option<&Lockfile>,
    can_reuse: bool,
) -> UpdateTargets {
    let Some(lockfile) = lockfile.filter(|_| config.auto_dedupe) else {
        return UpdateTargets::default();
    };
    let mut versions = HashMap::<String, HashSet<String>>::new();
    for key in lockfile.packages.iter().flat_map(|packages| packages.keys()) {
        versions
            .entry(key.name.to_string())
            .or_default()
            .insert(key.suffix.to_string());
    }
    versions
        .into_iter()
        .filter(|(_, versions)| !can_reuse || versions.len() > 1)
        .map(|(name, _)| (name, None))
        .collect()
}

fn extend_preference_seeds(
    versions: &PreferredVersions,
    preferred: &mut Arc<PreferredVersions>,
    by_importer: &mut BTreeMap<String, Arc<PreferredVersions>>,
    targets: &mut UpdateTargets,
) -> bool {
    if versions.is_empty() {
        return false;
    }
    let mut groups = HashMap::<_, Vec<&mut Arc<PreferredVersions>>>::new();
    for seed in std::iter::once(preferred).chain(by_importer.values_mut()) {
        groups
            .entry(Arc::as_ptr(seed))
            .or_default()
            .push(seed);
    }
    let mut changed = false;
    for seeds in groups.into_values() {
        let mut updated = Arc::clone(seeds[0]);
        changed |= prefer_versions(&mut updated, versions, targets);
        for seed in seeds {
            *seed = Arc::clone(&updated);
        }
    }
    changed
}

fn prefer_versions(
    preferred: &mut Arc<PreferredVersions>,
    versions: &PreferredVersions,
    targets: &mut UpdateTargets,
) -> bool {
    let mut changed = false;
    for (name, versions) in versions {
        for version in versions.keys() {
            if prefer_candidate(preferred, name, version) {
                targets.insert(name.clone(), None);
                changed = true;
            }
        }
    }
    changed
}

/// Weight `version` as if the lockfile pinned it. A manifest's exact spec keeps
/// its weight on top, so a version a project names outranks one only reused.
fn prefer_candidate(preferred: &mut Arc<PreferredVersions>, name: &str, version: &str) -> bool {
    let weighted = match preferred
        .get(name)
        .and_then(|selectors| selectors.get(version))
    {
        Some(VersionSelectorEntry::Weighted(entry)) if pinned_by_lockfile(entry.weight) => {
            return false;
        }
        Some(existing) => {
            add_weight_to_version_selector(existing, EXISTING_VERSION_SELECTOR_WEIGHT)
        }
        None => VersionSelectorWithWeight {
            selector_type: VersionSelectorType::Version,
            weight: EXISTING_VERSION_SELECTOR_WEIGHT,
        },
    };
    Arc::make_mut(preferred)
        .entry(name.to_string())
        .or_default()
        .insert(version.to_string(), VersionSelectorEntry::Weighted(weighted));
    true
}

/// The preferred versions and reopened names that carry each round's
/// duplicates into the next round.
struct DedupeSeeds {
    preferred: Arc<PreferredVersions>,
    by_importer: BTreeMap<String, Arc<PreferredVersions>>,
    targets: UpdateTargets,
}

impl DedupeSeeds {
    fn prefer(&mut self, duplicates: &PreferredVersions) -> bool {
        extend_preference_seeds(
            duplicates,
            &mut self.preferred,
            &mut self.by_importer,
            &mut self.targets,
        )
    }
}

impl<Reporter: pnpm_reporter::Reporter + 'static> super::ResolutionContext<'_, Reporter> {
    pub(super) async fn resolve_rounds(
        &self,
        importer_manifests: &BTreeMap<String, &pnpm_package_manifest::PackageManifest>,
        lockfile_reuse_seed: Option<Arc<Lockfile>>,
        preferred_versions_seed: Arc<PreferredVersions>,
        preferred_versions_seeds_by_importer: BTreeMap<String, Arc<PreferredVersions>>,
        stale_override_targets: UpdateTargets,
    ) -> Result<ResolveWorkspaceResult, super::super::errors::InstallWithFreshLockfileError> {
        let shared_resolve_options = self.shared_options();
        let auto_dedupe = self.install.drivers.config.auto_dedupe;
        let mut seeds = DedupeSeeds {
            preferred: preferred_versions_seed,
            by_importer: preferred_versions_seeds_by_importer,
            targets: targets(
                self.install.drivers.config,
                self.wanted_lockfile(),
                lockfile_reuse_seed.is_some(),
            ),
        };
        seeds.targets.merge(stale_override_targets);
        let own_manifest_specifiers = self.own_manifest_specifiers(importer_manifests);
        loop {
            let walk = self.workspace_walk(lockfile_reuse_seed.as_ref(), seeds.targets.clone());
            let result = resolve::run_dependency_pass::<Reporter>(resolve::ResolvePassInputs {
                resolver: &*self.setup.chain.resolver,
                importer_manifests,
                dependency_groups: self.install.resolved_groups(),
                walk,
                per_importer: self.importer_inputs(
                    &shared_resolve_options,
                    &seeds.preferred,
                    &seeds.by_importer,
                    own_manifest_specifiers.as_ref(),
                ),
                deprecation_log: self.deprecations.sink(),
            })
            .await?;
            if auto_dedupe && seeds.prefer(&result.duplicate_versions()) {
                continue;
            }
            if let Some(resolved) =
                self.settle_peers(result, auto_dedupe.then_some(&mut seeds)).await?
            {
                return Ok(resolved);
            }
        }
    }

    /// Install missing peers, then resolve peer contexts. Returns `None` when
    /// the dependencies of the installed peers add a duplicate to `seeds`,
    /// which needs another round.
    ///
    /// Bracketed with stage events: it can run for seconds after the last
    /// `resolved` progress event, with nothing else to report.
    async fn settle_peers(
        &self,
        dependencies: ResolvedWorkspaceDependencies,
        seeds: Option<&mut DedupeSeeds>,
    ) -> Result<Option<ResolveWorkspaceResult>, super::super::errors::InstallWithFreshLockfileError>
    {
        self.emit_stage(Stage::PeerResolutionStarted);
        let resolved = dependencies
            .install_missing_peers(&*self.setup.chain.resolver)
            .await
            .and_then(|with_peers| {
                let rerun =
                    seeds.is_some_and(|seeds| seeds.prefer(&with_peers.duplicate_versions()));
                (!rerun).then(|| with_peers.resolve_peers()).transpose()
            });
        self.emit_stage(Stage::PeerResolutionDone);
        resolved.map_err(resolve::resolve_error)
    }

    pub(super) fn emit_stage(&self, stage: Stage) {
        Reporter::emit(&LogEvent::Stage(StageLog {
            level: LogLevel::Debug,
            prefix: self.install.projects.lockfile_dir.display().to_string(),
            stage,
        }));
    }
}

#[cfg(test)]
mod tests;
