//! Parsed view of a `pnpm-workspace.yaml` used to decide catalog edits.
//!
//! Keeps document text alongside the decoded top-level key order and catalog
//! data the edit pass consults. Scalar aliases are expanded during editing
//! and restored when the document is written.

use indexmap::IndexMap;
use overrides::{
    OverrideValue,
    split_overrides,
};
use pnpm_catalogs_types::DEFAULT_CATALOG_NAME;
use pnpm_workspace::map_settings::{
    CatalogPolicy,
    DefaultCatalog,
    MapSetting,
    NamedCatalog,
    PermissionRules,
    Rules,
};
use serde::Deserialize;
use serde_saphyr::granit_parser::{
    Scanner,
    StrInput,
    TokenType,
};
use std::collections::{
    BTreeSet,
    HashSet,
};

mod overrides;

/// The `catalog:` / `catalogs:` slice of a `pnpm-workspace.yaml`, decoded
/// twice over the same source: once for the ordered top-level key list, once
/// for the catalog values.
#[derive(Default)]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror the pnpm-workspace.yaml blocks the writer edits."
    )
)]
pub(crate) struct Manifest {
    /// `configDependencies:` clean-specifier entries. Object-form
    /// entries (the legacy `{ tarball?, integrity }` shape) are dropped
    /// here, they're only consulted to detect a no-op write of an
    /// already-present clean specifier.
    pub(crate) config_dependencies: Option<IndexMap<String, String>>,
    /// `allowBuilds:` boolean entries. Consulted to detect a no-op write
    /// of an already-present value (and kept in sync as entries are
    /// upserted during a single `pnpm approve-builds` write).
    pub(crate) allow_builds: Option<IndexMap<String, AllowBuildValue>>,
    /// `permissions` package rules, the shorthand or the section's
    /// `rules:` map. Consulted by the `permissions.unused: prune` pass.
    pub(crate) permissions_rules: Option<IndexMap<String, pnpm_config::PackagePermissions>>,
    pub(crate) patched_dependencies: PatchedDependenciesState,
    /// `overrides:` clean string entries, keyed by package selector.
    /// Consulted to detect a no-op write of an already-present clean
    /// specifier.
    pub(crate) overrides: Option<IndexMap<String, String>>,
    /// Override keys whose existing value is *not* a plain string (e.g. a
    /// nested mapping a user hand-wrote). The writer refuses to replace
    /// these with a scalar rather than corrupting the document.
    pub(crate) non_scalar_overrides: HashSet<String>,
    pub(crate) document: ManifestDocument,
    pub(crate) catalogs: CatalogEntries,
    pub(crate) exceptions: SecurityExceptions,
}

#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "which map settings the manifest holds as sections"
)]
pub(crate) struct MapSections {
    catalog: bool,
    overrides: bool,
    patched_dependencies: bool,
    permissions: bool,
    global_permissions: bool,
}

impl MapSections {
    fn from_data(data: &CatalogData) -> Self {
        Self {
            catalog: matches!(data.catalog, Some(MapSetting::Section(_))),
            overrides: matches!(data.overrides, Some(MapSetting::Section(_))),
            patched_dependencies: matches!(data.patched_dependencies, Some(MapSetting::Section(_))),
            permissions: matches!(data.permissions, Some(MapSetting::Section(_))),
            global_permissions: matches!(
                data.global_packages_config
                    .as_ref()
                    .and_then(|settings| settings.permissions.as_ref()),
                Some(MapSetting::Section(_)),
            ),
        }
    }

    pub(crate) fn catalog(&self) -> &'static [&'static str] {
        if self.catalog { &["catalog", "entries"] } else { &["catalog"] }
    }

    pub(crate) fn overrides(&self) -> &'static [&'static str] {
        if self.overrides { &["overrides", "rules"] } else { &["overrides"] }
    }

    pub(crate) fn patched_dependencies(&self) -> &'static [&'static str] {
        if self.patched_dependencies {
            &["patchedDependencies", "rules"]
        } else {
            &["patchedDependencies"]
        }
    }

    pub(crate) fn global_permissions(&self) -> &'static [&'static str] {
        if self.global_permissions {
            &["globalPackagesConfig", "permissions", "rules"]
        } else {
            &["globalPackagesConfig", "permissions"]
        }
    }

    pub(crate) fn permissions(&self) -> &'static [&'static str] {
        if self.permissions { &["permissions", "rules"] } else { &["permissions"] }
    }
}

#[derive(Default)]
pub(crate) struct ManifestDocument {
    pub(crate) sections: MapSections,
    has_bom: bool,
    text: String,
    aliases: pnpm_yaml_document_sync::ScalarAliases,
    pub(crate) keys: Vec<String>,
    /// Whether the document separates its top-level blocks with blank lines,
    /// as judged by [`crate::edit::uses_blank_line_style`] on the original
    /// text. New blocks are inserted in the same style.
    pub(crate) blank_lines: bool,
    /// The text before any edit, before scalar aliases were expanded.
    /// [`Self::into_text`] judges the quote style of added scalars on it.
    original: String,
}

#[derive(Default)]
pub(crate) struct PatchedDependenciesState {
    /// `patchedDependencies:` clean string entries, keyed by `name[@version]`.
    pub(crate) scalars: Option<IndexMap<String, String>>,
    /// Detailed patch entries (`{ path, fixes?, unused? }`), keyed by `name[@version]` -> `path`.
    pub(crate) non_scalars: IndexMap<String, String>,
}

#[derive(Default)]
pub(crate) struct CatalogEntries {
    /// `catalog:` shorthand for the default catalog.
    pub(crate) default: Option<IndexMap<String, String>>,
    /// `catalogs:` map of named catalogs (may include `default`).
    pub(crate) named: Option<IndexMap<String, IndexMap<String, String>>>,
    /// The named catalogs written with their packages under `entries`.
    pub(crate) structured: HashSet<String>,
    /// The catalogs whose `unused` policy is `prune`, by catalog name.
    pub(crate) pruned: BTreeSet<String>,
}

impl CatalogEntries {
    fn from_data(
        default: Option<DefaultCatalog<IndexMap<String, String>>>,
        named: Option<IndexMap<String, NamedCatalog<IndexMap<String, String>>>>,
    ) -> Self {
        let mut entries = Self::default();
        if let Some(default) = default {
            if default.prunes_unused() {
                entries.pruned.insert(DEFAULT_CATALOG_NAME.to_string());
            }
            entries.default = Some(default.into_entries());
        }
        entries.named = named.map(|named| {
            named
                .into_iter()
                .map(|(name, catalog)| {
                    if catalog.prunes_unused() {
                        entries.pruned.insert(name.clone());
                    }
                    if catalog.section().is_some() {
                        entries.structured.insert(name.clone());
                    }
                    (name, catalog.into_entries())
                })
                .collect()
        });
        entries
    }

    /// The key path of the mapping holding the packages of the named catalog
    /// `name`.
    pub(crate) fn named_path<'a>(&self, name: &'a str) -> Vec<&'a str> {
        if self.structured.contains(name) {
            vec!["catalogs", name, "entries"]
        } else {
            vec!["catalogs", name]
        }
    }
}

impl CatalogEntries {
    /// The entry names of the catalog `catalog_name`, which for the default
    /// catalog include both of its blocks.
    pub(crate) fn entry_names<'entries>(
        &'entries self,
        catalog_name: &str,
    ) -> impl Iterator<Item = &'entries String> {
        let default_block = self.default
            .as_ref()
            .filter(|_| catalog_name == DEFAULT_CATALOG_NAME);
        let named_block = self.named
            .as_ref()
            .and_then(|named| named.get(catalog_name));
        default_block
            .into_iter()
            .chain(named_block)
            .flat_map(IndexMap::keys)
    }
}

#[derive(Default)]
pub(crate) struct SecurityExceptions {
    /// `auditConfig.ignoreGhsas:` list, which pnpm no longer reads. A write
    /// moves it to `audit.ignore`.
    pub(crate) legacy_audit_ghsas: Option<Vec<String>>,
    /// `audit.ignore:` list.
    pub(crate) audit: Option<Vec<String>>,
    pub(crate) nested_age: bool,
    pub(crate) release_age: Option<Vec<String>>,
    pub(crate) nested_trust: bool,
    pub(crate) trust_policy: Option<Vec<String>>,
}

#[derive(Default, Deserialize)]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror pnpm-workspace.yaml keys read by the manifest writer."
    )
)]
struct CatalogData {
    #[serde(default, deserialize_with = "pnpm_workspace::map_settings::specifiers::catalog")]
    catalog: Option<DefaultCatalog<IndexMap<String, String>>>,
    #[serde(default, deserialize_with = "pnpm_config::deserialize_permissions")]
    permissions: Option<PermissionRules<IndexMap<String, pnpm_config::PackagePermissions>>>,
    #[serde(default, rename = "globalPackagesConfig")]
    global_packages_config: Option<GlobalPackageSettings>,
    #[serde(default, deserialize_with = "pnpm_workspace::map_settings::specifiers::catalogs")]
    catalogs: Option<IndexMap<String, NamedCatalog<IndexMap<String, String>>>>,
    #[serde(default, rename = "configDependencies")]
    config_dependencies: Option<IndexMap<String, ConfigDepValue>>,
    #[serde(default, rename = "allowBuilds")]
    allow_builds: Option<IndexMap<String, AllowBuildValue>>,
    #[serde(
        default,
        rename = "patchedDependencies",
        deserialize_with = "pnpm_config::deserialize_patched_dependencies"
    )]
    patched_dependencies: Option<pnpm_config::PatchedDependenciesSetting>,
    #[serde(default, deserialize_with = "overrides::deserialize")]
    overrides: Option<Rules<IndexMap<String, OverrideValue>>>,
    #[serde(default, rename = "auditConfig")]
    audit_config: Option<AuditConfigData>,
    #[serde(default)]
    audit: Option<AuditData>,
    #[serde(default, rename = "agePolicy")]
    age_policy: Option<PolicyData>,
    #[serde(default, rename = "minimumReleaseAgeExclude")]
    minimum_release_age_exclude: Option<Vec<String>>,
    #[serde(default, rename = "trustPolicy")]
    trust_policy: Option<PolicyData>,
    #[serde(default, rename = "trustPolicyExclude")]
    trust_policy_exclude: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PolicyData {
    Section { exclude: Option<Vec<String>> },
    Scalar(serde::de::IgnoredAny),
}

#[derive(Deserialize)]
struct GlobalPackageSettings {
    #[serde(default, deserialize_with = "pnpm_config::deserialize_permissions")]
    permissions: Option<PermissionRules<IndexMap<String, pnpm_config::PackagePermissions>>>,
}

/// The `auditConfig` slice consulted for no-op detection.
#[derive(Default, Deserialize)]
struct AuditConfigData {
    #[serde(default, rename = "ignoreGhsas")]
    ignore_ghsas: Option<Vec<String>>,
}

/// The `audit` slice consulted for no-op detection and target selection.
#[derive(Default, Deserialize)]
struct AuditData {
    #[serde(default)]
    ignore: Option<Vec<String>>,
}

/// An `allowBuilds` value, tolerant of the string form pnpm also accepts
/// (a version spec) so decoding a manifest that uses it doesn't fail. Only
/// the boolean shape is retained, the only shape `pnpm approve-builds`
/// writes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub(crate) enum AllowBuildValue {
    Bool(bool),
    String(String),
    Other(serde::de::IgnoredAny),
}

/// A `configDependencies` value, tolerant of the legacy object form so
/// decoding a manifest that uses it doesn't fail. Only the clean-string
/// shape is retained.
#[derive(Deserialize)]
#[serde(untagged)]
enum ConfigDepValue {
    Clean(String),
    Other(serde::de::IgnoredAny),
}

impl Manifest {
    /// Parse `original` (the file's contents, or `None` when the file is
    /// absent). An empty or whitespace/comment-only document decodes to an
    /// empty manifest. An explicit null root is rejected because the edits
    /// require a mapping.
    pub(crate) fn parse(original: Option<&str>) -> Result<Self, Box<serde_saphyr::Error>> {
        let original = original.unwrap_or_default();
        let (has_bom, text) = match original.strip_prefix('\u{feff}') {
            Some(text) => (true, text.to_string()),
            None => (false, original.to_string()),
        };

        if text.trim().is_empty() {
            return Ok(Manifest {
                document: ManifestDocument { has_bom, text, ..Default::default() },
                ..Manifest::default()
            });
        }

        let data: CatalogData = serde_saphyr::from_str::<Option<CatalogData>>(&text)
            .map_err(Box::new)?
            .unwrap_or_default();
        let sections = MapSections::from_data(&data);
        let document = ManifestDocument::from_source(text, sections, has_bom)?;
        Ok(into_manifest(data, document))
    }
}

struct PolicyExclusions {
    nested: bool,
    entries: Option<Vec<String>>,
}

fn policy_exclusions(policy: Option<PolicyData>, flat: Option<Vec<String>>) -> PolicyExclusions {
    match policy {
        Some(PolicyData::Section { exclude }) if exclude.is_some() || flat.is_none() => {
            PolicyExclusions { nested: true, entries: exclude }
        }
        _ => PolicyExclusions { nested: false, entries: flat },
    }
}

/// Assemble the [`Manifest`] the decoded document describes.
fn into_manifest(data: CatalogData, document: ManifestDocument) -> Manifest {
    let age = policy_exclusions(data.age_policy, data.minimum_release_age_exclude);
    let trust = policy_exclusions(data.trust_policy, data.trust_policy_exclude);
    let (overrides, non_scalar_overrides) = split_overrides(data.overrides.map(Rules::into_rules));
    let (patched_dependencies, non_scalar_patched_dependencies) =
        split_patched_dependencies(data.patched_dependencies);
    Manifest {
        config_dependencies: data.config_dependencies.map(clean_config_dependencies),
        allow_builds: data.allow_builds.map(clean_allow_builds),
        permissions_rules: data.permissions.map(PermissionRules::into_rules),
        patched_dependencies: PatchedDependenciesState {
            scalars: patched_dependencies,
            non_scalars: non_scalar_patched_dependencies,
        },
        overrides,
        non_scalar_overrides,
        document,
        catalogs: CatalogEntries::from_data(data.catalog, data.catalogs),
        exceptions: crate::model::SecurityExceptions {
            legacy_audit_ghsas: data.audit_config.and_then(|config| config.ignore_ghsas),
            audit: data.audit.and_then(|audit| audit.ignore),
            nested_age: age.nested,
            release_age: age.entries,
            nested_trust: trust.nested,
            trust_policy: trust.entries,
        },
    }
}

fn parse_top_level_keys(text: &str) -> Result<Vec<String>, Box<serde_saphyr::Error>> {
    let top: Option<IndexMap<String, serde::de::IgnoredAny>> =
        serde_saphyr::from_str(text).map_err(Box::new)?;
    if let Some(map) = top {
        return Ok(map.into_keys().collect());
    }
    for token in Scanner::new(StrInput::new(text)) {
        let token =
            token.map_err(<serde_saphyr::Error as serde::de::Error>::custom)?.into_parts().1;
        if matches!(token, TokenType::Scalar(..) | TokenType::Tag(..) | TokenType::Anchor(..)) {
            return Err(Box::new(<serde_saphyr::Error as serde::de::Error>::custom(
                "expected a mapping, found a null root",
            )));
        }
    }
    Ok(Vec::new())
}

fn split_patched_dependencies(
    setting: Option<pnpm_config::PatchedDependenciesSetting>,
) -> (Option<IndexMap<String, String>>, IndexMap<String, String>) {
    use pnpm_config::PatchedDependencySpec;

    let Some(setting) = setting else {
        return (None, IndexMap::new());
    };
    let entries = match setting {
        MapSetting::Section(section) => section.rules,
        MapSetting::Flat(entries) => entries,
    };
    let mut scalars = IndexMap::new();
    let mut non_scalars = IndexMap::new();
    for (key, spec) in entries {
        match spec {
            PatchedDependencySpec::Path(path) => {
                scalars.insert(key, path);
            }
            PatchedDependencySpec::Detailed(detail) => {
                non_scalars.insert(key, detail.path);
            }
        }
    }
    let scalars = if scalars.is_empty() { None } else { Some(scalars) };
    (scalars, non_scalars)
}

fn clean_config_dependencies(
    entries: IndexMap<String, ConfigDepValue>,
) -> IndexMap<String, String> {
    entries
        .into_iter()
        .filter_map(|(name, value)| match value {
            ConfigDepValue::Clean(specifier) => Some((name, specifier)),
            ConfigDepValue::Other(_) => None,
        })
        .collect()
}

fn clean_allow_builds(
    entries: IndexMap<String, AllowBuildValue>,
) -> IndexMap<String, AllowBuildValue> {
    entries
        .into_iter()
        .filter_map(|(name, value)| match value {
            AllowBuildValue::Bool(allowed) => Some((name, AllowBuildValue::Bool(allowed))),
            AllowBuildValue::String(s) => Some((name, AllowBuildValue::String(s))),
            AllowBuildValue::Other(_) => None,
        })
        .collect()
}

impl ManifestDocument {
    fn from_source(
        text: String,
        sections: MapSections,
        has_bom: bool,
    ) -> Result<Self, Box<serde_saphyr::Error>> {
        let top_level_keys = parse_top_level_keys(&text)?;
        let blank_line_style = crate::edit::uses_blank_line_style(&text, &top_level_keys);

        let (expanded, aliases) = pnpm_yaml_document_sync::ScalarAliases::expand(&text)
            .map_err(<serde_saphyr::Error as serde::de::Error>::custom)
            .map_err(Box::new)?;

        Ok(Self {
            sections,
            has_bom,
            text: expanded,
            aliases,
            keys: top_level_keys,
            blank_lines: blank_line_style,
            original: text,
        })
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn take_text(&mut self) -> String {
        std::mem::take(&mut self.text)
    }

    pub(crate) fn set_text(&mut self, text: String) {
        self.text = text;
    }

    pub(crate) fn into_text(self) -> Result<String, Box<yamlpatch::Error>> {
        let mut text = self.aliases.restore(&self.text)?;
        if text != self.original {
            text = crate::render::AddedQuotes::detect(&self.original).apply(text);
        }
        if self.has_bom {
            text.insert(0, '\u{feff}');
        }
        Ok(text)
    }
}
