//! The INI string form of the values `pnpm config set` writes.

use super::ConfigError;
use serde_json::Value;

fn validate_ini_string(key: &str, value: &str) -> Result<(), ConfigError> {
    if has_control_char(key) || has_control_char(value) {
        return Err(ConfigError::SetIniControlCharacter);
    }
    Ok(())
}

pub(super) fn collect_ini_values(key: &str, value: &Value) -> Result<Vec<String>, ConfigError> {
    if let Value::Array(items) = value {
        let mut values = Vec::with_capacity(items.len());
        for item in items {
            let formatted = ini_value_string(item);
            validate_ini_string(key, &formatted)?;
            values.push(formatted);
        }
        return Ok(values);
    }
    let formatted = ini_value_string(value);
    validate_ini_string(key, &formatted)?;
    Ok(vec![formatted])
}

/// Whether `text` holds a control character. The INI writer splices `text`
/// into a single `key=value` line, so a control character would corrupt the
/// file; the values `config set` writes never legitimately contain one.
fn has_control_char(text: &str) -> bool {
    text.chars().any(char::is_control)
}

/// Render a JSON value as its INI string form. Auth values are strings; the
/// non-string forms (only reachable for keys that are not string-only) follow
/// the `ini` package's scalar stringification.
fn ini_value_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}
