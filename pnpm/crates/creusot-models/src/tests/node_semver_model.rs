//! The `node_semver_model` contracts, each checked by running the
//! node-semver method and computing what the contract states from the fields
//! the model reads.

use super::config;
use node_semver::{
    Identifier,
    MAX_SAFE_INTEGER,
    Range,
    Version,
};
use proptest::{
    collection::vec,
    prelude::*,
    sample::select,
};
use std::str::FromStr;

/// The value of `node_semver_model::max_safe_integer`.
const MODEL_MAX_SAFE_INTEGER: u64 = 900_719_925_474_099;

/// `node_semver_model::IdentifierKey`.
type IdentifierKey = (bool, (u64, Vec<char>));

/// `node_semver_model::VersionKey`. Rust orders tuples, `bool`, `char` and
/// `Vec` the way `creusot-std` orders tuples, `bool`, `char` and `Seq`:
/// lexicographically, with `false` before `true` and a prefix before every
/// longer sequence.
type VersionKey = ((u64, (u64, u64)), (bool, Vec<IdentifierKey>));

/// `node_semver_model::identifier_key`.
fn identifier_key(identifier: &Identifier) -> IdentifierKey {
    match identifier {
        Identifier::Numeric(number) => (false, (*number, Vec::new())),
        Identifier::AlphaNumeric(text) => (true, (0, text.chars().collect())),
    }
}

/// `node_semver_model::precedence`.
fn precedence(version: &Version) -> VersionKey {
    let components = (version.major, (version.minor, version.patch));
    let identifiers = version.pre_release
        .iter()
        .map(identifier_key)
        .collect();
    (components, (version.pre_release.is_empty(), identifiers))
}

/// `node_semver_model::has_safe_numbers`.
fn has_safe_numbers(version: &Version) -> bool {
    [version.major, version.minor, version.patch]
        .into_iter()
        .all(|number| number <= MODEL_MAX_SAFE_INTEGER)
}

/// Identifiers that collide often: small numbers and short words, beside
/// any number and text outside ASCII.
fn identifier() -> impl Strategy<Value = Identifier> {
    let small = (0_u64..=2).prop_map(Identifier::Numeric);
    let number = any::<u64>().prop_map(Identifier::Numeric);
    let word = "[a-c][a-c0-9-]?".prop_map(Identifier::AlphaNumeric);
    let unicode = "[a-céα😀]{1,3}".prop_map(Identifier::AlphaNumeric);
    prop_oneof![small, number, word, unicode]
}

/// A major, minor or patch number, mostly small so that two versions often
/// share it.
fn component() -> impl Strategy<Value = u64> {
    prop_oneof![4 => 0_u64..=2, 1 => any::<u64>()]
}

/// A version built from its fields, prerelease and build included.
fn version() -> impl Strategy<Value = Version> {
    let components = (component(), component(), component());
    let identifiers = (vec(identifier(), 0..=3), vec(identifier(), 0..=2));
    (components, identifiers).prop_map(|((major, minor, patch), (pre_release, build))| Version {
        major,
        minor,
        patch,
        build,
        pre_release,
    })
}

/// Two versions, either independent, alike in their numbers, or alike in all
/// but build metadata.
fn version_pair() -> impl Strategy<Value = (Version, Version)> {
    let independent = (version(), version());
    let identifiers = (vec(identifier(), 0..=3), vec(identifier(), 0..=2));
    let same_numbers = (version(), identifiers).prop_map(|(version, (pre_release, build))| {
        (version.clone(), Version { pre_release, build, ..version })
    });
    let same_but_build = (version(), vec(identifier(), 0..=2)).prop_map(|(version, build)| {
        (version.clone(), Version { build, ..version })
    });
    prop_oneof![independent, same_numbers, same_but_build]
}

/// The decimal digits of a major, minor or patch number, dense around
/// [`MAX_SAFE_INTEGER`] and [`u64::MAX`], with leading zeros now and then.
fn number_text() -> impl Strategy<Value = String> {
    let safe_edge = u128::from(MAX_SAFE_INTEGER);
    let u64_edge = u128::from(u64::MAX);
    let small = 0_u128..=2;
    let around_safe = safe_edge - 2..=safe_edge + 2;
    let around_u64 = u64_edge - 2..=u64_edge + 2;
    let between = safe_edge..=u64_edge;
    let number = prop_oneof![small, around_safe, around_u64, between];
    let zeros = prop_oneof![3 => Just(""), 1 => Just("00")];
    (zeros, number).prop_map(|(zeros, number)| format!("{zeros}{number}"))
}

/// Version text around the largest number [`Version::parse`] accepts, with
/// the prefixes, prerelease and build metadata the grammar allows.
fn version_text() -> impl Strategy<Value = String> {
    let prefix = select(vec!["", "v", "V", "v "]);
    let numbers = (number_text(), number_text(), number_text());
    let extras = select(vec!["", "-alpha.1", "+build.5", "-0+b"]);
    (prefix, numbers, extras).prop_map(|(prefix, (major, minor, patch), extras)| {
        format!("{prefix}{major}.{minor}.{patch}{extras}")
    })
}

/// A version a range names: small numbers, sometimes a prerelease, and
/// sometimes left partial.
fn range_version_text() -> impl Strategy<Value = String> {
    let digit = || 0_u8..=3;
    let full = (digit(), digit(), digit()).prop_map(|(major, minor, patch)| {
        format!("{major}.{minor}.{patch}")
    });
    let pre_release = select(vec!["-0", "-alpha", "-alpha.1", "-beta"]);
    let prerelease = (full.clone(), pre_release).prop_map(|(full, pre)| format!("{full}{pre}"));
    let major_minor = (digit(), digit()).prop_map(|(major, minor)| format!("{major}.{minor}"));
    let major = digit().prop_map(|major| major.to_string());
    let wildcard = select(vec!["*", "1.x"]).prop_map(String::from);
    prop_oneof![3 => full, 3 => prerelease, 1 => major_minor, 1 => major, 1 => wildcard]
}

/// One comparator of a range, among them the caret, tilde and hyphen forms.
fn comparator() -> impl Strategy<Value = String> {
    let operator = select(vec!["", "=", "<", "<=", ">", ">=", "^", "~"]);
    // node-semver panics on `=*` and `~*`, which npm's semver reads as `*`.
    let single = (operator, range_version_text())
        .prop_filter("a comparator node-semver does not panic on", |(operator, version)| {
            !matches!((*operator, version.as_str()), ("=" | "~", "*"))
        })
        .prop_map(|(operator, version)| format!("{operator}{version}"));
    let hyphen = (range_version_text(), range_version_text()).prop_map(|(from, to)| {
        format!("{from} - {to}")
    });
    prop_oneof![4 => single, 1 => hyphen]
}

/// A range of up to three alternatives of up to two comparators each.
fn range() -> impl Strategy<Value = Range> {
    let alternative = vec(comparator(), 1..=2).prop_map(|comparators| comparators.join(" "));
    vec(alternative, 1..=3)
        .prop_map(|alternatives| alternatives.join(" || "))
        .prop_filter_map("a range node-semver parses", |text| Range::parse(text).ok())
}

/// The prereleases of each version in [`version_grid`]: each one that
/// [`range_version_text`] names, and some between and beyond them.
const GRID_PRE_RELEASES: [&str; 9] =
    ["", "-0", "-1", "-alpha", "-alpha.0", "-alpha.1", "-alpha.2", "-beta", "-zeta"];

/// Every version whose numbers are at most 4, with each of
/// [`GRID_PRE_RELEASES`].
fn version_grid() -> Vec<Version> {
    (0..125_u32)
        .map(|index| format!("{}.{}.{}", index / 25, index / 5 % 5, index % 5))
        .flat_map(|core| GRID_PRE_RELEASES.map(|pre_release| format!("{core}{pre_release}")))
        .map(Version::parse)
        .collect::<Result<_, _>>()
        .expect("every grid version parses")
}

/// `node_semver_model::max_safe_integer` is the constant node-semver reads,
/// and both ends of the range [`Version::parse`] accepts are where the
/// constant puts them.
#[test]
fn max_safe_integer_matches_model() {
    assert_eq!(MAX_SAFE_INTEGER, MODEL_MAX_SAFE_INTEGER);
    let largest = Version::parse(format!("{MODEL_MAX_SAFE_INTEGER}.0.0")).unwrap();
    assert_eq!(largest.major, MODEL_MAX_SAFE_INTEGER);
    Version::parse(format!("{}.0.0", MODEL_MAX_SAFE_INTEGER + 1)).unwrap_err();
    Version::parse(format!("0.0.{}", MODEL_MAX_SAFE_INTEGER + 1)).unwrap_err();
}

/// The intersection of two ranges can admit a prerelease that one of them
/// does not, so the `Range::intersect` contract limits what the
/// intersection admits for releases alone.
#[test]
fn range_intersect_can_admit_a_prerelease_outside_one_range() {
    let lower = Range::parse(">=1.0.0-alpha").unwrap();
    let upper = Range::parse("<2.0.0").unwrap();
    let beta = Version::parse("1.0.0-beta").unwrap();
    let both = lower.intersect(&upper).unwrap();
    assert!(both.satisfies(&beta));
    assert!(lower.satisfies(&beta));
    assert!(!upper.satisfies(&beta));
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn version_order_matches_model((left, right) in version_pair()) {
        let order = precedence(&left).cmp(&precedence(&right));
        prop_assert_eq!(left.cmp(&right), order);
        prop_assert_eq!(left.partial_cmp(&right), Some(order));
        prop_assert_eq!(left == right, order.is_eq());
    }

    #[test]
    fn version_new_matches_model(major in any::<u64>(), minor in any::<u64>(), patch in any::<u64>()) {
        let version = Version::new(major, minor, patch);
        prop_assert_eq!((version.major, version.minor, version.patch), (major, minor, patch));
        prop_assert!(version.pre_release.is_empty());
        prop_assert!(version.build.is_empty());
    }

    #[test]
    fn version_is_prerelease_matches_model(version in version()) {
        prop_assert_eq!(version.is_prerelease(), !version.pre_release.is_empty());
    }

    #[test]
    fn version_parse_matches_model(text in version_text()) {
        if let Ok(version) = Version::parse(&text) {
            prop_assert!(has_safe_numbers(&version));
        }
        if let Ok(version) = Version::from_str(&text) {
            prop_assert!(has_safe_numbers(&version));
        }
    }

    #[test]
    fn range_any_matches_model(version in version()) {
        prop_assert_eq!(Range::any().satisfies(&version), version.pre_release.is_empty());
    }

    #[test]
    fn satisfies_matches_model(range in range(), version in version()) {
        prop_assert_eq!(version.satisfies(&range), range.satisfies(&version));
    }

    #[test]
    fn range_intersect_matches_model(left in range(), right in range()) {
        let intersection = left.intersect(&right);
        for version in version_grid() {
            let in_both = left.satisfies(&version) && right.satisfies(&version);
            match &intersection {
                None => prop_assert!(!in_both, "{left} and {right} both admit {version}"),
                Some(both) => {
                    let in_intersection = both.satisfies(&version);
                    if in_both {
                        prop_assert!(in_intersection, "{both} drops {version}");
                    }
                    if version.pre_release.is_empty() {
                        prop_assert_eq!(in_intersection, in_both, "{} at {}", both, version);
                    }
                }
            }
        }
    }
}
