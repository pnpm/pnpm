use pnpm_config::Config;
use pnpm_deps_path::index_of_dep_path_suffix;
use pnpm_lockfile::{
    Lockfile,
    name_version_from_package_key,
};
use pnpm_patching::CalcPatchHashError;
use std::collections::{
    BTreeMap,
    HashSet,
};

/// Compute the lockfile's expected `patchedDependencies` hashes, skipping
/// `configDependencies` patches whose package is neither already recorded in
/// `lockfile.patched_dependencies` nor present in `lockfile.packages`.
pub(crate) fn lockfile_patched_dependency_hashes(
    config: &Config,
    lockfile: &Lockfile,
) -> Result<Option<BTreeMap<String, String>>, CalcPatchHashError> {
    let has_config_deps = config.workspace_includes
        .as_ref()
        .is_some_and(|includes| includes.packages().next().is_some());
    if !has_config_deps {
        return config.patched_dependency_hashes();
    }

    let installed_names = installed_package_names(lockfile);
    config.patched_dependency_hashes_matching(|key| {
        lockfile.patched_dependencies
            .as_ref()
            .is_some_and(|recorded| recorded.contains_key(key))
            || installed_names.contains(patch_key_package_name(key))
    })
}

/// Remove unused `configDependencies` patch hashes from `lockfile.patched_dependencies`
/// while retaining all local patches and any `configDependencies` patches that
/// actually applied to a snapshot in `lockfile.snapshots`.
pub(crate) fn filter_unused_config_dep_patches(config: &Config, lockfile: &mut Lockfile) {
    let has_config_deps = config.workspace_includes
        .as_ref()
        .is_some_and(|includes| includes.packages().next().is_some());
    if !has_config_deps {
        return;
    }
    let applied_hashes = collect_applied_patch_hashes(lockfile);
    let Some(recorded) = lockfile.patched_dependencies.as_mut() else {
        return;
    };
    recorded.retain(|key, hash| {
        !config.is_config_dependency_patch_key(key) || applied_hashes.contains(hash.as_str())
    });
    if recorded.is_empty() {
        lockfile.patched_dependencies = None;
    }
}

fn installed_package_names(lockfile: &Lockfile) -> HashSet<String> {
    let Some(packages) = lockfile.packages.as_ref() else {
        return HashSet::new();
    };
    packages
        .keys()
        .map(|key| name_version_from_package_key(key, Some(packages)).0)
        .collect()
}

fn patch_key_package_name(key: &str) -> &str {
    pnpm_patching::parse_key(key).name.unwrap_or(key)
}

fn collect_applied_patch_hashes(lockfile: &Lockfile) -> HashSet<String> {
    let Some(snapshots) = lockfile.snapshots.as_ref() else {
        return HashSet::new();
    };
    let mut hashes = HashSet::new();
    for key in snapshots.keys() {
        let rendered = key.to_string();
        let suffix = index_of_dep_path_suffix(&rendered);
        let Some(start) = suffix.patch_hash_index else {
            continue;
        };
        if let Some(hash) = rendered[start..]
            .strip_prefix("(patch_hash=")
            .and_then(|rest| rest.split(')').next())
        {
            hashes.insert(hash.to_string());
        }
    }
    hashes
}

#[cfg(test)]
mod tests;
