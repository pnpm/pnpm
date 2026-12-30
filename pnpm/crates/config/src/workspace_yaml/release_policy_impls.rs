use super::{
    init_section::insert_section_nulls,
    overlay_some,
    release_policies::{
        AgePolicy,
        AgeSettings,
        FetchRetriesSettings,
        OnFail,
        TrustPolicySetting,
    },
    settings::WorkspaceSettings,
};
use crate::TrustPolicy;
use pnpm_lockfile::AgePolicyAction;
use pnpm_workspace::{
    FETCH_FIELD_ALIASES,
    map_settings::CatalogCleanup,
};

impl WorkspaceSettings {
    pub(crate) fn trust_policy_mode(&self) -> Option<TrustPolicy> {
        match self.trust_policy.as_ref()? {
            TrustPolicySetting::Mode(mode) => Some(*mode),
            TrustPolicySetting::Section(section) => section.mode,
        }
    }

    /// Expand the hook's policy before protecting individual command-line settings.
    pub fn expand_release_policy_delta(delta: &mut serde_json::Value) -> serde_json::Result<()> {
        let Some(map) = delta.as_object_mut() else { return Ok(()) };
        Self::expand_trust_policy_delta(map)?;
        if let Some(value) = map.remove("agePolicy") {
            if value.is_null() {
                for key in [
                    "minimumReleaseAge",
                    "minimumReleaseAgeStrict",
                    "minimumReleaseAgeIgnoreMissingTime",
                    "minimumReleaseAgeExclude",
                    "minimumReleaseAgeExcludePrune",
                ] {
                    map.entry(key).or_insert(serde_json::Value::Null);
                }
            } else {
                let mut settings =
                    Self { age_policy: Some(serde_json::from_value(value)?), ..Self::default() };
                settings.flatten_age_policy();
                crate::insert_set_fields(map, &settings);
            }
        }
        Self::expand_fetch_policy_delta(map)?;
        Self::expand_virtual_store_delta(map)?;
        Ok(())
    }

    fn expand_fetch_policy_delta(
        map: &mut serde_json::Map<String, serde_json::Value>,
    ) -> serde_json::Result<()> {
        let Some(value) = map.remove("fetch") else { return Ok(()) };
        insert_section_nulls(map, &value, &FETCH_FIELD_ALIASES);
        let mut settings = Self { fetch: serde_json::from_value(value)?, ..Self::default() };
        settings.flatten_fetch();
        crate::insert_set_fields(map, &settings);
        Ok(())
    }

    fn expand_trust_policy_delta(
        map: &mut serde_json::Map<String, serde_json::Value>,
    ) -> serde_json::Result<()> {
        if map.get("trustPolicy").is_some_and(serde_json::Value::is_object)
            && let Some(value) = map.remove("trustPolicy")
        {
            for (field, alias) in [
                ("mode", "trustPolicy"),
                ("ignoreAfter", "trustPolicyIgnoreAfter"),
                ("exclude", "trustPolicyExclude"),
                ("unused", "trustPolicyExcludePrune"),
            ] {
                if value.get(field).is_some_and(serde_json::Value::is_null) {
                    map.insert(alias.to_owned(), serde_json::Value::Null);
                }
            }
            let mut settings =
                Self { trust_policy: Some(serde_json::from_value(value)?), ..Self::default() };
            settings.flatten_trust_policy();
            crate::insert_set_fields(map, &settings);
        }
        Ok(())
    }

    fn flatten_trust_policy(&mut self) {
        if let Some(TrustPolicySetting::Section(section)) = &mut self.trust_policy {
            let mode = section.mode;
            overlay_some(
                &mut self.trust_policy_ignore_after,
                section.ignore_after.map(|duration| duration.0),
            );
            overlay_some(&mut self.trust_policy_exclude, section.exclude.take());
            overlay_some(&mut self.trust_policy_exclude_prune, section.unused.map(Into::into));
            self.trust_policy = mode.map(TrustPolicySetting::Mode);
        }
    }

    pub(crate) fn flatten_release_policies(&mut self) {
        self.flatten_trust_policy();
        self.flatten_age_policy();
        self.flatten_fetch();
        self.flatten_virtual_store();
    }

    fn flatten_fetch(&mut self) {
        let Some(section) = self.fetch.take() else { return };
        let retries = section.retries.map(FetchRetriesSettings::from).unwrap_or_default();
        overlay_some(&mut self.fetch_retries, retries.max);
        overlay_some(&mut self.fetch_retry_factor, retries.factor);
        overlay_some(
            &mut self.fetch_retry_mintimeout,
            retries.min_delay.map(|duration| duration.0),
        );
        overlay_some(
            &mut self.fetch_retry_maxtimeout,
            retries.max_delay.map(|duration| duration.0),
        );
        let warn = section.warn.unwrap_or_default();
        overlay_some(&mut self.fetch_timeout, section.timeout.map(|duration| duration.0));
        overlay_some(&mut self.fetch_warn_timeout_ms, warn.slow_request.map(|duration| duration.0));
        overlay_some(&mut self.fetch_min_speed_ki_bps, warn.slow_download.map(|speed| speed.0));
    }

    fn flatten_age_policy(&mut self) {
        let Some(policy) = self.age_policy.take() else { return };
        let section = match policy {
            AgePolicy::Minimum(minimum) => {
                AgeSettings { minimum: Some(minimum), ..Default::default() }
            }
            AgePolicy::Section(section) => section,
        };
        let failures = section.on_fail.map(OnFail::actions).unwrap_or_default();
        overlay_some(&mut self.minimum_release_age, section.minimum.map(|minutes| minutes.0));
        overlay_some(
            &mut self.minimum_release_age_strict,
            failures.no_mature_version.map(|action| action == AgePolicyAction::Error),
        );
        overlay_some(
            &mut self.minimum_release_age_ignore_missing_time,
            failures.missing_time.map(|action| action == AgePolicyAction::Warn),
        );
        overlay_some(&mut self.minimum_release_age_exclude, section.exclude);
        overlay_some(
            &mut self.minimum_release_age_exclude_prune,
            section.unused.map(|mode| mode == CatalogCleanup::Prune),
        );
    }
}
