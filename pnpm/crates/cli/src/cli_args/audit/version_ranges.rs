//! Semver questions the audit asks of advisory ranges.

use pnpm_semver_increment::ParsedVersion;

use super::{
    Range,
    RangeSpecStyle,
    Version,
};

pub(crate) fn satisfies_safe(version: &str, range: &str) -> bool {
    let Ok(version) = version.parse::<Version>() else { return false };
    let Ok(range) = range.parse::<Range>() else { return false };
    satisfies_including_prerelease(&version, &range)
}

pub(crate) fn satisfies_including_prerelease(version: &Version, range: &Range) -> bool {
    if version.satisfies(range) {
        return true;
    }
    range
        .to_string()
        .split("||")
        .any(|comparators| {
            comparators.split_whitespace().all(|comparator| comparator_matches(version, comparator))
        })
}

pub(crate) fn comparator_matches(version: &Version, comparator: &str) -> bool {
    if comparator == "*" {
        return true;
    }
    let (operator, wanted) = comparator_operator_and_version(comparator);
    let Ok(wanted) = wanted.parse::<Version>() else { return false };
    match operator {
        ">" => version > &wanted,
        ">=" => version >= &wanted,
        "<" => version < &wanted,
        "<=" => version <= &wanted,
        _ => version == &wanted,
    }
}

pub(crate) fn comparator_operator_and_version(comparator: &str) -> (&str, &str) {
    for operator in [">=", "<=", ">", "<", "=", "^", "~"] {
        if let Some(version) = comparator.strip_prefix(operator) {
            return (operator, version.trim());
        }
    }
    ("", comparator.trim())
}

pub(crate) fn infer_patched_versions(vulnerable_range: &str) -> Option<String> {
    let (operator, version) = last_upper_bound(vulnerable_range.trim())?;
    let version = version.parse::<ParsedVersion>().ok()?;
    match operator {
        "<" => Some(format!(">={}", version.version())),
        "<=" => Some(format!(">={}", first_fixed_version(&version))),
        _ => None,
    }
}

/// The first version outside an inclusive upper bound. A stable bound
/// needs the next patch; a prerelease bound is already fixed by its own
/// stable release (`1.0.0 - 2.0.0-rc.1` leaves `2.0.0` safe), so the
/// release itself is the first fixed version, not the next patch.
fn first_fixed_version(version: &ParsedVersion) -> Version {
    let release = version.version();
    if release.pre_release.is_empty() {
        version.next_patch()
    } else {
        Version::new(release.major, release.minor, release.patch)
    }
}

pub(crate) fn last_upper_bound(input: &str) -> Option<(&str, &str)> {
    let mut parts = input.split_whitespace().collect::<Vec<_>>();
    let last = parts.pop()?;
    if let Some(version) = last.strip_prefix("<=") {
        return Some(("<=", version.trim()));
    }
    if let Some(version) = last.strip_prefix('<') {
        return Some(("<", version.trim()));
    }
    // A hyphen range ends in its inclusive upper bound: `1.0.0 - 2.0.0`
    // is vulnerable through 2.0.0, so the first fixed version is the next
    // patch, the same inference the `<=` arm makes.
    if parts.last() == Some(&"-") {
        return Some(("<=", last));
    }
    let operator = parts.pop()?;
    matches!(operator, "<" | "<=").then_some((operator, last))
}

/// The minimum patched version saved with the operator of `style`, mirroring
/// pnpm's `patchedRangeForStyle`: `^X.Y.Z` (the default) keeps the resolver
/// within the same major the user pinned to, where a bare `>=X.Y.Z` could
/// silently promote a dep to a later breaking major. `patched` is always
/// pacquet's inferred `>=V` form, so its minimum is the version after `>=`.
pub(crate) fn patched_range_for_style(patched: &str, style: RangeSpecStyle) -> String {
    patched
        .strip_prefix(">=")
        .map(str::trim)
        .map(str::parse::<Version>)
        .and_then(Result::ok)
        .map(|version| format!("{}{version}", style.range_prefix()))
        .unwrap_or_else(|| patched.to_string())
}

pub(crate) fn is_range_subset(sub: &str, dom: &str) -> bool {
    let sub = sub.trim();
    let dom = dom.trim();
    if sub.is_empty() || dom.is_empty() {
        return false;
    }
    pnpm_semver_include_prerelease::is_semver_subset(sub, dom)
}

pub(crate) fn min_version_from_range(range_str: &str) -> Option<Version> {
    range_str
        .trim()
        .parse::<Range>()
        .ok()
        .and_then(|r| r.min_version())
        .or_else(|| range_str.trim().parse::<Version>().ok())
}
