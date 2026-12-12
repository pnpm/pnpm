use indexmap::IndexMap;
use pnpm_patching_config::UnusedPatchPolicy;
use pnpm_workspace::map_settings::MapSetting;
use serde::{
    Deserialize,
    Deserializer,
    Serialize,
    de::Error,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PatchedDependencySpec {
    Path(String),
    Detailed(DetailedPatchedDependency),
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchedDependencySection {
    pub rules: IndexMap<String, PatchedDependencySpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unused: Option<UnusedPatchPolicy>,
}

pub type PatchedDependenciesMap = IndexMap<String, PatchedDependencySpec>;
pub type PatchedDependenciesSetting = MapSetting<PatchedDependencySection, PatchedDependenciesMap>;

#[derive(Deserialize)]
#[serde(untagged)]
enum RuleEntry {
    Nested(PatchedDependenciesMap),
    Package(PatchedDependencySpec),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum UnusedEntry {
    Policy(UnusedPatchPolicy),
    Package(PatchedDependencySpec),
}

#[derive(Deserialize)]
struct Entries {
    rules: Option<RuleEntry>,
    unused: Option<UnusedEntry>,
    #[serde(flatten)]
    packages: PatchedDependenciesMap,
}

/// Read either a flat `patchedDependencies` map or a structured section
/// (`rules` + `unused`). Handles packages literally named `rules` or `unused`
/// in the flat shorthand.
pub fn deserialize_patched_dependencies<'de, Deser: Deserializer<'de>>(
    source: Deser,
) -> Result<Option<PatchedDependenciesSetting>, Deser::Error> {
    Option::<Entries>::deserialize(source)?.map(Entries::into_setting).transpose()
}

impl Entries {
    fn into_setting<Err: Error>(self) -> Result<PatchedDependenciesSetting, Err> {
        let mut packages = self.packages;
        match self.rules {
            Some(RuleEntry::Nested(rules)) => into_section(rules, &packages, self.unused.as_ref()),
            Some(RuleEntry::Package(package)) => {
                packages.insert("rules".to_string(), package);
                into_flat(packages, self.unused)
            }
            None => into_flat(packages, self.unused),
        }
    }
}

fn into_section<Err: Error>(
    rules: PatchedDependenciesMap,
    packages: &PatchedDependenciesMap,
    unused: Option<&UnusedEntry>,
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
            return Err(Err::custom("patchedDependencies.unused must be error, warn, or ignore"));
        }
    };
    Ok(PatchedDependenciesSetting::Section(PatchedDependencySection { rules, unused }))
}

fn into_flat<Err: Error>(
    mut packages: PatchedDependenciesMap,
    unused: Option<UnusedEntry>,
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
        config.patch_fixes.extend(fixes);
    }
}

fn apply_patch_setting(setting: PatchedDependenciesSetting, config: &mut crate::Config) {
    config.unused_patch_policies.clear();
    config.patch_fixes.clear();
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
        paths.insert(key.clone(), record_patch_spec(key, spec, config));
    }
    config.patched_dependencies = Some(paths);
}

fn record_patch_spec(
    key: String,
    spec: PatchedDependencySpec,
    config: &mut crate::Config,
) -> String {
    match spec {
        PatchedDependencySpec::Path(path) => path,
        PatchedDependencySpec::Detailed(detail) => {
            if let Some(policy) = detail.unused {
                config.unused_patch_policies.insert(key.clone(), policy);
            }
            if !detail.fixes.is_empty() {
                config.patch_fixes.insert(key, detail.fixes);
            }
            detail.path
        }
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
