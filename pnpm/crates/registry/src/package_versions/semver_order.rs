//! A packument's versions parsed once and ranked by semver precedence.
//!
//! Range picks compare versions by semver, but [`PackageVersions`] keeps
//! them in lexical order of their strings. [`SemverOrder`] parses each
//! version once and holds the result in parallel columns ordered from the
//! highest version to the lowest: a pick walks the parsed versions and
//! stops at the first one it accepts, reading a version's [`VersionIndex`]
//! only to reach its slot.

use super::PackageVersions;
use node_semver::Version;

/// The position of a version in its [`PackageVersions`], which lists
/// versions in lexical order of their strings. An index names a version
/// only in the [`PackageVersions`] it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VersionIndex(u32);

impl VersionIndex {
    pub(super) fn from_position(position: usize) -> Self {
        VersionIndex(u32::try_from(position).expect("a packument lists fewer than 2^32 versions"))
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
        SemverRank(u32::try_from(position).expect("a packument lists fewer than 2^32 versions"))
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
                Some((Version::parse(key).ok()?, VersionIndex::from_position(position)))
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

#[cfg(test)]
mod tests;
