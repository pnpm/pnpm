//! The lockfile's `overrides` against the current config. A local path
//! override matches any spelling of the same location.

use super::StalenessReason;
use crate::Lockfile;
use pnpm_local_spec::LocalSpec;
use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    path::Path,
};

pub(super) fn check_overrides(
    lockfile: &Lockfile,
    config_overrides: Option<&HashMap<String, String>>,
) -> Result<(), StalenessReason> {
    let lockfile_overrides: BTreeMap<String, String> = lockfile.overrides
        .as_ref()
        .map(|map| {
            map.iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    let config_overrides: BTreeMap<String, String> = config_overrides
        .into_iter()
        .flatten()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if !overrides_are_equivalent(&lockfile_overrides, &config_overrides) {
        return Err(StalenessReason::OverridesChanged {
            lockfile: lockfile_overrides,
            config: config_overrides,
        });
    }
    Ok(())
}

fn overrides_are_equivalent(
    lockfile_overrides: &BTreeMap<String, String>,
    config_overrides: &BTreeMap<String, String>,
) -> bool {
    lockfile_overrides.len() == config_overrides.len()
        && lockfile_overrides
            .iter()
            .zip(config_overrides)
            .all(|((lockfile_selector, lockfile_value), (config_selector, config_value))| {
                lockfile_selector == config_selector
                    && override_values_are_equivalent(lockfile_value, config_value)
            })
}

/// Two spellings of a local path override are equivalent when they name
/// the same location once lexically normalized, as the install resolves
/// them. Both are written relative to the same directory, so they are
/// anchored at an empty base, which keeps a relative path relative.
fn override_values_are_equivalent(lockfile_value: &str, config_value: &str) -> bool {
    lockfile_value == config_value
        || local_override_target(lockfile_value)
            .is_some_and(|target| local_override_target(config_value) == Some(target))
}

fn local_override_target(value: &str) -> Option<LocalSpec> {
    let base_dir = Path::new("");
    LocalSpec::parse_filesystem(value, base_dir)
        .or_else(|| LocalSpec::parse_workspace_path(value, base_dir))
}
