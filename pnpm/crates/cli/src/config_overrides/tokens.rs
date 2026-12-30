pub(super) fn verify_deps_env_is_set() -> bool {
    ["PNPM_CONFIG_VERIFY_DEPS_BEFORE_RUN", pnpm_executor::VERIFY_DEPS_BEFORE_RUN_ENV]
        .iter()
        .map(std::env::var)
        .any(|variable| variable.is_ok())
}

pub(super) fn scoped_registry_key(key: &str) -> Option<&str> {
    key.strip_suffix(":registry")
        .filter(|scope| scope.starts_with('@'))
        .filter(|scope| scope.len() > 1)
        .filter(|scope| !scope.contains('/'))
}

pub(super) fn parse_enum<Value: serde::de::DeserializeOwned>(value: String) -> Option<Value> {
    serde_json::from_value(serde_json::Value::String(value)).ok()
}

/// A setting whose type is a boolean or a keyword, from either spelling.
pub(super) fn parse_bool_or_enum<Value: serde::de::DeserializeOwned>(value: &str) -> Option<Value> {
    match parse_bool(value) {
        Some(boolean) => serde_json::from_value(serde_json::Value::Bool(boolean)).ok(),
        None => parse_enum(value.to_owned()),
    }
}

/// An enum setting's kebab-case spelling, for [`Config::explicit_settings`](pnpm_config::Config::explicit_settings),
/// the form the config files and `pnpm config get` use.
pub(super) fn setting_value<Value: serde::Serialize>(value: Value) -> serde_json::Value {
    serde_json::to_value(value).unwrap_or(serde_json::Value::Null)
}

pub(crate) fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}
