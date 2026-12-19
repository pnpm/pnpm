use crate::types::PatchGroup;
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use serde::{
    Deserialize,
    Serialize,
};
use std::collections::{
    HashMap,
    HashSet,
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UnusedPatchPolicy {
    #[default]
    Error,
    Warn,
    Ignore,
    /// Remove the entry and its patch file.
    Prune,
}

/// Iterate every configured patch key in group order.
pub fn all_patch_keys<'a>(
    groups: impl IntoIterator<Item = &'a PatchGroup>,
) -> impl Iterator<Item = &'a str> {
    groups
        .into_iter()
        .flat_map(|group| {
            group.exact
                .values()
                .map(|info| info.key.as_str())
                .chain(group.range.iter().map(|item| item.patch.key.as_str()))
                .chain(group.all.iter().map(|info| info.key.as_str()))
        })
}

/// Raised when one or more configured patches were never applied
/// because no package matched their key.
#[derive(Debug, Display, Error, Diagnostic)]
#[display("The following patches were not used: {}", unused_patches.join(", "))]
#[diagnostic(
    code(ERR_PNPM_UNUSED_PATCH),
    help(
        r#"Either remove them from "patchedDependencies" or update them to match packages in your dependencies."#
    )
)]
pub struct UnusedPatchError {
    pub unused_patches: Vec<String>,
}

#[derive(Debug, Display, Clone, PartialEq, Eq)]
#[display("The following patches were not used: {}", unused_patches.join(", "))]
pub struct UnusedPatches {
    pub unused_patches: Vec<String>,
}

/// The unused patches whose [`UnusedPatchPolicy`] is not `Error`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UnusedPatchReport {
    pub warning: Option<UnusedPatches>,
    /// Keys whose policy is [`UnusedPatchPolicy::Prune`].
    pub prune: Vec<String>,
}

/// Check that every configured patch was applied at least once.
pub fn verify_patches<'a>(
    groups: impl IntoIterator<Item = &'a PatchGroup>,
    applied_patches: &HashSet<String, impl std::hash::BuildHasher>,
    allow_unused_patches: bool,
) -> Result<Option<UnusedPatches>, UnusedPatchError> {
    let default_policy =
        if allow_unused_patches { UnusedPatchPolicy::Warn } else { UnusedPatchPolicy::Error };
    verify_patches_with_policies(groups, applied_patches, default_policy, &HashMap::new())
        .map(|report| report.warning)
}

/// Check that every configured patch was applied at least once, respecting
/// per-key [`UnusedPatchPolicy`] overrides and the workspace default policy.
pub fn verify_patches_with_policies<'a>(
    groups: impl IntoIterator<Item = &'a PatchGroup>,
    applied_patches: &HashSet<String, impl std::hash::BuildHasher>,
    default_policy: UnusedPatchPolicy,
    per_key_policies: &HashMap<String, UnusedPatchPolicy>,
) -> Result<UnusedPatchReport, UnusedPatchError> {
    let mut errored = Vec::new();
    let mut warned = Vec::new();
    let mut prune = Vec::new();
    for key in all_patch_keys(groups) {
        if applied_patches.contains(key) {
            continue;
        }
        match per_key_policies
            .get(key)
            .copied()
            .unwrap_or(default_policy)
        {
            UnusedPatchPolicy::Error => errored.push(key.to_string()),
            UnusedPatchPolicy::Warn => warned.push(key.to_string()),
            UnusedPatchPolicy::Ignore => {}
            UnusedPatchPolicy::Prune => prune.push(key.to_string()),
        }
    }

    if !errored.is_empty() {
        return Err(UnusedPatchError { unused_patches: errored });
    }
    let warning = (!warned.is_empty()).then_some(UnusedPatches { unused_patches: warned });
    Ok(UnusedPatchReport { warning, prune })
}

#[cfg(test)]
mod tests;
