//! Detects the any-version range JS `semver` normalizes to `*`.

use node_semver::MAX_LENGTH;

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
/// one. For the same reason a range that may hold a version JS rejects
/// outright, which invalidates the whole union, is not reported as unbounded.
#[must_use]
pub fn is_any_version_range(range: &str) -> bool {
    match classify_fast_token(range, is_semver_whitespace) {
        FastToken::Any => return true,
        FastToken::Direct => return false,
        FastToken::Reject | FastToken::Desugar => {}
    }
    if may_hold_a_rejected_version(range) {
        return false;
    }
    collapse_whitespace(range)
        .split("||")
        .map(|branch| branch.trim_matches(' '))
        .any(is_any_version_branch)
}

fn is_any_version_branch(branch: &str) -> bool {
    desugar_branch(branch, "").is_some_and(|comparators| comparators.iter().all(String::is_empty))
}

/// JavaScript's `Number.MAX_SAFE_INTEGER`. A component equal to it is
/// rejected too, since a caret, tilde, or x-range bound increments it.
const JS_MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// Whether `range` has a token longer than JS `semver` accepts for a version,
/// or a digit run at or above [`JS_MAX_SAFE_INTEGER`]. Over-approximates the
/// versions JS rejects.
fn may_hold_a_rejected_version(range: &str) -> bool {
    range
        .split(|ch| is_semver_whitespace(ch) || ch == '|')
        .any(|token| token.len() > MAX_LENGTH || has_unsafe_digit_run(token))
}

fn has_unsafe_digit_run(token: &str) -> bool {
    token
        .split(|ch: char| !ch.is_ascii_digit())
        .filter(|digits| !digits.is_empty())
        .any(|digits| {
            digits
                .parse::<u64>()
                .map(|value| value >= JS_MAX_SAFE_INTEGER)
                .unwrap_or(true)
        })
}
