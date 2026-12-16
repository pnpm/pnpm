use crate::{
    key::parse_key,
    types::{
        ExtendedPatchInfo,
        PatchGroupRangeItem,
        PatchGroupRecord,
    },
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_semver_include_prerelease::is_valid_semver_range;

/// Input to [`group_patched_dependencies`]: the
/// `pnpm.patchedDependencies` map after hashes have been computed.
///
/// One entry per `patchedDependencies` key. The config accepts either a
/// string hash (the historical shape) or a `{ hash, patchFilePath }`
/// object. Pacquet collapses both into the latter at config-load time,
/// so the grouper only sees the resolved shape.
#[derive(Debug, Clone)]
pub struct PatchInput {
    pub hash: String,
    pub patch_file_path: Option<std::path::PathBuf>,
}

/// A `patchedDependencies` entry that [`group_patched_dependencies`] rejects.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum GroupPatchedDependenciesError {
    /// The key's version segment is non-empty, not a valid semver version,
    /// and not a range npm's strict `semver.validRange` accepts.
    #[display("{non_semver_version} is not a valid semantic version range.")]
    #[diagnostic(code(ERR_PNPM_PATCH_NON_SEMVER_RANGE))]
    NonSemverRange { non_semver_version: String },

    /// Two keys spell the same exact version, such as `foo@1.2.3` and
    /// `foo@v1.2.3`.
    #[display("{first_key} and {second_key} both patch {name}@{version}.")]
    #[diagnostic(
        code(ERR_PNPM_PATCH_DUPLICATE_VERSION),
        help(r#"Remove one of them from "patchedDependencies""#)
    )]
    DuplicateVersion { name: String, version: String, first_key: String, second_key: String },
}

/// Bucketize `patchedDependencies` by package name and match flavor.
pub fn group_patched_dependencies<Iter>(
    entries: Iter,
) -> Result<PatchGroupRecord, GroupPatchedDependenciesError>
where
    Iter: IntoIterator<Item = (String, PatchInput)>,
{
    let mut result: PatchGroupRecord = PatchGroupRecord::new();
    for (key, info) in entries {
        add_entry(&mut result, key, info)?;
    }
    Ok(result)
}

fn add_entry(
    result: &mut PatchGroupRecord,
    key: String,
    info: PatchInput,
) -> Result<(), GroupPatchedDependenciesError> {
    let parsed = parse_key(&key);
    let extended = ExtendedPatchInfo {
        hash: info.hash,
        patch_file_path: info.patch_file_path,
        key: key.clone(),
    };
    match (parsed.name, parsed.version, parsed.non_semver_version) {
        (Some(name), Some(version), _) => add_exact(result, name, version, extended),
        (Some(name), None, Some(range)) => add_range(result, name.to_string(), range, extended),
        _ => {
            // A bare `name` key and a `name@*` key both target
            // `group.all`. This bare-name branch runs last, so a
            // bare `name` overwrites whatever `name@*` set.
            result.entry(key).or_default().all = Some(extended);
            Ok(())
        }
    }
}

fn add_exact(
    result: &mut PatchGroupRecord,
    name: &str,
    version: &str,
    patch: ExtendedPatchInfo,
) -> Result<(), GroupPatchedDependenciesError> {
    let group = result.entry(name.to_string()).or_default();
    if let Some(first) = group.exact.get(version) {
        return Err(GroupPatchedDependenciesError::DuplicateVersion {
            name: name.to_string(),
            version: version.to_string(),
            first_key: first.key.clone(),
            second_key: patch.key,
        });
    }
    group.exact.insert(version.to_string(), patch);
    Ok(())
}

fn add_range(
    result: &mut PatchGroupRecord,
    name: String,
    range: &str,
    patch: ExtendedPatchInfo,
) -> Result<(), GroupPatchedDependenciesError> {
    if !is_valid_semver_range(range) {
        return Err(GroupPatchedDependenciesError::NonSemverRange {
            non_semver_version: range.to_string(),
        });
    }
    let group = result.entry(name).or_default();
    if range.trim() == "*" {
        group.all = Some(patch);
    } else {
        group.range.push(PatchGroupRangeItem { version: range.to_string(), patch });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
