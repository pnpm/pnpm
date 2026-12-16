use super::is_semver_subset;

#[test]
fn exact_and_tilde_ranges_are_subsets_of_enclosing_caret_range() {
    assert!(is_semver_subset("1.0.0", "^1.0.0"));
    assert!(!is_semver_subset("^1.0.0", "1.0.0"));
    assert!(is_semver_subset("~1.2.0", "^1.0.0"));
    assert!(!is_semver_subset("^1.0.0", "~1.2.0"));
}

#[test]
fn union_requires_every_branch_of_sub_to_be_covered() {
    assert!(is_semver_subset("^1.0.0", "^1.0.0 || ^2.0.0"));
    assert!(!is_semver_subset("^1.0.0 || ^2.0.0", "^1.0.0"));
    assert!(is_semver_subset("<1.0.0 || >=2.0.0 <2.1.0", "<3.0.0"));
    assert!(!is_semver_subset("<4.0.0", "<1.0.0 || >=2.0.0 <2.1.0"));
}

#[test]
fn adjacent_superrange_union_branches_combine_coverage() {
    assert!(is_semver_subset(">=1.5.0 <2.5.0", "^1.0.0 || ^2.0.0"));
    assert!(!is_semver_subset("^1.0.0 || ^2.0.0", ">=1.5.0 <2.5.0"));
    assert!(is_semver_subset(">=1.5.0 <2.5.0", ">=1.0.0 <2.0.0 || >=2.0.0 <3.0.0"));
    assert!(is_semver_subset(">=1.0.0 <=1.0.1", "1.0.0 || 1.0.1"));
    assert!(is_semver_subset("1.0.0 || 1.0.1", ">=1.0.0 <=1.0.1"));
    assert!(is_semver_subset(
        ">=1.0.0-alpha.2 <1.0.0",
        ">=1.0.0-alpha.0 <1.0.0-alpha.5 || >=1.0.0-alpha.5 <1.0.0"
    ));
    assert!(!is_semver_subset(">=1.5.0 <2.5.0", "^1.0.0 || ^3.0.0"));
}

#[test]
fn partially_overlapping_intervals_are_incomparable() {
    assert!(!is_semver_subset(">=1.0.0 <2.0.0", ">=1.5.0 <3.0.0"));
    assert!(!is_semver_subset(">=1.5.0 <3.0.0", ">=1.0.0 <2.0.0"));
}

#[test]
fn prerelease_requires_matching_tuple_in_covering_branch() {
    assert!(!is_semver_subset("1.2.3-alpha.1", "^1.0.0"));
    assert!(is_semver_subset("1.2.3-alpha.1", "^1.2.3-alpha.0"));
    assert!(is_semver_subset("=1.0.0-alpha.1", "^1.0.0-alpha"));
    assert!(!is_semver_subset("1.2.3-alpha.2", ">=1.2.3-alpha.3 || ^1.0.0"));
    assert!(!is_semver_subset(">=1.0.0-alpha <1.0.0", "<1.0.0"));
    assert!(!is_semver_subset("^1.0.0-alpha", ">=0.0.0"));
    assert!(!is_semver_subset("~1.0.0-alpha", ">=0.0.0"));
    assert!(is_semver_subset("~1.0.0-alpha", "^1.0.0-alpha"));
    assert!(is_semver_subset(">=1.0.0 <1.2.3-0", "^1.0.0"));
    assert!(!is_semver_subset("<=1.2.3-0", "<2.0.0"));
}

#[test]
fn wildcard_and_empty_branches_cover_non_prereleases_only() {
    assert!(is_semver_subset("^1.0.0", "*"));
    assert!(!is_semver_subset("*", "^1.0.0"));
    assert!(is_semver_subset("*", ">=0.0.0"));
    assert!(is_semver_subset(">=0.0.0", "*"));
    assert!(is_semver_subset("", "*"));
    assert!(is_semver_subset("<1.0.0", "*"));
    assert!(!is_semver_subset("1.0.0-alpha.1", "*"));
}

#[test]
fn empty_intersection_branch_is_vacuously_covered() {
    assert!(is_semver_subset(">2.0.0 <1.0.0", "^1.0.0"));
    assert!(is_semver_subset(">2.0.0 <1.0.0 || ^1.2.0", "^1.0.0"));
    assert!(!is_semver_subset("^1.0.0", ">2.0.0 <1.0.0"));
}

#[test]
fn invalid_or_loose_garbage_tokens_are_rejected() {
    assert!(!is_semver_subset("latest", "*"));
    assert!(!is_semver_subset("^1.0.0", "latest"));
    assert!(!is_semver_subset("1.0.0 foo", "^1.0.0"));
    assert!(!is_semver_subset("1.0.0 - foo", "*"));
    assert!(!is_semver_subset("github:org/bar", "*"));
    assert!(!is_semver_subset("0.5.0", "<1.foo"));
    assert!(!is_semver_subset("1.0.0", "<2.garbage"));
    assert!(!is_semver_subset("1.1.0", "<1.2.foo"));
    assert!(!is_semver_subset("<1.foo", "*"));
    assert!(!is_semver_subset("<1.2.foo", "*"));
    assert!(!is_semver_subset("0.5.0", "<1."));
    assert!(!is_semver_subset("0.5.0", "<1.2.3.4"));
    assert!(is_semver_subset("0.5.0", "<1"));
    assert!(is_semver_subset("0.5.0", "<1.x"));
    assert!(is_semver_subset("1.1.0", "<1.2"));
    assert!(is_semver_subset("1.1.0", "<1.2.x"));
}

#[test]
fn max_safe_integer_wildcard_and_disjoint_multi_branch_ranges_are_handled() {
    assert!(is_semver_subset("0.0.0", "<=0.9007199254740990.x"));
    assert!(!is_semver_subset("<=0.9007199254740990.x", "0.0.0"));
    assert!(is_semver_subset("9007199254740990.0.0", "^9007199254740990.0.0"));
    assert!(is_semver_subset("1.0.0 || 2.0.0 || 3.0.0", "^1.0.0 || ^2.0.0 || ^3.0.0"));
    assert!(!is_semver_subset("1.0.0 || 2.0.0 || 3.0.0", "^1.0.0 || ^3.0.0"));
    assert!(is_semver_subset("1.0.0-alpha.2 || 2.0.0-beta.0", ">=1.0.0-alpha.1 <=2.0.0-beta.1"));
    assert!(!is_semver_subset("1.5.0-alpha.1", ">=1.0.0-alpha.1 <=2.0.0-beta.1"));
    assert!(is_semver_subset(">=1.0.0-alpha.1 >=1.0.0", ">=1.0.0"));
    assert!(is_semver_subset(">=1.0.0-alpha.1 >=1.0.0 <2.0.0-0", "^1.0.0"));
}

#[test]
fn strict_invalid_ranges_are_never_subsets() {
    assert!(!is_semver_subset("*", " || 01.02.03"));
    assert!(!is_semver_subset(" || 01.02.03", "*"));
    assert!(!is_semver_subset("*", " || * 1.2.3 - 2.0.0"));
    assert!(!is_semver_subset("1.2.3", "01.2.3"));
    assert!(super::ParsedSemverRange::parse("1.0.0 || 01.02.03").is_none());
}

#[test]
fn any_version_comparator_does_not_exclude_0_0_0_prereleases() {
    assert!(!is_semver_subset("* 0.0.0-0", "*"));
    assert!(!is_semver_subset(">=0.0.0 0.0.0-0", ">=0.0.0"));
    assert!(!is_semver_subset("0.x 0.0.0-0", "^0.0.0 || 0.0.1"));
    assert!(is_semver_subset("* 0.0.0-0", "0.0.0-0"));
    assert!(is_semver_subset("* 0.0.0-0", ">=0.0.0-0 <0.0.0"));
    assert!(is_semver_subset(">=0.0.1 0.0.0-0", "1.0.0"));
}
