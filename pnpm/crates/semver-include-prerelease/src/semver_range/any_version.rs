//! Detects the any-version range the way JS `semver` loose mode does.

use node_semver::{
    MAX_LENGTH,
    MAX_SAFE_INTEGER,
};

use super::{
    collapse_whitespace,
    expand_comparator,
    expand_hyphen_range,
    glue_tilde_and_caret,
    is_semver_whitespace,
    partial::{
        FastToken,
        canonical_strict_comparator,
        classify_fast_token,
        strip_build_substrings,
        strip_gtlt_operator,
        trim_comparator_whitespace,
    },
};

/// Whether `range` resolves to the unbounded range, matching JS
/// `semver.validRange(range, /* loose */ true) === "*"`.
///
/// Loose mode discards the comparators it cannot parse, so a single
/// comparator set made only of any-version spellings (`*`, `x`, `>=0.0.0`,
/// an empty member) makes the whole union unbounded however its siblings
/// are spelled. This is the mode `version-selector-type` runs in, and so the
/// reading a version-selector classifier wants.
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
        .map(is_any_loose_branch)
        .collect::<Option<Vec<_>>>()
        .is_some_and(|branches| branches.contains(&true))
}

/// How loose mode reads one desugared comparator.
enum LooseComparator {
    Any,
    Bounded,
    /// Does not match the loose comparator grammar, so loose mode drops it.
    Dropped,
}

/// Whether every comparator loose mode keeps from `branch` is an any-version
/// comparator. `None` when a version exceeds [`MAX_SAFE_INTEGER`], which
/// makes JS reject the whole union.
fn is_any_loose_branch(branch: &str) -> Option<bool> {
    if branch.is_empty() {
        return Some(true);
    }
    let without_build = strip_build_substrings(branch);
    let after_hyphen = expand_hyphen_range(&without_build)?;
    let trimmed_ops = trim_comparator_whitespace(&after_hyphen);
    let expanded = glue_tilde_and_caret(&trimmed_ops)
        .split(' ')
        .map(expand_comparator)
        .collect::<Option<Vec<_>>>()?;
    let mut keeps_any = false;
    for comp in expanded
        .iter()
        .flat_map(|token| token.split(' '))
    {
        match classify_loose_comparator(comp)? {
            LooseComparator::Any => keeps_any = true,
            LooseComparator::Bounded => return check_no_overflow(&expanded),
            LooseComparator::Dropped => {}
        }
    }
    Some(keeps_any)
}

/// `Some(false)` for a branch already known to be bounded, or `None` when a
/// later comparator overflows.
fn check_no_overflow(expanded: &[String]) -> Option<bool> {
    expanded
        .iter()
        .flat_map(|token| token.split(' '))
        .map(classify_loose_comparator)
        .all(|kind| kind.is_some())
        .then_some(false)
}

/// `None` when the comparator matches the loose grammar but overflows.
fn classify_loose_comparator(comp: &str) -> Option<LooseComparator> {
    if comp.is_empty() || comp == ">=0.0.0" {
        return Some(LooseComparator::Any);
    }
    if canonical_strict_comparator(comp).is_some() {
        return Some(LooseComparator::Bounded);
    }
    let (_, after_op) = strip_gtlt_operator(comp);
    let after_shorthand = ["~>", "~", "^"]
        .into_iter()
        .find_map(|prefix| after_op.strip_prefix(prefix))
        .unwrap_or(after_op);
    let ver = after_shorthand.trim_start_matches(['v', '=', ' ']);
    let Some(numbers) = split_loose_partial_version(ver) else {
        return Some(LooseComparator::Dropped);
    };
    let overflows = ver.len() > MAX_LENGTH
        || numbers
            .iter()
            .any(|part| {
                part.parse::<u64>()
                    .map_or(true, |value| value > MAX_SAFE_INTEGER)
            });
    (!overflows).then_some(LooseComparator::Bounded)
}

/// Splits a loose partial version (`01`, `1.x`, `01.2.3beta`) and returns its
/// numeric components. Leading zeros are allowed, a wildcard ends the numeric
/// run, and only a full numeric triple may carry a prerelease or build.
fn split_loose_partial_version(ver: &str) -> Option<Vec<&str>> {
    let mut parts = ver.splitn(3, '.');
    let major = parts.next().filter(|major| is_digits(major))?;
    let Some(minor) = parts.next() else {
        return Some(vec![major]);
    };
    let patch_and_rest = parts.next();
    if is_wildcard(minor) {
        return patch_and_rest
            .is_none_or(is_wildcard)
            .then(|| vec![major]);
    }
    if !is_digits(minor) {
        return None;
    }
    match patch_and_rest {
        None => Some(vec![major, minor]),
        Some(rest) if is_wildcard(rest) => Some(vec![major, minor]),
        Some(rest) => {
            let patch_end = rest
                .bytes()
                .position(|byte| !byte.is_ascii_digit())
                .unwrap_or(rest.len());
            let (patch, suffix) = rest.split_at(patch_end);
            (is_digits(patch) && is_loose_version_suffix(suffix)).then(|| vec![major, minor, patch])
        }
    }
}

/// Whether `suffix` is a loose prerelease (its `-` optional) followed by an
/// optional `+build`.
fn is_loose_version_suffix(suffix: &str) -> bool {
    let (pre, build) = match suffix.split_once('+') {
        Some((pre, build)) => (pre, Some(build)),
        None => (suffix, None),
    };
    let pre_ok = pre.is_empty()
        || is_identifier_list(pre)
        || pre.strip_prefix('-').is_some_and(is_identifier_list);
    pre_ok && build.is_none_or(is_identifier_list)
}

fn is_identifier_list(list: &str) -> bool {
    list.split('.')
        .all(|ident| {
            !ident.is_empty()
                && ident
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

fn is_digits(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_wildcard(part: &str) -> bool {
    matches!(part, "x" | "X" | "*")
}
