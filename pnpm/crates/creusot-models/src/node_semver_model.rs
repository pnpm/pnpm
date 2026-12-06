//! The [`node_semver`] methods that build, bound and match versions, stated
//! over numbers and sequences.
//!
//! [`Version`]'s fields are public, so the contracts read them directly. A
//! [`Range`] keeps its comparators private, so [`admits`] is opaque and the
//! contracts relate the [`Range`] methods through it.
//!
//! [`precedence`] states the order that [`Version`]'s [`Ord`],
//! [`PartialOrd`] and [`PartialEq`] follow. Creusot specifies those traits
//! for a type with a `DeepModel` alone, and the orphan rule forbids one for
//! [`Version`] here, so verified code cannot call them on versions.
//!
//! The contracts of the parsers state the bound on the numbers they accept
//! and leave out the grammar.
//!
//! No test runs these methods. Each contract was checked against
//! node-semver's source and the running method when it was written. Check
//! it again when changing it, and when moving node-semver to another
//! revision.

use creusot_std::{
    logic::{
        Int,
        Seq,
    },
    macros::{
        ensures,
        extern_spec,
        logic,
    },
};
use node_semver::{
    Identifier,
    Range,
    SemverError,
    Version,
};
use std::str::FromStr;

/// What a prerelease identifier compares by: a numeric identifier comes
/// before every alphanumeric one, two numeric identifiers compare as numbers,
/// and two alphanumeric identifiers compare character by character.
pub type IdentifierKey = (bool, (Int, Seq<char>));

/// What a [`Version`] compares by: its major, minor and patch numbers, then
/// whether it is a release, which comes after each of its prereleases, then
/// its prerelease identifiers. The build metadata takes no part.
pub type VersionKey = ((Int, (Int, Int)), (bool, Seq<IdentifierKey>));

/// The [`IdentifierKey`] of `identifier`.
#[logic(open)]
pub fn identifier_key(identifier: Identifier) -> IdentifierKey {
    pearlite! {
        match identifier {
            Identifier::Numeric(number) => (false, (number@, Seq::empty())),
            Identifier::AlphaNumeric(text) => (true, (0, text@)),
        }
    }
}

/// The [`VersionKey`] of `version`. `creusot-std` orders tuples and
/// sequences lexicographically and proves the order total.
#[logic(open)]
pub fn precedence(version: Version) -> VersionKey {
    pearlite! {
        (
            (version.major@, (version.minor@, version.patch@)),
            (
                version.pre_release@.len() == 0,
                version.pre_release@.map(|identifier| identifier_key(identifier)),
            ),
        )
    }
}

/// [`node_semver::MAX_SAFE_INTEGER`], the largest major, minor or patch
/// number that [`Version::parse`] accepts.
#[logic(open)]
pub fn max_safe_integer() -> Int {
    pearlite! { 900_719_925_474_099 }
}

/// Whether the major, minor and patch numbers of `version` are at most
/// [`max_safe_integer`], as those of every parsed version are.
#[logic(open)]
pub fn has_safe_numbers(version: Version) -> bool {
    pearlite! {
        version.major@ <= max_safe_integer()
            && version.minor@ <= max_safe_integer()
            && version.patch@ <= max_safe_integer()
    }
}

/// Whether `range` admits `version`.
#[logic(opaque)]
#[expect(unused_variables, reason = "an opaque logic function has no body")]
pub fn admits(range: Range, version: Version) -> bool {
    dead
}

extern_spec! {
    impl Version {
        #[ensures(result.major == major && result.minor == minor && result.patch == patch
            && result.pre_release@.len() == 0 && result.build@.len() == 0)]
        fn new(major: u64, minor: u64, patch: u64) -> Version;

        #[ensures(result == (self.pre_release@.len() > 0))]
        fn is_prerelease(&self) -> bool;

        #[ensures(result == admits(*range, *self))]
        fn satisfies(&self, range: &Range) -> bool;

        #[ensures(match result {
            Ok(version) => has_safe_numbers(version),
            Err(_) => true,
        })]
        fn parse<Text: AsRef<str>>(input: Text) -> Result<Version, SemverError>;
    }

    impl FromStr for Version {
        #[ensures(match result {
            Ok(version) => has_safe_numbers(version),
            Err(_) => true,
        })]
        fn from_str(text: &str) -> Result<Version, SemverError>;
    }

    impl Range {
        #[ensures(forall<version: Version> admits(result, version)
            == (version.pre_release@.len() == 0))]
        fn any() -> Range;

        #[ensures(result == admits(*self, *version))]
        fn satisfies(&self, version: &Version) -> bool;

        /// The intersection admits every version that both ranges admit, and
        /// no other release. It can admit a prerelease that one of the
        /// ranges does not: the intersection of `>=1.0.0-alpha` and `<2.0.0`
        /// admits `1.0.0-beta`, which `<2.0.0` does not. A range admits a
        /// prerelease only beside a comparator that names a prerelease of
        /// the same major, minor and patch numbers, and the intersection
        /// keeps such a comparator from either range.
        #[ensures(match result {
            None => forall<version: Version> !(admits(*self, version) && admits(*other, version)),
            Some(both) => forall<version: Version>
                (admits(*self, version) && admits(*other, version) ==> admits(both, version))
                && (admits(both, version) && version.pre_release@.len() == 0
                    ==> admits(*self, version) && admits(*other, version)),
        })]
        fn intersect(&self, other: &Range) -> Option<Range>;
    }
}
