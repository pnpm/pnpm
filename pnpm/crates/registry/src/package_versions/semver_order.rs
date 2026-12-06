//! A packument's versions parsed once and ranked by semver precedence.
//!
//! Range picks compare versions by semver, but [`PackageVersions`] keeps
//! them in lexical order of their strings. [`SemverOrder`] parses each
//! version once and holds the result in parallel columns ordered from the
//! highest version to the lowest: a pick walks the parsed versions and
//! stops at the first one it accepts, reading a version's [`VersionIndex`]
//! only to reach its slot.

use super::PackageVersions;
use node_semver::{
    Identifier,
    Version,
};
use pipe_trait::Pipe;

/// The position of a version in its [`PackageVersions`], which lists
/// versions in lexical order of their strings. An index names a version
/// only in the [`PackageVersions`] it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VersionIndex(u32);

impl VersionIndex {
    pub(super) fn from_position(position: usize) -> Self {
        position
            .pipe(u32::try_from)
            .expect("a packument lists fewer than 2^32 versions")
            .pipe(VersionIndex)
    }

    pub(super) fn position(self) -> usize {
        self.0 as usize
    }
}

/// The place of a version in a [`SemverOrder`]: rank `0` holds the
/// highest version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct SemverRank(u32);

impl SemverRank {
    fn from_position(position: usize) -> Self {
        position
            .pipe(u32::try_from)
            .expect("a packument lists fewer than 2^32 versions")
            .pipe(SemverRank)
    }

    fn position(self) -> usize {
        self.0 as usize
    }

    /// The rank one step towards the highest version, or `None` at the
    /// highest version.
    fn higher(self) -> Option<SemverRank> {
        self.0.checked_sub(1).map(SemverRank)
    }
}

/// Every version of a [`PackageVersions`] that parses as semver, from the
/// highest to the lowest. Versions of equal precedence, which differ only
/// in build metadata or in spelling, keep the lexical order of their
/// strings, so the first of them a walk meets is the lexically first.
/// Versions that do not parse are left out.
#[derive(Debug, Default)]
pub struct SemverOrder {
    /// The parsed version at each [`SemverRank`].
    versions: Box<[Version]>,
    /// The [`VersionIndex`] of the version at each [`SemverRank`].
    indices: Box<[VersionIndex]>,
}

impl SemverOrder {
    pub(super) fn new(versions: &PackageVersions) -> Self {
        let mut ranked = versions
            .keys()
            .enumerate()
            .filter_map(|(position, key)| {
                Some((parse_version(key)?, VersionIndex::from_position(position)))
            })
            .collect::<Vec<_>>();
        // A stable sort, so equal versions stay in lexical order.
        ranked.sort_by(|(left, _), (right, _)| right.cmp(left));
        let (versions, indices): (Vec<_>, Vec<_>) = ranked.into_iter().unzip();
        SemverOrder { versions: versions.into_boxed_slice(), indices: indices.into_boxed_slice() }
    }

    /// How many versions parse as semver.
    #[must_use]
    pub fn len(&self) -> usize {
        self.versions.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.versions.is_empty()
    }

    /// Every ranked version with its index, from the highest to the
    /// lowest.
    pub fn descending(
        &self,
    ) -> impl DoubleEndedIterator<Item = (VersionIndex, &Version)> + ExactSizeIterator {
        self.indices
            .iter()
            .copied()
            .zip(&self.versions)
    }

    /// The highest version `accept` admits, or among equal versions the
    /// lexically first it admits.
    pub fn highest(
        &self,
        mut accept: impl FnMut(VersionIndex, &Version) -> bool,
    ) -> Option<VersionIndex> {
        self.descending()
            .find(|(index, version)| accept(*index, version))
            .map(|(index, _)| index)
    }

    /// The lowest version `accept` admits, or among equal versions the
    /// lexically first it admits. `accept` may be asked twice about one
    /// version, so it must answer the same both times.
    pub fn lowest(
        &self,
        mut accept: impl FnMut(VersionIndex, &Version) -> bool,
    ) -> Option<VersionIndex> {
        let lowest = (0..self.len())
            .rev()
            .map(SemverRank::from_position)
            .find(|&rank| accept(self.index_at(rank), self.version_at(rank)))?;
        // Equal versions sit together, lexically first at the highest rank.
        let mut tie_start = lowest;
        while let Some(higher) = tie_start.higher()
            && self.version_at(higher) == self.version_at(lowest)
        {
            tie_start = higher;
        }
        let lexically_first = (tie_start.position()..lowest.position())
            .map(SemverRank::from_position)
            .find(|&rank| accept(self.index_at(rank), self.version_at(rank)))
            .unwrap_or(lowest);
        Some(self.index_at(lexically_first))
    }

    fn version_at(&self, rank: SemverRank) -> &Version {
        &self.versions[rank.position()]
    }

    fn index_at(&self, rank: SemverRank) -> VersionIndex {
        self.indices[rank.position()]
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
