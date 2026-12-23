//! Semver questions the audit asks of advisory ranges.

use pnpm_semver_increment::ParsedVersion;

use node_semver::{
    Range,
    Version,
};
use pnpm_registry::RangeSpecStyle;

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

/// The lowest `>=V` range that excludes every `||` branch of
/// `vulnerable_range`, or `None` if any branch has no upper bound.
///
/// The token scan is checked against the parsed range, which audit matches
/// with: the parser keeps adjacent comparators that do not intersect as
/// separate alternatives, so `<1.0.0 >=2.0.0 <4.0.0` still matches 2.x.
pub(crate) fn infer_patched_versions(vulnerable_range: &str) -> Option<String> {
    let highest = vulnerable_range
        .split("||")
        .map(first_version_above_branch)
        .try_fold(None, |highest, fixed| Some(highest.max(Some(fixed?))))??;
    let patched = format!(">={highest}");
    let vulnerable = vulnerable_range.parse::<Range>().ok()?;
    (!vulnerable.allows_any(&patched.parse::<Range>().ok()?)).then_some(patched)
}

/// The first version above everything `branch` matches: the tightest of
/// its upper bounds, or `None` if it has none.
fn first_version_above_branch(branch: &str) -> Option<Version> {
    let tokens = branch.split_whitespace().collect::<Vec<_>>();
    tokens
        .iter()
        .enumerate()
        .filter_map(|(index, token)| {
            first_version_above_bound(token, tokens.get(index + 1).copied())
        })
        .min()
}

/// The first version above the upper bound that `token` starts, if any.
/// `next` is the token after it, which holds the version of a spaced
/// operator and of a hyphen range's inclusive upper end.
fn first_version_above_bound(token: &str, next: Option<&str>) -> Option<Version> {
    let (inclusive, version) = match token {
        "-" | "<=" => (true, next?),
        "<" => (false, next?),
        _ => match token.strip_prefix("<=") {
            Some(version) => (true, version),
            None => (false, token.strip_prefix('<')?),
        },
    };
    let version = version.parse::<ParsedVersion>().ok()?;
    Some(if inclusive {
        first_version_above_inclusive_bound(&version)
    } else {
        version.version().clone()
    })
}

/// A prerelease bound excludes its own stable release, so that release
/// is the first fixed version; a stable bound needs the next patch.
fn first_version_above_inclusive_bound(version: &ParsedVersion) -> Version {
    let release = version.version();
    if release.pre_release.is_empty() {
        version.next_patch()
    } else {
        Version::new(release.major, release.minor, release.patch)
    }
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
