//! The contracts in `node_semver_model`, and the order its `precedence`
//! states. The opaque `admits(range, version)` there reads as
//! `Range::satisfies`.
//!
//! A contract that quantifies over every version is checked over
//! [`version_grid`], whose numbers and prerelease identifiers match those
//! that [`range_texts`] writes into ranges.

use super::config;
use node_semver::{
    Identifier,
    Range,
    Version,
};
use proptest::{
    collection::vec,
    prelude::*,
    sample::select,
};

/// `node_semver_model::max_safe_integer`.
const MAX_SAFE_INTEGER: u64 = 900_719_925_474_099;

/// `node_semver_model::IdentifierKey`.
type IdentifierKey = (bool, (u64, Vec<char>));

/// `node_semver_model::VersionKey`.
type VersionKey = ((u64, (u64, u64)), (bool, Vec<IdentifierKey>));

/// `node_semver_model::identifier_key`.
fn identifier_key(identifier: &Identifier) -> IdentifierKey {
    match identifier {
        Identifier::Numeric(number) => (false, (*number, Vec::new())),
        Identifier::AlphaNumeric(text) => (true, (0, text.chars().collect())),
    }
}

/// `node_semver_model::precedence`. Rust orders tuples and vectors as
/// `creusot-std` orders tuples and sequences: lexicographically, with a
/// proper prefix first.
fn precedence(version: &Version) -> VersionKey {
    (
        (version.major, (version.minor, version.patch)),
        (
            version.pre_release.is_empty(),
            version.pre_release
                .iter()
                .map(identifier_key)
                .collect(),
        ),
    )
}

/// `node_semver_model::has_safe_numbers`.
fn has_safe_numbers(version: &Version) -> bool {
    version.major <= MAX_SAFE_INTEGER
        && version.minor <= MAX_SAFE_INTEGER
        && version.patch <= MAX_SAFE_INTEGER
}

fn identifiers() -> impl Strategy<Value = Identifier> {
    let small = (0_u64..3).prop_map(Identifier::Numeric);
    let numeric = any::<u64>().prop_map(Identifier::Numeric);
    let alphanumeric = select(vec!["a", "alpha", "b", "beta", "rc", "0a", "é"])
        .prop_map(|text| Identifier::AlphaNumeric(text.to_owned()));
    prop_oneof![small, numeric, alphanumeric]
}

/// Versions built field by field, with numbers that are often equal so that
/// every field takes part in a comparison.
fn versions() -> impl Strategy<Value = Version> {
    let number = || {
        let small = 0_u64..3;
        let anything = any::<u64>();
        prop_oneof![small, anything]
    };
    (number(), number(), number(), vec(identifiers(), 0..3), vec(identifiers(), 0..2)).prop_map(
        |(major, minor, patch, pre_release, build)| Version {
            major,
            minor,
            patch,
            build,
            pre_release,
        },
    )
}

/// Pairs of versions that often share their numbers, the start of their
/// prerelease identifiers, or all of those, so that each part of the order
/// decides some comparisons.
fn version_pairs() -> impl Strategy<Value = (Version, Version)> {
    (versions(), versions(), 0_u8..4).prop_map(|(left, mut right, shared)| {
        if shared >= 1 {
            (right.major, right.minor, right.patch) = (left.major, left.minor, left.patch);
        }
        if shared >= 2 {
            let mut pre_release: Vec<Identifier> = left.pre_release
                .iter()
                .take(1)
                .cloned()
                .collect();
            pre_release.append(&mut right.pre_release);
            right.pre_release = pre_release;
        }
        if shared >= 3 {
            right.pre_release.clone_from(&left.pre_release);
        }
        (left, right)
    })
}

/// Version texts whose numbers are often within two of the largest that the
/// model admits, or past what a `u64` holds.
fn version_texts() -> impl Strategy<Value = String> {
    let number = || {
        let small = (0_u64..10).prop_map(|number| number.to_string());
        let near_max_safe =
            (MAX_SAFE_INTEGER - 2..=MAX_SAFE_INTEGER + 2).prop_map(|number| number.to_string());
        let anything = any::<u64>().prop_map(|number| number.to_string());
        let too_large =
            select(vec!["9007199254740991", "18446744073709551616"]).prop_map(str::to_owned);
        prop_oneof![small, near_max_safe, anything, too_large]
    };
    let prefix = select(vec!["", "v", "=", " "]);
    let suffix = select(vec!["", "-alpha", "-0.beta", "+build", "-rc.1+build.2"]);
    (prefix, number(), number(), number(), suffix).prop_map(
        |(prefix, major, minor, patch, suffix)| format!("{prefix}{major}.{minor}.{patch}{suffix}"),
    )
}

/// Range texts built from comparators, hyphen ranges and partial versions,
/// joined into intersections and unions.
fn range_texts() -> impl Strategy<Value = String> {
    let version = || {
        (0_u8..3, 0_u8..3, 0_u8..3, select(vec!["", "-alpha", "-beta.1", "-0"])).prop_map(
            |(major, minor, patch, pre_release)| format!("{major}.{minor}.{patch}{pre_release}"),
        )
    };
    let operator = select(vec!["", "=", "<", "<=", ">", ">=", "^", "~"]);
    let operation =
        (operator, version()).prop_map(|(operator, version)| format!("{operator}{version}"));
    let hyphen_range = (version(), version()).prop_map(|(low, high)| format!("{low} - {high}"));
    let partial = select(vec!["*", "1.x", "1", "1.2", "^0.1", "~1", "x.1.x", "<1", ">=2"])
        .prop_map(str::to_owned);
    let comparator = prop_oneof![operation, hyphen_range, partial];
    let comparator_set = vec(comparator, 1..3).prop_map(|comparators| comparators.join(" "));
    vec(comparator_set, 1..3).prop_map(|sets| sets.join(" || "))
}

/// Every version whose numbers are below those [`range_texts`] writes, and
/// whose prerelease identifiers are those it writes.
fn version_grid() -> Vec<Version> {
    let majors_and_minors = (0..4).flat_map(|major| (0..3).map(move |minor| (major, minor)));
    let numbers =
        majors_and_minors.flat_map(|(major, minor)| (0..3).map(move |patch| (major, minor, patch)));
    let mut grid = Vec::new();
    for (major, minor, patch) in numbers {
        for pre_release in ["", "-alpha", "-beta.1", "-0"] {
            grid.push(Version::parse(format!("{major}.{minor}.{patch}{pre_release}")).unwrap());
        }
    }
    grid
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn version_order_follows_precedence((left, right) in version_pairs()) {
        let (left_key, right_key) = (precedence(&left), precedence(&right));
        prop_assert_eq!(left.cmp(&right), left_key.cmp(&right_key));
        prop_assert_eq!(left.partial_cmp(&right), Some(left_key.cmp(&right_key)));
        prop_assert_eq!(left == right, left_key == right_key);
    }

    #[test]
    fn version_new_matches_model(major in any::<u64>(), minor in any::<u64>(), patch in any::<u64>()) {
        let version = Version::new(major, minor, patch);
        prop_assert_eq!((version.major, version.minor, version.patch), (major, minor, patch));
        prop_assert!(version.pre_release.is_empty(), "{:?}", version.pre_release);
        prop_assert!(version.build.is_empty(), "{:?}", version.build);
    }

    #[test]
    fn is_prerelease_matches_model(version in versions()) {
        prop_assert_eq!(version.is_prerelease(), !version.pre_release.is_empty());
    }

    #[test]
    fn version_parse_matches_model(text in version_texts()) {
        for version in [Version::parse(&text), text.parse::<Version>()].into_iter().flatten() {
            prop_assert!(has_safe_numbers(&version), "{version:?}");
        }
    }

    #[test]
    fn satisfies_matches_model(range in range_texts(), version in select(version_grid())) {
        let Ok(range) = Range::parse(&range) else { return Ok(()) };
        prop_assert_eq!(version.satisfies(&range), range.satisfies(&version));
    }

    #[test]
    fn any_matches_model(version in versions()) {
        prop_assert_eq!(Range::any().satisfies(&version), version.pre_release.is_empty());
    }

    #[test]
    fn intersect_matches_model(left in range_texts(), right in range_texts()) {
        let (Ok(left), Ok(right)) = (Range::parse(&left), Range::parse(&right)) else { return Ok(()) };
        let intersection = left.intersect(&right);
        for version in version_grid() {
            let in_both = left.satisfies(&version) && right.satisfies(&version);
            let admitted = match &intersection {
                None => !in_both,
                Some(both) if both.satisfies(&version) => in_both || version.is_prerelease(),
                Some(_) => !in_both,
            };
            prop_assert!(admitted, "{version} in {left} and {right}: {intersection:?}");
        }
    }
}

#[test]
fn max_safe_integer_matches_model() {
    assert_eq!(node_semver::MAX_SAFE_INTEGER, MAX_SAFE_INTEGER);
}

#[test]
fn any_matches_model_on_the_grid() {
    for version in version_grid() {
        assert_eq!(Range::any().satisfies(&version), version.pre_release.is_empty(), "{version}");
    }
}
