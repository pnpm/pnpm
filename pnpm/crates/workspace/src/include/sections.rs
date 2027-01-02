//! The settings that group flat settings as fields, and the flat settings a
//! section's value defines.

use super::SettingSlot;
use yaml_serde::Value;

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

/// The path of each field in the `scripts` section, with the flat setting it
/// groups.
pub const SCRIPTS_FIELD_ALIASES: [(&[&str], &str); 7] = [
    (&["concurrency"], "workspaceConcurrency"),
    (&["required"], "requiredScripts"),
    (&["prePost"], "enablePrePostScripts"),
    (&["shell"], "scriptShell"),
    (&["shellEmulator"], "shellEmulator"),
    (&["nodeOptions"], "nodeOptions"),
    (&["verifyDeps"], "verifyDepsBeforeRun"),
];

/// Whether an explicit `null` clears an inherited value of the flat setting
/// `name`, one that [`SCRIPTS_FIELD_ALIASES`] groups. A `null` for any other
/// field of that section is the same as leaving it out.
#[must_use]
pub fn is_cleared_by_null(name: &str) -> bool {
    matches!(name, "scriptShell" | "nodeOptions")
}

pub(super) fn add_scripts_slots(slots: &mut Vec<SettingSlot>, section: &Value) {
    for (path, alias) in SCRIPTS_FIELD_ALIASES {
        let is_cleared = is_cleared_by_null(alias)
            && section
                .get(path[0])
                .is_some_and(Value::is_null);
        if is_cleared || defines_nested_field(section, path, "") {
            slots.push(SettingSlot::Setting(alias.to_owned()));
        }
    }
}

/// Adds the flat setting of each field the section defines. A scalar in the
/// place of a mapping stands for `scalar_field`.
pub(super) fn add_section_slots(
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
