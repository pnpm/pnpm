//! Checks `pnpm config set` runs on a key and its value before writing them.

use super::{
    ConfigError,
    YamlConfigTarget,
    config_types,
    naming_cases,
    refused_keys,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config::is_writable_global_store_dir;
use serde_json::Value;

/// Refuse to write a key whose value lasts one invocation. Every loader
/// ignores it in a file, so writing it would only mislead. Removing one stays
/// allowed, since a hand-edited file may already carry it.
pub(super) fn reject_never_a_file_setting(key: &str) -> Result<(), ConfigError> {
    let kebab = naming_cases::to_kebab_case(key);
    if config_types::is_never_a_file_setting(&kebab) {
        return Err(ConfigError::SetNotAFileSetting {
            hint: refused_keys::where_refused_key_belongs(&naming_cases::to_camel_case(&kebab)),
            key: kebab,
        });
    }
    Ok(())
}

/// `pnpm config set --global` was given a relative `storeDir`, which the
/// load of the global `config.yaml` would reject.
#[derive(Debug, Display, Error, Diagnostic)]
#[display("The global storeDir cannot be the relative path {value:?}")]
#[diagnostic(
    code(ERR_PNPM_RELATIVE_STORE_DIR),
    help("Set it to an absolute path or to a path that starts with ~/.")
)]
pub struct RelativeGlobalStoreDirError {
    value: String,
}

/// Refuse to write `value` as the global `storeDir` when it is relative. The
/// YAML reader reads a number or a boolean as its text, so those are checked
/// as text too.
pub(super) fn reject_relative_global_store_dir(
    camel_key: &str,
    value: &Value,
    target: YamlConfigTarget,
) -> Result<(), RelativeGlobalStoreDirError> {
    if target != YamlConfigTarget::Global || camel_key != "storeDir" {
        return Ok(());
    }
    let store_dir = match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => return Ok(()),
    };
    if is_writable_global_store_dir(&store_dir) {
        return Ok(());
    }
    Err(RelativeGlobalStoreDirError { value: store_dir })
}
