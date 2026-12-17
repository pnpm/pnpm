//! The config-key `types` registry and the file-routing predicates the
//! `pnpm config` command builds on.
//!
//! Contents:
//! - type membership and `Number` coercion queries derived from
//!   [`WorkspaceSettings`] and [`MachineSettings`].
//! - [`is_ini_config_key`] / [`is_config_file_key`] / [`is_never_a_file_setting`].

pub use routing::{
    is_config_file_key,
    is_ini_config_key,
    is_never_a_file_setting,
};

use crate::{
    MachineSettings,
    WorkspaceSettings,
    naming_cases::to_kebab_case,
    workspace_yaml::serialized_field_keys,
};
use serde::de::DeserializeOwned;
use std::{
    collections::HashSet,
    sync::OnceLock,
};

fn is_scalar_type_field<Settings: DeserializeOwned>(camel_key: &str) -> bool {
    let object = serde_json::Value::Object(serde_json::Map::from_iter([(
        camel_key.to_string(),
        serde_json::Value::Object(serde_json::Map::new()),
    )]));
    if serde_json::from_value::<Settings>(object).is_err() {
        return true;
    }
    let string = serde_json::Value::Object(serde_json::Map::from_iter([(
        camel_key.to_string(),
        serde_json::Value::String("x".to_string()),
    )]));
    serde_json::from_value::<Settings>(string).is_ok()
}
fn is_numeric_field<Settings: DeserializeOwned>(camel_key: &str) -> bool {
    let number = serde_json::Value::Object(serde_json::Map::from_iter([(
        camel_key.to_string(),
        serde_json::Value::Number(1.into()),
    )]));
    let object = serde_json::Value::Object(serde_json::Map::from_iter([(
        camel_key.to_string(),
        serde_json::Value::Object(serde_json::Map::new()),
    )]));
    serde_json::from_value::<Settings>(number).is_ok()
        && serde_json::from_value::<Settings>(object).is_err()
}

fn numeric_type_keys() -> &'static HashSet<String> {
    static SET: OnceLock<HashSet<String>> = OnceLock::new();
    SET.get_or_init(|| {
        let workspace_numeric = serialized_field_keys(&WorkspaceSettings::default())
            .into_iter()
            .filter(|key| is_numeric_field::<WorkspaceSettings>(key));
        let machine_numeric = MachineSettings::keys()
            .iter()
            .filter(|key| is_numeric_field::<MachineSettings>(key))
            .cloned();
        workspace_numeric
            .chain(machine_numeric)
            .map(|key| to_kebab_case(&key))
            .collect()
    })
}

fn all_type_keys() -> &'static HashSet<String> {
    static SET: OnceLock<HashSet<String>> = OnceLock::new();
    SET.get_or_init(|| {
        let workspace_scalar = serialized_field_keys(&WorkspaceSettings::default())
            .into_iter()
            .filter(|key| is_scalar_type_field::<WorkspaceSettings>(key));
        let machine_scalar = MachineSettings::keys()
            .iter()
            .filter(|key| is_scalar_type_field::<MachineSettings>(key))
            .cloned();
        workspace_scalar
            .chain(machine_scalar)
            .map(|key| to_kebab_case(&key))
            .chain(routing::NPM_AUTH_SETTINGS.iter().map(|key| (*key).to_string()))
            .collect()
    })
}

/// Whether `kebab_key` is a known config key.
#[must_use]
pub fn is_type_key(kebab_key: &str) -> bool {
    all_type_keys().contains(kebab_key)
}

/// Whether the type of `kebab_key` accepts a number, i.e. a string value
/// should be coerced to a number.
#[must_use]
pub fn type_includes_number(kebab_key: &str) -> bool {
    numeric_type_keys().contains(kebab_key)
}

#[cfg(test)]
mod tests;

mod routing;
