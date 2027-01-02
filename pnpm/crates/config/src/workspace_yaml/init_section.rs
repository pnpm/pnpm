use super::{
    overlay_some,
    settings::WorkspaceSettings,
};
use crate::InitType;
use serde::{
    Deserialize,
    Serialize,
};
use serde_json::{
    Map,
    Value,
};

/// The path of each `init` field and the flat setting it stands for.
const FLAT_SETTINGS: &[(&[&str], &str)] = &[
    (&["type"], "initType"),
    (&["packageManager"], "initPackageManager"),
    (&["version"], "initVersion"),
    (&["license"], "initLicense"),
    (&["author", "name"], "initAuthorName"),
    (&["author", "email"], "initAuthorEmail"),
    (&["author", "url"], "initAuthorUrl"),
];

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

/// The parts of the `name <email> (url)` string `pnpm init` writes.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InitAuthorSettings {
    pub name: Option<String>,
    pub email: Option<String>,
    pub url: Option<String>,
}

impl WorkspaceSettings {
    /// Expand the grouped settings a hook changed into their flat settings, so
    /// that each one can be checked against the command line on its own.
    pub fn expand_grouped_settings_delta(delta: &mut Value) -> serde_json::Result<()> {
        Self::expand_release_policy_delta(delta)?;
        let Some(map) = delta.as_object_mut() else { return Ok(()) };
        Self::expand_virtual_store_delta(map)?;
        Self::expand_workspace_section_delta(map)?;
        Self::expand_lockfile_delta(map)?;
        Self::expand_init_delta(map)
    }

    pub(crate) fn flatten_grouped_settings(&mut self) {
        self.flatten_release_policies();
        self.flatten_virtual_store();
        self.flatten_workspace_section();
        self.flatten_lockfile();
        self.flatten_init();
    }

    fn expand_init_delta(map: &mut Map<String, Value>) -> serde_json::Result<()> {
        let Some(section) = map.remove("init") else { return Ok(()) };
        insert_section_nulls(map, &section, FLAT_SETTINGS);
        let mut settings = Self { init: serde_json::from_value(section)?, ..Self::default() };
        settings.flatten_init();
        crate::insert_set_fields(map, &settings);
        Ok(())
    }

    fn flatten_init(&mut self) {
        let Some(section) = self.init.take() else { return };
        overlay_some(&mut self.init_type, section.init_type);
        overlay_some(&mut self.init_package_manager, section.package_manager);
        overlay_some(&mut self.init_version, section.version);
        overlay_some(&mut self.init_license, section.license);
        let author = section.author.unwrap_or_default();
        overlay_some(&mut self.init_author_name, author.name);
        overlay_some(&mut self.init_author_email, author.email);
        overlay_some(&mut self.init_author_url, author.url);
    }
}

/// Reset the flat settings of the null fields in `section`. A null section keeps
/// the flat settings that the same hook set.
pub(super) fn insert_section_nulls(
    map: &mut Map<String, Value>,
    section: &Value,
    flat_settings: &[(&[&str], &str)],
) {
    for (path, flat_setting) in flat_settings {
        if section.is_null() {
            map.entry(*flat_setting).or_insert(Value::Null);
        } else if is_nulled(section, path) {
            map.insert((*flat_setting).to_owned(), Value::Null);
        }
    }
}

/// Whether the field at `path`, or an object that would hold it, is null.
fn is_nulled(section: &Value, path: &[&str]) -> bool {
    let mut value = section;
    for field in path {
        let Some(child) = value.get(field) else { return false };
        if child.is_null() {
            return true;
        }
        value = child;
    }
    false
}
