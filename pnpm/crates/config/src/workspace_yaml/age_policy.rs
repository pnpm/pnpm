use super::{
    overlay_some,
    settings::WorkspaceSettings,
};
use pnpm_lockfile::AgePolicyAction;
use pnpm_workspace::map_settings::CatalogCleanup;
use serde::{
    Deserialize,
    Serialize,
};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "DurationInput")]
pub struct PolicyMinutes(u64);

#[derive(Deserialize)]
#[serde(untagged)]
enum DurationInput {
    Minutes(u64),
    Duration(String),
}

impl TryFrom<DurationInput> for PolicyMinutes {
    type Error = &'static str;

    fn try_from(input: DurationInput) -> Result<Self, Self::Error> {
        let duration = match input {
            DurationInput::Minutes(minutes) => return Ok(Self(minutes)),
            DurationInput::Duration(duration) => duration,
        };
        const INVALID: &str = "expected whole minutes or a duration such as 30m, 12h, 7d or 2w";
        let (amount, unit) = duration
            .split_at_checked(duration.len().saturating_sub(1))
            .ok_or(INVALID)?;
        let factor = match unit {
            "m" => 1,
            "h" => 60,
            "d" => 1440,
            "w" => 10080,
            _ => return Err(INVALID),
        };
        if !amount.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(INVALID);
        }
        let count = amount.parse::<u64>().map_err(|_| INVALID)?;
        count
            .checked_mul(factor)
            .map(Self)
            .ok_or("duration exceeds the maximum number of minutes")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AgePolicy {
    Minimum(PolicyMinutes),
    Section(AgeSettings),
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgeSettings {
    #[serde(rename = "min")]
    minimum: Option<PolicyMinutes>,
    on_fail: Option<OnFail>,
    exclude: Option<Vec<String>>,
    unused: Option<CatalogCleanup>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum OnFail {
    Both(AgePolicyAction),
    Separate(FailureSettings),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FailureSettings {
    no_mature_version: Option<AgePolicyAction>,
    missing_time: Option<AgePolicyAction>,
}

impl OnFail {
    fn actions(self) -> FailureSettings {
        match self {
            Self::Both(action) => {
                FailureSettings { no_mature_version: Some(action), missing_time: Some(action) }
            }
            Self::Separate(settings) => settings,
        }
    }
}

impl WorkspaceSettings {
    /// Expand the hook's policy before protecting individual command-line settings.
    pub fn expand_age_policy_delta(delta: &mut serde_json::Value) -> serde_json::Result<()> {
        let Some(map) = delta.as_object_mut() else { return Ok(()) };
        let Some(value) = map.remove("agePolicy") else { return Ok(()) };
        if value.is_null() {
            for key in [
                "minimumReleaseAge",
                "minimumReleaseAgeStrict",
                "minimumReleaseAgeIgnoreMissingTime",
                "minimumReleaseAgeExclude",
                "minimumReleaseAgeExcludePrune",
            ] {
                map.insert(key.to_owned(), serde_json::Value::Null);
            }
        } else {
            let mut settings =
                Self { age_policy: Some(serde_json::from_value(value)?), ..Self::default() };
            settings.flatten_age_policy();
            crate::insert_set_fields(map, &settings);
        }
        Ok(())
    }

    pub(crate) fn flatten_age_policy(&mut self) {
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
