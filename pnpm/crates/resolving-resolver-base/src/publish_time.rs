//! Publication timestamps and release-age policy for dependency resolution.

pub use pnpm_time::parse_packument_timestamp;

use crate::ResolutionPolicyViolation;
use jiff::Timestamp;
use pnpm_lockfile::{
    LockfileResolution,
    PkgName,
};
use pnpm_version_policy::PackageVersionPolicy;

pub const MINIMUM_RELEASE_AGE_VIOLATION_CODE: &str = "MINIMUM_RELEASE_AGE_VIOLATION";

/// Resolver-time `minimumReleaseAge` check. Returns a violation entry
/// when the picked version's publish timestamp falls past the policy
/// cutoff and isn't excluded by name/version.
#[must_use]
pub fn detect_min_release_age_violation(
    name: &PkgName,
    version: &str,
    published_at: Option<&str>,
    resolution: &LockfileResolution,
    published_by: Option<Timestamp>,
    published_by_exclude: Option<&PackageVersionPolicy>,
) -> Option<ResolutionPolicyViolation> {
    let cutoff = published_by?;
    let timestamp = published_at?;
    if published_by_exclude.is_some_and(|policy| policy.matches_version(&name.to_string(), version))
    {
        return None;
    }
    let parsed = parse_packument_timestamp(timestamp)?;
    if parsed <= cutoff {
        return None;
    }
    Some(ResolutionPolicyViolation {
        name: name.clone(),
        version: version.to_string(),
        resolution: resolution.clone(),
        code: MINIMUM_RELEASE_AGE_VIOLATION_CODE,
        reason: format!(
            "was published at {timestamp}, within the minimumReleaseAge cutoff ({cutoff})",
            cutoff = pnpm_time::format_millis(cutoff),
        ),
    })
}

#[cfg(test)]
mod tests;
