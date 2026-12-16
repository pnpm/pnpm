use crate::{
    key::exact_version_key,
    types::{
        ExtendedPatchInfo,
        PatchGroupRecord,
    },
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use node_semver::Version;
use pnpm_semver_include_prerelease::parse_strict_semver_range;

/// Raised when a `name@version` pair satisfies more than one
/// configured version range. The user must add an exact-version
/// entry to break the tie. Surfaces as `ERR_PNPM_PATCH_KEY_CONFLICT`.
#[derive(Debug, Display, Error, Diagnostic)]
#[display(
    "Unable to choose between {n_satisfied} version ranges to patch {pkg_name}@{pkg_version}: {ranges}",
    n_satisfied = satisfied_versions.len(),
    ranges = satisfied_versions.join(", "),
)]
#[diagnostic(
    code(ERR_PNPM_PATCH_KEY_CONFLICT),
    help("Explicitly set the exact version ({pkg_name}@{pkg_version}) to resolve conflict")
)]
pub struct PatchKeyConflictError {
    pub pkg_name: String,
    pub pkg_version: String,
    pub satisfied_versions: Vec<String>,
}

/// Look up the patch (if any) that applies to `pkg_name@pkg_version`.
///
/// Match precedence:
///
/// 1. exact version (`exact[pkg_version]`)
/// 2. unique satisfying range (error if more than one)
/// 3. wildcard (`all`)
///
/// Ranges are read with npm's strict parser. A range it rejects matches
/// nothing.
pub fn get_patch_info<'a>(
    patch_file_groups: Option<&'a PatchGroupRecord>,
    pkg_name: &str,
    pkg_version: &str,
) -> Result<Option<&'a ExtendedPatchInfo>, PatchKeyConflictError> {
    let Some(groups) = patch_file_groups else {
        return Ok(None);
    };
    let Some(group) = groups.get(pkg_name) else {
        return Ok(None);
    };

    if let Some(exact) = group.exact.get(exact_version_key(pkg_version).unwrap_or(pkg_version)) {
        return Ok(Some(exact));
    }

    let Ok(parsed_version) = Version::parse(pkg_version) else {
        // Non-semver target version: only exact-string and wildcard
        // can match. `pkg_version` already missed the exact bucket
        // above, so fall through to `all`.
        return Ok(group.all.as_ref());
    };

    let satisfied: Vec<&'a crate::types::PatchGroupRangeItem> = group.range
        .iter()
        .filter(|item| {
            parse_strict_semver_range(&item.version)
                .is_some_and(|range| range.satisfies(&parsed_version))
        })
        .collect();

    if satisfied.len() > 1 {
        return Err(PatchKeyConflictError {
            pkg_name: pkg_name.to_string(),
            pkg_version: pkg_version.to_string(),
            satisfied_versions: satisfied
                .iter()
                .map(|item| item.version.clone())
                .collect(),
        });
    }
    if let [only] = satisfied.as_slice() {
        return Ok(Some(&only.patch));
    }

    Ok(group.all.as_ref())
}

#[cfg(test)]
mod tests;
