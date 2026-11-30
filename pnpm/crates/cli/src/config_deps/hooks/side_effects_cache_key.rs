use pnpm_config::Config;
use serde_json::{
    Map,
    Value,
};

/// The `sideEffectsCache.key` a hook returned when `--side-effects-cache` or
/// `--no-side-effects-cache` is on the command line. The flags decide only
/// whether the cache is read and written, so the hook's `key` still applies
/// after the flag drops the rest of the hook's `sideEffectsCache`.
pub(super) fn key_beside_cli_flag(config: &Config, delta: &Map<String, Value>) -> Option<Value> {
    if !config.cli_settings.contains("sideEffectsCache") {
        return None;
    }
    delta
        .get("sideEffectsCache")?
        .get("key")
        .cloned()
}

/// Put back the key [`key_beside_cli_flag`] kept, without `read` or
/// `write`, so the flag's values stand.
pub(super) fn restore_key(delta: &mut Map<String, Value>, key: Option<Value>) {
    if let Some(key) = key {
        delta.insert("sideEffectsCache".to_string(), serde_json::json!({ "key": key }));
    }
}
