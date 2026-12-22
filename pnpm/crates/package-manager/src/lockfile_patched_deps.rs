use pnpm_config::Config;
use pnpm_lockfile::{
    Lockfile,
    applied_patch_keys,
};
use pnpm_patching::{
    CalcPatchHashError,
    PatchInput,
    UnusedPatchPolicy,
    group_patched_dependencies,
};
use std::collections::{
    BTreeMap,
    HashSet,
};

/// Compute the lockfile's expected `patchedDependencies` hashes, skipping
/// `configDependencies` patches whose `unused` policy is `ignore` or `prune`
/// and that do not apply to any snapshot in `lockfile`. Such a patch cannot be
/// pruned from the package that ships it, so `prune` leaves it out the way
/// `ignore` does.
pub(crate) fn lockfile_patched_dependency_hashes(
    config: &Config,
    lockfile: &Lockfile,
) -> Result<Option<BTreeMap<String, String>>, CalcPatchHashError> {
    let config_dep_keys = config.config_dependency_patch_keys();
    if config_dep_keys.is_empty() {
        return config.patched_dependency_hashes();
    }
    let applied = select_applied_config_dep_keys(config, lockfile);
    config.patched_dependency_hashes_matching(|key| {
        !is_ignored_when_unused(config, key)
            || applied
                .as_ref()
                .is_none_or(|set| set.contains(key))
            || lockfile.patched_dependencies
                .as_ref()
                .is_some_and(|recorded| recorded.contains_key(key))
    })
}

/// Remove unused `unused: ignore` or `unused: prune` `configDependencies` patch hashes from
/// `lockfile.patched_dependencies` while retaining all local patches and any
/// `configDependencies` patches that actually apply to `lockfile.snapshots`.
pub(crate) fn filter_unused_config_dep_patches(config: &Config, lockfile: &mut Lockfile) {
    let config_dep_keys = config.config_dependency_patch_keys();
    if config_dep_keys.is_empty() {
        return;
    }
    let Some(applied) = select_applied_config_dep_keys(config, lockfile) else {
        return;
    };
    let Some(recorded) = lockfile.patched_dependencies.as_mut() else {
        return;
    };
    recorded.retain(|key, _| {
        !config_dep_keys.contains(key)
            || !is_ignored_when_unused(config, key)
            || applied.contains(key)
    });
    if recorded.is_empty() {
        lockfile.patched_dependencies = None;
    }
}

fn is_ignored_when_unused(config: &Config, key: &str) -> bool {
    matches!(
        config.unused_patch_policy_of(key),
        UnusedPatchPolicy::Ignore | UnusedPatchPolicy::Prune,
    )
}

fn select_applied_config_dep_keys(config: &Config, lockfile: &Lockfile) -> Option<HashSet<String>> {
    let keys: Vec<String> = if let Some(raw) = config.patched_dependencies.as_ref() {
        raw.keys().cloned().collect()
    } else if let Some(recorded) = lockfile.patched_dependencies.as_ref() {
        recorded.keys().cloned().collect()
    } else {
        return Some(HashSet::new());
    };
    let groups = group_patched_dependencies(
        keys.into_iter()
            .map(|key| (key, PatchInput { hash: String::new(), patch_file_path: None })),
    )
    .ok()?;
    let applied = applied_patch_keys(lockfile, &groups)?;
    Some(
        applied
            .into_iter()
            .map(str::to_string)
            .collect(),
    )
}

#[cfg(test)]
mod tests;
