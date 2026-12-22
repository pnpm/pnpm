use super::map_settings::{
    RuleEntry,
    RuleMapEntries,
    UnusedEntry,
};
use indexmap::IndexMap;
use pnpm_patching_config::UnusedPatchPolicy;
use pnpm_workspace::map_settings::MapSetting;
use serde::{
    Deserialize,
    Deserializer,
    Serialize,
    de::{
        Error,
        MapAccess,
        Visitor,
        value::MapAccessDeserializer,
    },
};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum PatchedDependencySpec {
    Path(String),
    Detailed(DetailedPatchedDependency),
}

impl<'de> Deserialize<'de> for PatchedDependencySpec {
    fn deserialize<Deser: Deserializer<'de>>(deserializer: Deser) -> Result<Self, Deser::Error> {
        deserializer.deserialize_any(PatchedDependencySpecVisitor)
    }
}

struct PatchedDependencySpecVisitor;

impl<'de> Visitor<'de> for PatchedDependencySpecVisitor {
    type Value = PatchedDependencySpec;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a patch file path or a detailed patchedDependency object")
    }

    fn visit_str<Err: Error>(self, path: &str) -> Result<Self::Value, Err> {
        Ok(PatchedDependencySpec::Path(path.to_owned()))
    }

    fn visit_map<Access: MapAccess<'de>>(self, map: Access) -> Result<Self::Value, Access::Error> {
        DetailedPatchedDependency::deserialize(MapAccessDeserializer::new(map))
            .map(PatchedDependencySpec::Detailed)
    }
}

impl PatchedDependencySpec {
    #[must_use]
    pub fn path(&self) -> &str {
        match self {
            Self::Path(path) => path,
            Self::Detailed(detail) => &detail.path,
        }
    }

    #[must_use]
    pub fn into_path(self) -> String {
        match self {
            Self::Path(path) => path,
            Self::Detailed(detail) => detail.path,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetailedPatchedDependency {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unused: Option<UnusedPatchPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixes: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchedDependencySection {
    pub rules: IndexMap<String, PatchedDependencySpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unused: Option<UnusedPatchPolicy>,
}

impl PatchedDependencySection {
    /// The rules, each carrying the section's `unused` policy unless it sets
    /// its own.
    #[must_use]
    pub fn into_scoped_rules(self) -> PatchedDependenciesMap {
        let Some(policy) = self.unused else {
            return self.rules;
        };
        self.rules
            .into_iter()
            .map(|(key, spec)| {
                let mut detail = match spec {
                    PatchedDependencySpec::Path(path) => {
                        DetailedPatchedDependency { path, unused: None, fixes: None }
                    }
                    PatchedDependencySpec::Detailed(detail) => detail,
                };
                detail.unused.get_or_insert(policy);
                (key, PatchedDependencySpec::Detailed(detail))
            })
            .collect()
    }
}

pub type PatchedDependenciesMap = IndexMap<String, PatchedDependencySpec>;
pub type PatchedDependenciesSetting = MapSetting<PatchedDependencySection, PatchedDependenciesMap>;

type Entries = RuleMapEntries<UnusedPatchPolicy, PatchedDependencySpec>;

/// Read either a flat `patchedDependencies` map or a structured section
/// (`rules` + `unused`). Handles packages literally named `rules` or `unused`
/// in the flat shorthand.
pub fn deserialize_patched_dependencies<'de, Deser: Deserializer<'de>>(
    source: Deser,
) -> Result<Option<PatchedDependenciesSetting>, Deser::Error> {
    Option::<Entries>::deserialize(source)?.map(into_setting).transpose()
}

fn into_setting<Err: Error>(entries: Entries) -> Result<PatchedDependenciesSetting, Err> {
    let mut packages = entries.packages;
    match entries.rules {
        Some(RuleEntry::Nested(rules)) => into_section(rules, &packages, entries.unused.as_ref()),
        Some(RuleEntry::Package(package)) => {
            packages.insert("rules".to_string(), package);
            into_flat(packages, entries.unused)
        }
        None => into_flat(packages, entries.unused),
    }
}

fn into_section<Err: Error>(
    rules: PatchedDependenciesMap,
    packages: &PatchedDependenciesMap,
    unused: Option<&UnusedEntry<UnusedPatchPolicy, PatchedDependencySpec>>,
) -> Result<PatchedDependenciesSetting, Err> {
    if !packages.is_empty() {
        return Err(Err::custom(
            "patchedDependencies.rules cannot be mixed with top-level package entries",
        ));
    }
    let unused = match unused {
        Some(&UnusedEntry::Policy(policy)) => Some(policy),
        None => None,
        Some(UnusedEntry::Package(_)) => {
            return Err(Err::custom(
                "patchedDependencies.unused must be error, warn, ignore, or prune",
            ));
        }
    };
    Ok(PatchedDependenciesSetting::Section(PatchedDependencySection { rules, unused }))
}

fn into_flat<Err: Error>(
    mut packages: PatchedDependenciesMap,
    unused: Option<UnusedEntry<UnusedPatchPolicy, PatchedDependencySpec>>,
) -> Result<PatchedDependenciesSetting, Err> {
    match unused {
        Some(UnusedEntry::Package(entry)) => {
            packages.insert("unused".to_string(), entry);
        }
        Some(UnusedEntry::Policy(_)) => {
            return Err(Err::custom(
                "patchedDependencies.unused requires patchedDependencies.rules",
            ));
        }
        None => {}
    }
    Ok(PatchedDependenciesSetting::Flat(packages))
}

/// Whether a JSON `patchedDependencies` value parses as a structured
/// `{ rules, unused? }` section rather than a flat package map.
#[must_use]
pub fn is_patched_dependencies_section(value: &serde_json::Value) -> bool {
    matches!(
        deserialize_patched_dependencies(value),
        Ok(Some(PatchedDependenciesSetting::Section(_))),
    )
}

pub(super) fn apply_patched_dependencies(
    settings: &mut super::WorkspaceSettings,
    config: &mut crate::Config,
) {
    if let Some(setting) = settings.patched_dependencies.take() {
        apply_patch_setting(setting, config);
    }
    if let Some(policy) = settings.unused_patch_policy.take() {
        config.unused_patch_policy = policy;
        config.allow_unused_patches = policy != UnusedPatchPolicy::Error;
    }
    if let Some(policies) = settings.unused_patch_policies.take() {
        config.unused_patch_policies.extend(policies);
    }
    if let Some(fixes) = settings.patch_fixes.take() {
        for (key, list) in fixes {
            if list.is_empty() {
                config.patch_fixes.shift_remove(&key);
            } else {
                config.patch_fixes.insert(key, list);
            }
        }
    }
}

fn apply_patch_setting(setting: PatchedDependenciesSetting, config: &mut crate::Config) {
    let prev_paths = config.patched_dependencies.take().unwrap_or_default();
    let prev_policies = std::mem::take(&mut config.unused_patch_policies);
    let prev_fixes = std::mem::take(&mut config.patch_fixes);
    let entries = match setting {
        PatchedDependenciesSetting::Section(section) => {
            if let Some(policy) = section.unused {
                config.unused_patch_policy = policy;
                config.allow_unused_patches = policy != UnusedPatchPolicy::Error;
            }
            section.rules
        }
        PatchedDependenciesSetting::Flat(entries) => entries,
    };
    let mut paths = IndexMap::with_capacity(entries.len());
    for (key, spec) in entries {
        let path = record_patch_spec(&key, spec, config, &prev_paths, &prev_policies, &prev_fixes);
        paths.insert(key, path);
    }
    config.patched_dependencies = Some(paths);
}

fn record_patch_spec(
    key: &str,
    spec: PatchedDependencySpec,
    config: &mut crate::Config,
    prev_paths: &IndexMap<String, String>,
    prev_policies: &std::collections::HashMap<String, UnusedPatchPolicy>,
    prev_fixes: &IndexMap<String, Vec<String>>,
) -> String {
    match spec {
        PatchedDependencySpec::Path(path) => {
            if prev_paths.get(key) == Some(&path) {
                preserve_previous_patch_metadata(key, config, prev_policies, prev_fixes);
            }
            path
        }
        PatchedDependencySpec::Detailed(detail) => {
            apply_detailed_patch(key, detail, config, prev_paths, prev_policies, prev_fixes)
        }
    }
}

fn apply_detailed_patch(
    key: &str,
    detail: DetailedPatchedDependency,
    config: &mut crate::Config,
    prev_paths: &IndexMap<String, String>,
    prev_policies: &std::collections::HashMap<String, UnusedPatchPolicy>,
    prev_fixes: &IndexMap<String, Vec<String>>,
) -> String {
    let same_path = prev_paths.get(key) == Some(&detail.path);
    if let Some(policy) = detail.unused.or_else(|| {
        same_path
            .then(|| prev_policies.get(key).copied())
            .flatten()
    }) {
        config.unused_patch_policies.insert(key.to_string(), policy);
    }
    match detail.fixes {
        Some(fixes) if !fixes.is_empty() => {
            config.patch_fixes.insert(key.to_string(), fixes);
        }
        None if same_path => {
            if let Some(fixes) = prev_fixes.get(key) {
                config.patch_fixes.insert(key.to_string(), fixes.clone());
            }
        }
        Some(_) | None => {}
    }
    detail.path
}

fn preserve_previous_patch_metadata(
    key: &str,
    config: &mut crate::Config,
    prev_policies: &std::collections::HashMap<String, UnusedPatchPolicy>,
    prev_fixes: &IndexMap<String, Vec<String>>,
) {
    if let Some(&policy) = prev_policies.get(key) {
        config.unused_patch_policies.insert(key.to_string(), policy);
    }
    if let Some(fixes) = prev_fixes.get(key) {
        config.patch_fixes.insert(key.to_string(), fixes.clone());
    }
}

pub(super) fn resolved_patched_dependencies_setting(
    config: &crate::Config,
) -> Option<PatchedDependenciesSetting> {
    config.patched_dependencies
        .as_ref()
        .map(|map| {
            PatchedDependenciesSetting::Flat(
                map.iter()
                    .map(|(k, v)| (k.clone(), PatchedDependencySpec::Path(v.clone())))
                    .collect(),
            )
        })
}
