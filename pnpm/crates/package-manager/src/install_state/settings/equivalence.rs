//! Recorded and current values that differ in form but mean the same setting.

use indexmap::IndexMap;
use pnpm_workspace_state::WorkspaceStateSettings;
use std::path::Path;

/// `enableGlobalVirtualStore` has no `?? default` coercion on pnpm's
/// read side, but its `undefined` default and an explicit `false` both
/// mean "global virtual store off". pnpm omits the key for the former
/// and records `false` only when CI forces it; pacquet omits both.
/// Normalize the absent and `false` forms before comparing so a
/// pnpm-written file (omitted or `false`) matches a pacquet install
/// with the store off, while a real `true`/`false` flip still trips.
pub(super) fn enable_global_virtual_store_match(
    state_value: Option<bool>,
    current_value: Option<bool>,
) -> bool {
    state_value.unwrap_or(false) == current_value.unwrap_or(false)
}

/// Pnpm writes `Some({})` for an empty `allowBuilds`; pacquet writes
/// `None` for the same effective value. Treat them as equivalent so
/// cross-package-manager state files don't trip the comparison.
pub(super) fn allow_builds_match(
    state_value: Option<&std::collections::BTreeMap<String, serde_json::Value>>,
    current_value: Option<&std::collections::BTreeMap<String, serde_json::Value>>,
) -> bool {
    match (state_value, current_value) {
        (None, None) => true,
        (Some(map), None) | (None, Some(map)) => map.is_empty(),
        (Some(state_map), Some(current_map)) => state_map == current_map,
    }
}

/// [`allow_builds_match`] after a `permissions.unused: prune` pass: the
/// recorded entries the pass provably dropped are missing from the live
/// map, so accept the difference when every missing entry is one the pass
/// drops and the surviving entries are unchanged.
pub(super) fn pruned_allow_builds_match(
    state_value: Option<&std::collections::BTreeMap<String, serde_json::Value>>,
    current_value: Option<&std::collections::BTreeMap<String, serde_json::Value>>,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> bool {
    let empty = std::collections::BTreeMap::new();
    let recorded = state_value.unwrap_or(&empty);
    let live = current_value.unwrap_or(&empty);
    live.iter()
        .all(|(key, value)| recorded.get(key) == Some(value))
        && recorded
            .iter()
            .all(|(key, value)| {
                live.contains_key(key) || pruned_permission_entry(key, value, resolved)
            })
}

/// [`pruned_allow_builds_match`] for the recorded `allowSkills`, whose
/// decisions have no placeholder form: any entry missing from the live
/// map whose package nothing resolves is explainable.
pub(super) fn pruned_allow_skills_match(
    state_value: Option<&std::collections::BTreeMap<String, serde_json::Value>>,
    current_value: Option<&std::collections::BTreeMap<String, serde_json::Value>>,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> bool {
    let empty = std::collections::BTreeMap::new();
    let recorded = state_value.unwrap_or(&empty);
    let live = current_value.unwrap_or(&empty);
    live.iter()
        .all(|(key, value)| recorded.get(key) == Some(value))
        && recorded
            .iter()
            .all(|(key, _)| live.contains_key(key) || pruned_permission_key(key, resolved))
}

/// Whether an entry missing from the live map is one a
/// `permissions.unused: prune` pass dropped: a decision whose package
/// `resolved` no longer records. Undecided `allowBuilds` placeholders
/// never reach the recorded map, so only a boolean entry is explainable
/// there.
fn pruned_permission_entry(
    key: &str,
    value: &serde_json::Value,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> bool {
    value.is_boolean() && pruned_permission_key(key, resolved)
}

fn pruned_permission_key(
    key: &str,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> bool {
    pnpm_workspace_manifest_writer::allow_build_key_package_name(key)
        .is_some_and(|name| !resolved.contains_key(name))
}

/// `packageExtensions` are compared as opaque `serde_json::Value`
/// trees so the workspace-state file written by either implementation
/// round-trips through the other. Empty maps are equivalent to absent,
/// pacquet's [`pnpm_config::WorkspaceSettings::apply_to`] already collapses
/// `packageExtensions: {}` to `None`, but pnpm may write `Some({})`
/// directly, and the workspace-state file is shared across the two.
pub(super) fn package_extensions_match(
    state_value: Option<&serde_json::Value>,
    current_value: Option<&serde_json::Value>,
) -> bool {
    fn is_empty(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Object(map) => map.is_empty(),
            serde_json::Value::Null => true,
            _ => false,
        }
    }
    match (state_value, current_value) {
        (None, None) => true,
        (Some(value), None) | (None, Some(value)) => is_empty(value),
        (Some(state_value), Some(current_value)) => state_value == current_value,
    }
}

/// pnpm v11 records each patch file resolved against the workspace
/// directory, `..` segments collapsed; pacquet records it as configured. Two
/// such paths match when they are the same path once joined to
/// `workspace_dir`, or when both resolve to the same real path. A `..` after a
/// symlink makes the lexical form name another file, so differing paths are
/// not compared lexically. An absent map names no patch, as an empty one does.
pub(super) fn patched_dependencies_match(
    recorded: &WorkspaceStateSettings,
    live: &WorkspaceStateSettings,
    workspace_dir: Option<&Path>,
) -> bool {
    match (&recorded.patched_dependencies, &live.patched_dependencies, workspace_dir) {
        (Some(recorded), Some(live), Some(workspace_dir)) => {
            recorded.len() == live.len()
                && recorded
                    .iter()
                    .all(|(selector, recorded_path)| {
                        live.get(selector)
                            .is_some_and(|live_path| {
                                same_file(
                                    &workspace_dir.join(recorded_path),
                                    &workspace_dir.join(live_path),
                                )
                            })
                    })
        }
        (recorded, live, _) => non_empty(recorded.as_ref()) == non_empty(live.as_ref()),
    }
}

fn same_file(left: &Path, right: &Path) -> bool {
    left == right
        || matches!(
            (std::fs::canonicalize(left), std::fs::canonicalize(right)),
            (Ok(left), Ok(right)) if left == right,
        )
}

fn non_empty(map: Option<&IndexMap<String, String>>) -> Option<&IndexMap<String, String>> {
    map.filter(|map| !map.is_empty())
}

/// Whether `referenceTime` moved to a time the recorded install did
/// not cover. A later time accepts every version the recorded install
/// accepted, so it needs no new install. An earlier time, a fixed time where
/// the recorded install used its own unknown clock, or the current time in
/// place of a recorded time that is still ahead of `now`, can reject some.
pub(super) fn reference_time_moved_back(
    recorded: Option<&str>,
    live: Option<&str>,
    now: jiff::Timestamp,
) -> bool {
    let parse = |value: &str| pnpm_time::parse_rfc3339(value).ok();
    match (recorded.map(parse), live.map(parse)) {
        (None, None) => false,
        (Some(Some(recorded)), None) => recorded > now,
        (Some(Some(recorded)), Some(Some(live))) => live < recorded,
        (None, Some(_)) | (Some(None), _) | (_, Some(None)) => true,
    }
}
