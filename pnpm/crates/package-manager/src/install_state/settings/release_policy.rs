use super::{
    SettingsComparison,
    equivalence::{
        pruned_allow_builds_match,
        pruned_allow_skills_match,
    },
};
use crate::catalog_cleanup::PruneVersions;
use pnpm_config::version_policy::{
    ResolvedPackageVersions,
    drop_unresolved_package_version_specs,
    prune_project_version_specs,
};

pub(super) fn registry_time_settings(
    config: &pnpm_config::Config,
) -> Option<std::collections::BTreeMap<String, bool>> {
    let settings = config.registry_options_by_url
        .iter()
        .filter_map(|(url, options)| {
            let action = options.missing_time?;
            Some((url.clone(), action == pnpm_lockfile::AgePolicyAction::Warn))
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    (!settings.is_empty() || !config.minimum_release_age_ignore_missing_time).then_some(settings)
}

impl SettingsComparison<'_> {
    /// Whether the recorded `allowBuilds` differ from the live ones only
    /// by entries a `permissions.unused: prune` pass provably dropped,
    /// the `allowBuilds` counterpart of [`Self::excludes_match`].
    pub(super) fn pruned_allow_builds_match(&self) -> bool {
        if !self.config.prunes_unused_permissions() || !self.config.lockfile {
            return false;
        }
        self.prune_versions
            .as_ref()
            .is_some_and(|versions| {
                pruned_allow_builds_match(
                    self.recorded.allow_builds.as_ref(),
                    self.live.allow_builds.as_ref(),
                    &versions.including_workspace,
                )
            })
    }

    /// [`Self::pruned_allow_builds_match`] for the recorded `allowSkills`:
    /// the same pass drops the `permissions.<pkg>.skills` decisions of
    /// the packages it proves unused.
    pub(super) fn pruned_allow_skills_match(&self) -> bool {
        if !self.config.prunes_unused_permissions() || !self.config.lockfile {
            return false;
        }
        self.prune_versions
            .as_ref()
            .is_some_and(|versions| {
                pruned_allow_skills_match(
                    self.recorded.allow_skills.as_ref(),
                    self.live.allow_skills.as_ref(),
                    &versions.including_workspace,
                )
            })
    }

    fn excludes_match(
        &self,
        recorded: Option<&[String]>,
        live: Option<&[String]>,
        prune: bool,
        select: fn(&PruneVersions) -> &ResolvedPackageVersions,
    ) -> bool {
        if recorded == live {
            return true;
        }
        let Some(recorded) = recorded else { return false };
        if !prune || !self.config.lockfile || recorded.is_empty() {
            return false;
        }
        self.prune_versions
            .as_ref()
            .is_some_and(|versions| {
                let versions = select(versions);
                let pruned = if self.config.shares_one_lockfile() {
                    drop_unresolved_package_version_specs(recorded, versions)
                } else {
                    prune_project_version_specs(recorded, live.unwrap_or_default(), versions)
                };
                pruned.as_slice() == live.unwrap_or_default()
            })
    }
    pub(super) fn minimum_release_age_drift(&self) -> Option<&'static str> {
        let recorded = self.recorded;
        let live = self.live;
        return_drift_if!(
            self,
            "minimumReleaseAge",
            recorded.minimum_release_age != live.minimum_release_age,
        );
        let excludes_changed = !self.excludes_match(
            recorded.minimum_release_age_exclude.as_deref(),
            live.minimum_release_age_exclude.as_deref(),
            self.config.minimum_release_age_exclude_prune,
            |versions| &versions.including_workspace,
        );
        return_drift_if!(self, "minimumReleaseAgeExclude", excludes_changed);
        return_drift_if!(
            self,
            "minimumReleaseAgeIgnoreMissingTime",
            recorded.minimum_release_age_ignore_missing_time
                != live.minimum_release_age_ignore_missing_time,
        );
        return_drift_if!(
            self,
            "registryIgnoreMissingTime",
            recorded.registry_ignore_missing_time != live.registry_ignore_missing_time
        );
        return_drift_if!(
            self,
            "minimumReleaseAgeStrict",
            recorded.minimum_release_age_strict != live.minimum_release_age_strict,
        );
        None
    }
    pub(super) fn trust_policy_drift(&self) -> Option<&'static str> {
        let recorded = self.recorded;
        let live = self.live;
        return_drift_if!(self, "trustPolicy", recorded.trust_policy != live.trust_policy);
        let excludes_changed = !self.excludes_match(
            recorded.trust_policy_exclude.as_deref(),
            live.trust_policy_exclude.as_deref(),
            self.config.prunes_unused_trust_exclusions(),
            PruneVersions::trust,
        );
        return_drift_if!(self, "trustPolicyExclude", excludes_changed);
        return_drift_if!(
            self,
            "trustPolicyIgnoreAfter",
            recorded.trust_policy_ignore_after != live.trust_policy_ignore_after,
        );
        None
    }
}
