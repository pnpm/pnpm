use super::{
    overlay_some,
    settings::WorkspaceSettings,
};
use crate::{
    InitType,
    TrustPolicy,
};
use pnpm_lockfile::AgePolicyAction;
use pnpm_workspace::map_settings::{
    CatalogCleanup,
    UnusedEntryPolicy,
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
pub enum TrustCleanup {
    Prune(bool),
    Policy(UnusedEntryPolicy),
}

impl From<UnusedEntryPolicy> for TrustCleanup {
    fn from(policy: UnusedEntryPolicy) -> Self {
        match policy {
            UnusedEntryPolicy::Warn => Self::Policy(policy),
            UnusedEntryPolicy::Ignore | UnusedEntryPolicy::Prune => {
                Self::Prune(policy == UnusedEntryPolicy::Prune)
            }
        }
    }
}

impl From<TrustCleanup> for UnusedEntryPolicy {
    fn from(cleanup: TrustCleanup) -> Self {
        match cleanup {
            TrustCleanup::Policy(policy) => policy,
            TrustCleanup::Prune(true) => Self::Prune,
            TrustCleanup::Prune(false) => Self::Ignore,
        }
    }
}

/// The `author` object of the `init` section: the parts of the
/// `name <email> (url)` string `pnpm init` writes.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InitAuthorSettings {
    pub name: Option<String>,
    pub email: Option<String>,
    pub url: Option<String>,
}

/// The `init` section: the values `pnpm init` writes into a new `package.json`.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InitSettings {
    #[serde(rename = "type")]
    pub init_type: Option<InitType>,
    pub package_manager: Option<bool>,
    pub version: Option<String>,
    pub license: Option<String>,
    pub author: Option<InitAuthorSettings>,
}

fn insert_init_nulls(
    map: &mut serde_json::Map<String, serde_json::Value>,
    value: &serde_json::Value,
) {
    let fields = value.as_object();
    for (field, alias) in [
        ("type", "initType"),
        ("packageManager", "initPackageManager"),
        ("version", "initVersion"),
        ("license", "initLicense"),
    ] {
        insert_null_alias(map, fields, field, alias);
    }
    match value.get("author") {
        Some(author) if author.is_null() => {
            for alias in ["initAuthorName", "initAuthorEmail", "initAuthorUrl"] {
                map.insert(alias.to_owned(), serde_json::Value::Null);
            }
        }
        Some(author) => {
            let author = author.as_object();
            for (field, alias) in
                [("name", "initAuthorName"), ("email", "initAuthorEmail"), ("url", "initAuthorUrl")]
            {
                insert_null_alias(map, author, field, alias);
            }
        }
        None => {}
    }
}

fn insert_null_alias(
    map: &mut serde_json::Map<String, serde_json::Value>,
    object: Option<&serde_json::Map<String, serde_json::Value>>,
    field: &str,
    alias: &str,
) {
    if object
        .and_then(|object| object.get(field))
        .is_some_and(serde_json::Value::is_null)
    {
        map.insert(alias.to_owned(), serde_json::Value::Null);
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
        Self::expand_init_delta(map)?;
        Ok(())
    }

    fn expand_init_delta(
        map: &mut serde_json::Map<String, serde_json::Value>,
    ) -> serde_json::Result<()> {
        let Some(value) = map.remove("init") else { return Ok(()) };
        if value.is_null() {
            for key in [
                "initType",
                "initPackageManager",
                "initVersion",
                "initLicense",
                "initAuthorName",
                "initAuthorEmail",
                "initAuthorUrl",
            ] {
                map.entry(key).or_insert(serde_json::Value::Null);
            }
            return Ok(());
        }
        insert_init_nulls(map, &value);
        let mut settings = Self { init: Some(serde_json::from_value(value)?), ..Self::default() };
        settings.flatten_init();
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
        self.flatten_init();
    }

    fn flatten_init(&mut self) {
        let Some(section) = self.init.take() else { return };
        overlay_some(&mut self.init_type, section.init_type);
        overlay_some(&mut self.init_package_manager, section.package_manager);
        overlay_some(&mut self.init_version, section.version);
        overlay_some(&mut self.init_license, section.license);
        if let Some(author) = section.author {
            overlay_some(&mut self.init_author_name, author.name);
            overlay_some(&mut self.init_author_email, author.email);
            overlay_some(&mut self.init_author_url, author.url);
        }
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
