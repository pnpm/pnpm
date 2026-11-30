use super::{
    Constraint,
    ConstraintError,
    GoVersion,
};
use pretty_assertions::assert_eq;
use std::cmp::Ordering;

fn satisfies(version: &GoVersion, constraint: &str) -> Result<bool, ConstraintError> {
    Constraint::parse(constraint).map(|constraint| constraint.admits(version))
}

fn is_older(older: &str, newer: &str) -> bool {
    version(older).compare(&version(newer)) == Ordering::Less
}

fn version(text: &str) -> GoVersion {
    GoVersion::parse(text).unwrap_or_else(|| panic!("{text} should parse"))
}

#[test]
fn a_version_has_any_number_of_segments_and_an_optional_v() {
    assert_eq!(version("v1.2"), version("1.2.0"));
    assert_eq!(version("1.2.3.4").compare(&version("1.2.3")), Ordering::Greater);
    assert_eq!(version("1.2.3+build.5"), version("1.2.3"));
}

#[test]
fn a_tag_that_is_not_a_version_does_not_parse() {
    for text in ["", "latest", "nightly-2024", "1.2.x", "1.2.3-", "jq-1.7"] {
        assert_eq!(GoVersion::parse(text), None, "{text}");
    }
}

#[test]
fn a_prerelease_is_older_than_its_release() {
    assert!(is_older("1.0.0-rc.1", "1.0.0"));
    assert!(is_older("1.0.0-rc.1", "1.0.0-rc.2"));
    assert!(is_older("1.0.0-rc.2", "1.0.0-rc.10"));
    assert!(is_older("1.0.0-alpha", "1.0.0-beta"));
    assert!(is_older("1.0.0-1", "1.0.0-alpha"));
    assert!(is_older("1.0.0beta1", "1.0.0"));
}

#[test]
fn an_ordering_constraint_never_matches_a_prerelease_it_does_not_name() {
    assert_eq!(satisfies(&version("1.0.0-rc.1"), "<= 2.0.0"), Ok(false));
    assert_eq!(satisfies(&version("1.0.0-rc.1"), ">= 0.5.0"), Ok(false));
    assert_eq!(satisfies(&version("1.0.0-beta"), "<= 1.0.0-beta"), Ok(true));
    assert_eq!(satisfies(&version("1.0.0-alpha"), "<= 1.0.0-beta"), Ok(true));
    assert_eq!(satisfies(&version("1.1.0-alpha"), "<= 1.0.0-beta"), Ok(false));
}

#[test]
fn every_part_of_a_constraint_has_to_hold() {
    assert_eq!(satisfies(&version("1.5.0"), ">= 1.0.0, < 2.0.0"), Ok(true));
    assert_eq!(satisfies(&version("2.0.0"), ">= 1.0.0, < 2.0.0"), Ok(false));
    assert_eq!(satisfies(&version("1.5.0"), ">=1.0.0,<=1.5"), Ok(true));
    assert_eq!(satisfies(&version("1.5.0"), "= 1.5.0"), Ok(true));
    assert_eq!(satisfies(&version("1.5.0"), "1.5"), Ok(true));
    assert_eq!(satisfies(&version("1.5.0"), "!= 1.5.0"), Ok(false));
}

#[test]
fn an_operator_the_registry_does_not_use_is_an_error() {
    assert_eq!(
        satisfies(&version("1.5.0"), "~> 1.0"),
        Err(ConstraintError::UnknownOperator("~>".to_string())),
    );
    assert_eq!(
        satisfies(&version("1.5.0"), "<= next"),
        Err(ConstraintError::InvalidVersion("next".to_string())),
    );
}

#[test]
fn a_constraint_is_read_whole_before_any_part_is_checked() {
    assert_eq!(
        satisfies(&version("2.0.0"), "< 1.0.0, ~> 2"),
        Err(ConstraintError::UnknownOperator("~>".to_string())),
    );
}

#[test]
fn build_metadata_is_checked_and_then_ignored() {
    assert_eq!(version("1.2.3+build.5"), version("1.2.3"));
    for text in ["1.2.3+", "1.2.3+bad metadata", "1.2.3+a..b", "1.2.3+a+b"] {
        assert_eq!(GoVersion::parse(text), None, "{text}");
    }
}
