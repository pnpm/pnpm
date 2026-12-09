//! A packument's versions parsed once and ranked by semver precedence.
//!
//! Range picks compare versions by semver, but [`PackageVersions`] keeps
//! them in lexical order of their strings. [`SemverOrder`] parses each
//! version once and ranks the results with [`pnpm_ranking`], beside each
//! version's [`VersionIndex`], from the highest version to the lowest: a pick
//! walks the parsed versions and stops at the first one it accepts, reading
//! the index only to reach that version's slot.

use super::PackageVersions;
use node_semver::{
    Identifier,
    Version,
};
use pipe_trait::Pipe;
use pnpm_ranking::{
    Ranking,
    Row,
};

/// The position of a version in its [`PackageVersions`], which lists
/// versions in lexical order of their strings. An index names a version
/// only in the [`PackageVersions`] it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VersionIndex(usize);

impl VersionIndex {
    pub(super) fn from_position(position: usize) -> Self {
        VersionIndex(position)
    }

    pub(super) fn position(self) -> usize {
        self.0
    }
}

/// Every version of a [`PackageVersions`] that parses as semver, from the
/// highest to the lowest. Versions of equal precedence, which differ only
/// in build metadata or in spelling, rank in the lexical order of their
/// strings, so the first of them a walk meets is the lexically first.
/// Versions that do not parse are left out.
#[derive(Debug)]
pub struct SemverOrder {
    ranking: Ranking<VersionIndex, Version>,
}

impl SemverOrder {
    pub(super) fn new(versions: &PackageVersions) -> Self {
        let rows = versions
            .keys()
            .enumerate()
            .filter_map(|(position, key)| {
                Some(Row {
                    index: VersionIndex::from_position(position),
                    value: parse_version(key)?,
                    payload: (),
                })
            })
            .collect();
        SemverOrder { ranking: Ranking::new(rows) }
    }

    /// How many versions parse as semver.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ranking.rows().len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ranking.rows().is_empty()
    }

    /// The parsed versions in rank order, for a pick that keeps its own
    /// subset of them.
    #[must_use]
    pub fn ranking(&self) -> &Ranking<VersionIndex, Version> {
        &self.ranking
    }

    /// Every ranked version with its index, from the highest to the
    /// lowest.
    pub fn descending(
        &self,
    ) -> impl DoubleEndedIterator<Item = (VersionIndex, &Version)> + ExactSizeIterator {
        self.ranking
            .rows()
            .iter()
            .map(|row| (row.index, &row.value))
    }

    /// The highest version `accept` admits, or among equal versions the
    /// lexically first it admits.
    pub fn highest(&self, accept: impl Fn(VersionIndex, &Version) -> bool) -> Option<VersionIndex> {
        self.ranking.highest(|row| accept(row.index, &row.value)).map(|row| row.index)
    }

    /// The lowest version `accept` admits, or among equal versions the
    /// lexically first it admits. `accept` may be asked twice about one
    /// version, so it must answer the same both times.
    pub fn lowest(&self, accept: impl Fn(VersionIndex, &Version) -> bool) -> Option<VersionIndex> {
        self.ranking.lowest(|row| accept(row.index, &row.value)).map(|row| row.index)
    }
}

/// `key` parsed as [`Version::parse`] parses it, or `None` where that
/// fails. A version in the spelling [`canonical_version`] reads skips the
/// general parser.
fn parse_version(key: &str) -> Option<Version> {
    key.pipe(canonical_version)
        .or_else(|| Version::parse(key).ok())
}

/// `key` read as ASCII `major.minor.patch`, then optionally `-` and the
/// prerelease identifiers, then optionally `+` and the build identifiers.
/// `major`, `minor` and `patch` are runs of digits within
/// [`node_semver::MAX_SAFE_INTEGER`], and identifiers are dot-separated
/// runs of ASCII letters, digits and `-`. `None` for any other spelling,
/// including one longer than [`node_semver::MAX_LENGTH`], which
/// [`parse_version`] leaves to [`Version::parse`].
fn canonical_version(key: &str) -> Option<Version> {
    if key.len() > node_semver::MAX_LENGTH {
        return None;
    }
    let (release, build) = match key.split_once('+') {
        Some((release, build)) => (release, identifiers(build)?),
        None => (key, Vec::new()),
    };
    let (core, pre_release) = match release.split_once('-') {
        Some((core, pre_release)) => (core, identifiers(pre_release)?),
        None => (release, Vec::new()),
    };
    let mut components = core.split('.').map(core_component);
    let (Some(major), Some(minor), Some(patch), None) =
        (components.next()?, components.next()?, components.next()?, components.next())
    else {
        return None;
    };
    Some(Version { major, minor, patch, build, pre_release })
}

fn core_component(digits: &str) -> Option<u64> {
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits
        .parse()
        .ok()
        .filter(|&value| value <= node_semver::MAX_SAFE_INTEGER)
}

/// Dot-separated identifiers, each numeric when it parses as a `u64`,
/// as [`Version::parse`] classifies them.
fn identifiers(list: &str) -> Option<Vec<Identifier>> {
    list.split('.')
        .map(|identifier| {
            let valid = !identifier.is_empty()
                && identifier
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
            valid.then(|| match identifier.parse() {
                Ok(number) => Identifier::Numeric(number),
                Err(_) => Identifier::AlphaNumeric(identifier.to_owned()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
