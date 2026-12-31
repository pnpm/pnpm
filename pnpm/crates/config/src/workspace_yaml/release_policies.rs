use super::{
    init_section::insert_section_nulls,
    overlay_some,
    settings::WorkspaceSettings,
};
use crate::TrustPolicy;
use pnpm_lockfile::AgePolicyAction;
use pnpm_workspace::{
    FETCH_FIELD_ALIASES,
    map_settings::{
        CatalogCleanup,
        UnusedEntryPolicy,
    },
};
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

#[derive(Debug, Clone, PartialEq, Serialize, derive_more::From)]
#[serde(untagged)]
pub enum TrustPolicySetting {
    Mode(TrustPolicy),
    Section(TrustSettings),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrustSettings {
    mode: Option<TrustPolicy>,
    ignore_after: Option<PolicyMinutes>,
    exclude: Option<Vec<String>>,
    unused: Option<UnusedEntryPolicy>,
}

impl<'de> Deserialize<'de> for TrustPolicySetting {
    fn deserialize<Source: serde::Deserializer<'de>>(
        deserializer: Source,
    ) -> Result<Self, Source::Error> {
        struct SettingVisitor;
        impl<'de> serde::de::Visitor<'de> for SettingVisitor {
            type Value = TrustPolicySetting;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("off, no-downgrade or a trustPolicy mapping")
            }

            fn visit_str<Error: serde::de::Error>(self, value: &str) -> Result<Self::Value, Error> {
                TrustPolicy::deserialize(serde::de::value::StrDeserializer::new(value))
                    .map(TrustPolicySetting::Mode)
            }

            fn visit_bool<Error: serde::de::Error>(
                self,
                value: bool,
            ) -> Result<Self::Value, Error> {
                // YAML 1.1 reads an unquoted `off` as false in deserialize_any.
                if value {
                    return Err(Error::invalid_value(serde::de::Unexpected::Bool(value), &self));
                }
                Ok(TrustPolicySetting::Mode(TrustPolicy::Off))
            }

            fn visit_map<Entries: serde::de::MapAccess<'de>>(
                self,
                map: Entries,
            ) -> Result<Self::Value, Entries::Error> {
                TrustSettings::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                    .map(TrustPolicySetting::Section)
            }
        }
        deserializer.deserialize_any(SettingVisitor)
    }
}

/// Keep the boolean spelling in the flat settings passed to hooks.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UnusedEntrySetting {
    Prune(bool),
    Policy(UnusedEntryPolicy),
}

impl From<UnusedEntryPolicy> for UnusedEntrySetting {
    fn from(policy: UnusedEntryPolicy) -> Self {
        match policy {
            UnusedEntryPolicy::Warn => Self::Policy(policy),
            UnusedEntryPolicy::Ignore | UnusedEntryPolicy::Prune => {
                Self::Prune(policy == UnusedEntryPolicy::Prune)
            }
        }
    }
}

impl From<UnusedEntrySetting> for UnusedEntryPolicy {
    fn from(cleanup: UnusedEntrySetting) -> Self {
        match cleanup {
            UnusedEntrySetting::Policy(policy) => policy,
            UnusedEntrySetting::Prune(true) => Self::Prune,
            UnusedEntrySetting::Prune(false) => Self::Ignore,
        }
    }
}

/// A fetch timeout or retry delay: a whole number of milliseconds, or a
/// duration string such as `10s`, `1min`, `500ms` or `1h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "FetchDurationInput")]
pub struct FetchDuration(u64);

#[derive(Deserialize)]
#[serde(untagged)]
enum FetchDurationInput {
    Millis(u64),
    Duration(String),
}

impl TryFrom<FetchDurationInput> for FetchDuration {
    type Error = &'static str;

    fn try_from(input: FetchDurationInput) -> Result<Self, Self::Error> {
        match input {
            FetchDurationInput::Millis(ms) => Ok(Self(ms)),
            FetchDurationInput::Duration(duration) => {
                const INVALID: &str = "expected a number of milliseconds or a duration such as 10s, 1min, 500ms or 1h";
                let (amount, unit) = split_amount(&duration).ok_or(INVALID)?;
                let factor = match unit {
                    "ms" => 1,
                    "s" => 1_000,
                    "m" | "min" => 60_000,
                    "h" => 3_600_000,
                    "d" => 86_400_000,
                    _ => return Err(INVALID),
                };
                amount
                    .checked_mul(factor)
                    .map(Self)
                    .ok_or("duration exceeds the maximum number of milliseconds")
            }
        }
    }
}

/// A download speed: a whole number of KiB/s, or a string such as `50KiB/s` or
/// `1MiB/s`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "FetchSpeedInput")]
pub struct FetchSpeed(u64);

#[derive(Deserialize)]
#[serde(untagged)]
enum FetchSpeedInput {
    KibPerSecond(u64),
    Speed(String),
}

impl TryFrom<FetchSpeedInput> for FetchSpeed {
    type Error = &'static str;

    fn try_from(input: FetchSpeedInput) -> Result<Self, Self::Error> {
        match input {
            FetchSpeedInput::KibPerSecond(speed) => Ok(Self(speed)),
            FetchSpeedInput::Speed(speed) => Self::parse(&speed),
        }
    }
}

impl FetchSpeed {
    pub(super) fn parse(speed: &str) -> Result<Self, &'static str> {
        const INVALID: &str = "expected a number of KiB/s or a speed such as 50KiB/s or 1MiB/s";
        let (amount, unit) = split_amount(speed).ok_or(INVALID)?;
        let factor = match unit {
            "KiB/s" => 1,
            "MiB/s" => 1024,
            _ => return Err(INVALID),
        };
        amount
            .checked_mul(factor)
            .map(Self)
            .ok_or("speed exceeds the maximum number of KiB/s")
    }
}

/// Split `10s` into `10` and `s`.
fn split_amount(text: &str) -> Option<(u64, &str)> {
    let unit_start = text.find(|character: char| !character.is_ascii_digit())?;
    let (amount, unit) = text.split_at(unit_start);
    Some((amount.parse().ok()?, unit))
}

/// The `fetch` section. Each field wins over its flat counterpart in
/// [`FETCH_FIELD_ALIASES`].
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FetchSettings {
    pub retries: Option<FetchRetries>,
    pub timeout: Option<FetchDuration>,
    pub warn: Option<FetchWarnSettings>,
}

/// The thresholds that make a slow request print a warning.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FetchWarnSettings {
    pub slow_request: Option<FetchDuration>,
    pub slow_download: Option<FetchSpeed>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FetchRetries {
    Max(u32),
    Section(FetchRetriesSettings),
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FetchRetriesSettings {
    pub max: Option<u32>,
    pub factor: Option<u32>,
    pub min_delay: Option<FetchDuration>,
    pub max_delay: Option<FetchDuration>,
}

impl From<FetchRetries> for FetchRetriesSettings {
    fn from(retries: FetchRetries) -> Self {
        match retries {
            FetchRetries::Max(max) => Self { max: Some(max), ..Self::default() },
            FetchRetries::Section(section) => section,
        }
    }
}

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

impl crate::Config {
    #[must_use]
    pub fn trust_exclusions_to_check_for_warnings(&self) -> Option<&[String]> {
        self.trust_policy_exclude
            .as_deref()
            .filter(|entries| {
                self.unused_trust_policy_exclusions == UnusedEntryPolicy::Warn
                    && !entries.is_empty()
            })
    }

    #[must_use]
    pub fn prunes_unused_trust_exclusions(&self) -> bool {
        self.unused_trust_policy_exclusions == UnusedEntryPolicy::Prune
    }
}
