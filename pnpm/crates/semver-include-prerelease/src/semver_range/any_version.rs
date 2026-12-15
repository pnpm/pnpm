//! Detects the any-version range JS `semver` normalizes to `*`.

use super::{
    collapse_whitespace,
    desugar_branch,
    is_semver_whitespace,
    partial::{
        FastToken,
        classify_fast_token,
    },
};

/// Whether `range` resolves to the unbounded range, matching JS
/// `semver.validRange(range, /* loose */ true) === "*"`.
///
/// One comparator set whose comparators all desugar to the unbounded
/// comparator makes the whole union unbounded, however its siblings are
/// spelled. This is the mode `version-selector-type` runs in, and so the
/// reading a version-selector classifier wants.
///
/// A non-empty comparator set is read strictly: a set holding a comparator
/// that only loose mode accepts or drops is not reported as unbounded. That
/// errs toward keeping the range as written, never toward widening a bounded
/// one.
#[must_use]
pub fn is_any_version_range(range: &str) -> bool {
    match classify_fast_token(range, is_semver_whitespace) {
        FastToken::Any => return true,
        FastToken::Direct => return false,
        FastToken::Reject | FastToken::Desugar => {}
    }
    collapse_whitespace(range)
        .split("||")
        .map(|branch| branch.trim_matches(' '))
        .any(is_any_version_branch)
}

fn is_any_version_branch(branch: &str) -> bool {
    desugar_branch(branch).is_some_and(|comparators| comparators.iter().all(String::is_empty))
}
