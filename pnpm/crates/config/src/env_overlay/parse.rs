//! Turn one setting's string value into the typed field it fills.

use serde::de::DeserializeOwned;

/// Parse `value` as JSON. Returns `None` on parse failure so the
/// caller falls through to its default (skip the field).
pub(super) fn parse_json<Target: DeserializeOwned>(value: &str) -> Option<Target> {
    serde_json::from_str(value).ok()
}

/// Parse `value` as JSON; if that fails, retry with `value` wrapped as
/// a JSON string. Used for enum fields whose serde representation is a
/// bare identifier (`hoisted`, `warn-only`, `no-downgrade`, ...), the
/// raw env var value isn't valid JSON on its own but becomes valid
/// once quoted.
pub(super) fn parse_json_or_string<Target: DeserializeOwned>(value: &str) -> Option<Target> {
    parse_json(value)
        .or_else(|| {
            let quoted = serde_json::to_string(value).ok()?;
            parse_json(&quoted)
        })
}

/// Parse a `hoist_pattern` / `public_hoist_pattern` env var into the list
/// that fills the tri-state `Option<Option<Vec<String>>>` field of
/// [`WorkspaceSettings`](crate::WorkspaceSettings), or `None` when the
/// value is not a JSON array, which leaves the config default.
///
/// Env vars cannot express the "explicit null disable" state that yaml
/// supports: an array-schema env var is JSON-parsed and then required to
/// be an array, so `PNPM_CONFIG_HOIST_PATTERN=null` fails the array check
/// and is silently dropped. The tri-state's `Some(None)` branch stays
/// reachable through yaml only.
pub(super) fn parse_tri_array(value: &str) -> Option<Vec<String>> {
    parse_json::<Vec<String>>(value)
}
