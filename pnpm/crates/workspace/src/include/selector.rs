use super::{
    Delegation,
    INCLUDE_KEY,
    Include,
    IncludeError,
    IncludeSource,
    SETTINGS_FORBIDDEN_TO_PACKAGES,
    UNRESTRICTED,
};
use std::{
    fmt,
    path::Path,
};
use yaml_serde::{
    Mapping,
    Value,
};

/// The unit of ownership: a setting, or one catalog.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SettingSlot {
    /// A top-level setting, by its canonical name.
    Setting(String),
    /// One catalog, by name. The default catalog is `default`.
    Catalog(String),
    /// Every catalog, including those added later. Only a delegation reserves
    /// this slot.
    AllCatalogs,
}

impl SettingSlot {
    /// The slot a selector of a setting list names.
    fn parse_selector(selector: &str) -> Option<Self> {
        match selector {
            "" | INCLUDE_KEY => None,
            "catalog" => Some(SettingSlot::Catalog(DEFAULT_CATALOG.to_string())),
            "catalogs" => Some(SettingSlot::AllCatalogs),
            "catalog.mode" => Some(SettingSlot::Setting("catalogMode".to_string())),
            "catalog.defaultSaveTarget" => {
                Some(SettingSlot::Setting("saveCatalogName".to_string()))
            }
            "catalog.unused" => Some(SettingSlot::Setting("catalogPrune".to_string())),
            "permissions.unused" => Some(SettingSlot::Setting("permissions.unused".to_string())),
            "overrides.unused" => Some(SettingSlot::Setting("overrides.unused".to_string())),
            "patchedDependencies.unused" => {
                Some(SettingSlot::Setting("patchedDependencies.unused".to_string()))
            }
            _ => match selector.strip_prefix("catalogs.") {
                Some("") => None,
                Some(name) => Some(SettingSlot::Catalog(name.to_string())),
                None if selector.contains('.') => None,
                None => Some(SettingSlot::Setting(canonical_setting_name(selector).to_string())),
            },
        }
    }

    /// Does a delegation of `self` permit defining `slot`?
    #[must_use]
    pub fn covers(&self, slot: &SettingSlot) -> bool {
        self == slot || matches!((self, slot), (SettingSlot::AllCatalogs, SettingSlot::Catalog(_)))
    }
}

impl Include {
    /// Whether this source may define `slot` under the top-level `key`.
    ///
    /// A listed rule map also permits the `unused` policy nested in it when
    /// that policy judges only the source's own rules and its owner is known
    /// without installing anything:
    ///
    /// - A local file delegated `overrides` or `permissions` owns every rule,
    ///   and is read with the root manifest.
    /// - A config dependency's `patchedDependencies.unused` is scoped to its
    ///   own patches ([`super::merge::merge_packages`]) and shares its slot
    ///   with the local owner.
    ///
    /// The deprecated top-level spellings of these policies still need their
    /// own delegation.
    pub(super) fn permits(&self, key: &str, slot: &SettingSlot) -> bool {
        let Delegation::Listed(listed) = &self.delegation else {
            return true;
        };
        listed.iter().any(|listed| listed.covers(slot))
            || self.nested_policy_is_scoped(key, slot)
                && listed
                    .iter()
                    .any(|listed| matches!(listed, SettingSlot::Setting(name) if name == canonical_setting_name(key)))
    }

    fn nested_policy_is_scoped(&self, key: &str, slot: &SettingSlot) -> bool {
        let SettingSlot::Setting(name) = slot else {
            return false;
        };
        if matches!(
            key,
            "agePolicy" | "trustPolicy" | "lockfile" | "init" | "fetch" | "virtualStore",
        ) {
            return true;
        }
        name.strip_suffix(".unused") == Some(key)
            && match key {
                "overrides" | "permissions" => matches!(self.source, IncludeSource::Local { .. }),
                "patchedDependencies" => matches!(self.source, IncludeSource::Package(_)),
                _ => false,
            }
    }
}

impl fmt::Display for SettingSlot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SettingSlot::Setting(name) => formatter.write_str(name),
            SettingSlot::Catalog(name) if name == DEFAULT_CATALOG => formatter.write_str("catalog"),
            SettingSlot::Catalog(name) => write!(formatter, "catalogs.{name}"),
            SettingSlot::AllCatalogs => formatter.write_str("catalogs"),
        }
    }
}

const DEFAULT_CATALOG: &str = "default";

/// Not a setting: an editor's schema association.
pub(crate) const SCHEMA_DIRECTIVE_KEY: &str = "$schema";

/// The setting a spelling stands for. Spellings of one setting share one
/// owner, so a legacy spelling cannot evade a delegation.
#[must_use]
pub fn canonical_setting_name(key: &str) -> &str {
    match key {
        "enableGlobalVirtualStore" => "virtualStoreType",
        "nodeExperimentalPackageMap" | "nodePackageMapType" => "nodePackageMap",
        "noproxy" => "noProxy",
        "proxy" => "httpsProxy",
        // A package's `build` permission outranks its `allowBuilds` entry.
        "permissions" => "allowBuilds",
        "auditConfig" | "auditLevel" => "audit",
        "cleanupUnusedCatalogs" => "catalogPrune",
        "maxsockets" => "maxSockets",
        "namedRegistries" => "registries",
        "updateConfig" => "update",
        "warnUnusedOverrides" => "overrides.unused",
        "allowUnusedPatches" => "patchedDependencies.unused",
        _ => key,
    }
}

/// The slots a top-level key of a settings file defines.
pub(super) fn defined_slots(key: &str, value: &Value) -> Vec<SettingSlot> {
    let mut slots = match key {
        SCHEMA_DIRECTIVE_KEY => Vec::new(),
        "catalog" => vec![SettingSlot::Catalog(DEFAULT_CATALOG.to_string())],
        "catalogs" => match value {
            Value::Mapping(catalogs) => catalogs
                .keys()
                .filter_map(Value::as_str)
                .map(std::string::ToString::to_string)
                .map(SettingSlot::Catalog)
                .collect(),
            _ => Vec::new(),
        },
        _ => vec![SettingSlot::Setting(canonical_setting_name(key).to_string())],
    };
    match key {
        "agePolicy" => add_age_policy_slots(&mut slots, value),
        "init" => add_init_slots(&mut slots, value),
        "trustPolicy" => add_defined_aliases(
            &mut slots,
            value,
            &[
                ("exclude", "trustPolicyExclude"),
                ("unused", "trustPolicyExcludePrune"),
                ("ignoreAfter", "trustPolicyIgnoreAfter"),
            ],
        ),
        "fetch" => add_section_slots(&mut slots, value, &FETCH_FIELD_ALIASES, "max"),
        "lockfile" => add_section_slots(&mut slots, value, &LOCKFILE_FIELD_ALIASES, "enabled"),
        "virtualStore" => {
            add_section_slots(&mut slots, value, &VIRTUAL_STORE_FIELD_ALIASES, "type");
        }
        _ => add_option_slots(&mut slots, key, value),
    }
    slots
}

fn add_init_slots(slots: &mut Vec<SettingSlot>, value: &Value) {
    if !value.is_mapping() {
        return;
    }
    add_defined_aliases(
        slots,
        value,
        &[
            ("type", "initType"),
            ("packageManager", "initPackageManager"),
            ("version", "initVersion"),
            ("license", "initLicense"),
        ],
    );
    if let Some(author) = value.get("author").filter(|author| author.is_mapping()) {
        add_defined_aliases(
            slots,
            author,
            &[("name", "initAuthorName"), ("email", "initAuthorEmail"), ("url", "initAuthorUrl")],
        );
    }
}

/// The path of each field in the `fetch` section, with the flat setting it
/// groups. A scalar `retries` stands for `retries.max`.
pub const FETCH_FIELD_ALIASES: [(&[&str], &str); 7] = [
    (&["retries", "max"], "fetchRetries"),
    (&["retries", "factor"], "fetchRetryFactor"),
    (&["retries", "minDelay"], "fetchRetryMintimeout"),
    (&["retries", "maxDelay"], "fetchRetryMaxtimeout"),
    (&["timeout"], "fetchTimeout"),
    (&["warn", "slowRequest"], "fetchWarnTimeoutMs"),
    (&["warn", "slowDownload"], "fetchMinSpeedKiBps"),
];

/// The path of each field in the `virtualStore` section, with the flat
/// setting it groups. A scalar `virtualStore` stands for `type`.
pub const VIRTUAL_STORE_FIELD_ALIASES: [(&[&str], &str); 3] = [
    (&["type"], "virtualStoreType"),
    (&["dir"], "virtualStoreDir"),
    (&["dirMaxLength"], "virtualStoreDirMaxLength"),
];

/// Adds the flat setting of each field the section defines. A scalar in the
/// place of a mapping stands for `scalar_field`.
fn add_section_slots(
    slots: &mut Vec<SettingSlot>,
    section: &Value,
    aliases: &[(&[&str], &str)],
    scalar_field: &str,
) {
    for &(path, alias) in aliases {
        if defines_nested_field(section, path, scalar_field) {
            slots.push(SettingSlot::Setting(alias.to_owned()));
        }
    }
}

/// The path of each field in the `lockfile` section, with the flat setting it
/// groups. A scalar `perBranch` stands for `perBranch.enabled`.
pub const LOCKFILE_FIELD_ALIASES: [(&[&str], &str); 7] = [
    (&["dir"], "lockfileDir"),
    (&["includeTarballUrl"], "lockfileIncludeTarballUrl"),
    (&["excludeLinks"], "excludeLinksFromLockfile"),
    (&["shared"], "sharedWorkspaceLockfile"),
    (&["perBranch", "enabled"], "gitBranchLockfile"),
    (&["perBranch", "merge"], "mergeGitBranchLockfiles"),
    (&["perBranch", "mergeOn"], "mergeGitBranchLockfilesBranchPattern"),
];

fn defines_nested_field(section: &Value, path: &[&str], scalar_field: &str) -> bool {
    let mut value = section;
    for field in path {
        match value.get(field) {
            Some(nested) => value = nested,
            None if has_placeholder_key(value) => return true,
            None => {
                return *field == scalar_field && !value.is_mapping() && !value.is_null();
            }
        }
    }
    !value.is_null()
}

/// A key written as `${VAR}` can name any field once it is expanded.
fn has_placeholder_key(section: &Value) -> bool {
    section
        .as_mapping()
        .is_some_and(|fields| {
            fields
                .iter()
                .any(|(field, value)| {
                    !value.is_null()
                        && field
                            .as_str()
                            .is_some_and(|field| field.contains("${"))
                })
        })
}

fn add_defined_aliases(slots: &mut Vec<SettingSlot>, value: &Value, aliases: &[(&str, &str)]) {
    for &(field, alias) in aliases {
        if value
            .get(field)
            .is_some_and(|field| !field.is_null())
        {
            slots.push(SettingSlot::Setting(alias.to_owned()));
        }
    }
}

fn add_age_policy_slots(slots: &mut Vec<SettingSlot>, value: &Value) {
    if value.is_null() {
        return;
    }
    let defined = |map: &Value, key: &str| {
        map.get(key)
            .is_some_and(|field| !field.is_null())
    };
    let failure = value
        .get("onFail")
        .filter(|action| !action.is_null());
    let sets_action =
        |key: &str| failure.is_some_and(|action| !action.is_mapping() || defined(action, key));
    for (defined, alias) in [
        (!value.is_mapping() || defined(value, "min"), "minimumReleaseAge"),
        (defined(value, "exclude"), "minimumReleaseAgeExclude"),
        (defined(value, "unused"), "minimumReleaseAgeExcludePrune"),
        (sets_action("noMatureVersion"), "minimumReleaseAgeStrict"),
        (sets_action("missingTime"), "minimumReleaseAgeIgnoreMissingTime"),
    ] {
        if defined {
            slots.push(SettingSlot::Setting(alias.to_owned()));
        }
    }
}

fn add_option_slots(slots: &mut Vec<SettingSlot>, key: &str, value: &Value) {
    let (marker, options): (_, &[(&str, &str)]) = match key {
        "catalog" => (
            "entries",
            &[
                ("unused", "catalogPrune"),
                ("mode", "catalogMode"),
                ("defaultSaveTarget", "saveCatalogName"),
            ],
        ),
        "overrides" => ("rules", &[("unused", "overrides.unused")]),
        "permissions" => ("rules", &[("unused", "permissions.unused")]),
        "patchedDependencies" => ("rules", &[("unused", "patchedDependencies.unused")]),
        _ => return,
    };
    if value.get(marker).is_some_and(Value::is_mapping) {
        for &(field, alias) in options {
            if value
                .get(field)
                .is_some_and(|option| key == "catalog" || option.is_string())
            {
                slots.push(SettingSlot::Setting(alias.to_string()));
            }
        }
    }
}

/// Parse the root manifest's include index.
pub(super) fn parse_index(index: &Value, base_dir: &Path) -> Result<Vec<Include>, IncludeError> {
    let Value::Mapping(index) = index else {
        return Err(IncludeError::IndexNotAMapping);
    };
    index
        .iter()
        .map(|(source, delegation)| {
            let source = source.as_str().ok_or(IncludeError::IndexNotAMapping)?;
            parse_include(source, delegation, base_dir)
        })
        .collect()
}

fn parse_include(spec: &str, delegation: &Value, base_dir: &Path) -> Result<Include, IncludeError> {
    let source = parse_source(spec, base_dir)?;
    let delegation = parse_delegation(spec, delegation)?;
    match (&source, &delegation) {
        (IncludeSource::Package(name), Delegation::Unrestricted) => {
            Err(IncludeError::UnrestrictedPackage { name: name.clone() })
        }
        (IncludeSource::Package(name), Delegation::Listed(slots)) => {
            reject_forbidden_package_slots(name, slots)?;
            Ok(Include { source, delegation })
        }
        (IncludeSource::Local { .. }, _) => Ok(Include { source, delegation }),
    }
}

fn parse_source(spec: &str, base_dir: &Path) -> Result<IncludeSource, IncludeError> {
    if !(spec.starts_with("./") || spec.starts_with("../")) {
        return if is_package_name_shaped(spec) {
            Ok(IncludeSource::Package(spec.to_string()))
        } else {
            Err(IncludeError::InvalidSource { spec: spec.to_string() })
        };
    }
    let invalid = |reason| IncludeError::InvalidLocalPath { spec: spec.to_string(), reason };
    if spec.contains(['*', '?', '[', ']', '{', '}']) {
        return Err(invalid("globs are not supported"));
    }
    let path = base_dir.join(spec);
    let is_yaml = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| matches!(extension, "yaml" | "yml"));
    if !is_yaml {
        return Err(invalid("the file must have a .yaml or .yml extension"));
    }
    Ok(IncludeSource::Local { spec: spec.to_string(), path })
}

/// A spec that can only be a package name: no path, URL, or protocol syntax.
fn is_package_name_shaped(spec: &str) -> bool {
    let unscoped = match spec.strip_prefix('@') {
        Some(scoped) => match scoped.split_once('/') {
            Some((scope, name)) if !scope.is_empty() => name,
            _ => return false,
        },
        None => spec,
    };
    !unscoped.is_empty() && !unscoped.contains(['/', '\\', ':']) && !unscoped.starts_with('.')
}

fn parse_delegation(spec: &str, delegation: &Value) -> Result<Delegation, IncludeError> {
    let invalid = || IncludeError::InvalidDelegation { spec: spec.to_string() };
    match delegation {
        Value::String(value) if value == UNRESTRICTED => Ok(Delegation::Unrestricted),
        Value::Sequence(selectors) => {
            let mut slots = Vec::with_capacity(selectors.len());
            for selector in selectors {
                let selector = selector.as_str().ok_or_else(invalid)?;
                let slot = SettingSlot::parse_selector(selector)
                    .ok_or_else(|| IncludeError::InvalidSelector {
                        spec: spec.to_string(),
                        selector: selector.to_string(),
                    })?;
                if slots.contains(&slot) {
                    return Err(IncludeError::RepeatedSelector {
                        spec: spec.to_string(),
                        selector: selector.to_string(),
                    });
                }
                slots.push(slot);
            }
            Ok(Delegation::Listed(slots))
        }
        _ => Err(invalid()),
    }
}

fn reject_forbidden_package_slots(name: &str, slots: &[SettingSlot]) -> Result<(), IncludeError> {
    for slot in slots {
        reject_forbidden_package_slot(name, slot)?;
    }
    Ok(())
}

pub(super) fn reject_forbidden_package_slot(
    name: &str,
    slot: &SettingSlot,
) -> Result<(), IncludeError> {
    match slot {
        SettingSlot::Setting(setting)
            if SETTINGS_FORBIDDEN_TO_PACKAGES.contains(&setting.as_str()) =>
        {
            Err(IncludeError::ForbiddenPackageSetting {
                name: name.to_string(),
                setting: setting.clone(),
            })
        }
        _ => Ok(()),
    }
}

/// Every package source must name a declared config dependency.
pub(super) fn check_package_sources(
    includes: &[Include],
    merged: &Mapping,
) -> Result<(), IncludeError> {
    let declared = merged.get("configDependencies").and_then(Value::as_mapping);
    for include in includes {
        let IncludeSource::Package(name) = &include.source else {
            continue;
        };
        if !declared.is_some_and(|declared| declared.contains_key(name.as_str())) {
            return Err(IncludeError::UndeclaredConfigDependency { name: name.clone() });
        }
    }
    Ok(())
}
