use super::{
    Package,
    Range,
    Version,
    VersionSelectorEntry,
    VersionSelectorType,
    VersionSelectors,
    semver_range::cached_range,
    semver_satisfies_loose,
};
use derive_more::{
    Add,
    AddAssign,
};
use pipe_trait::Pipe;
use pnpm_registry::{
    PackageVersions,
    VersionIndex,
};
use pnpm_resolving_resolver_base::RESOLVED_VERSION_SELECTOR_WEIGHT;
use std::cmp::Ordering;

/// An exact preferred version that satisfies the range but is absent from
/// `meta` can only be learned from the registry.
pub(crate) fn cached_meta_misses_preferred_version(
    meta: &Package,
    version_range: &str,
    preferred_version_selectors: Option<&VersionSelectors>,
) -> bool {
    let Some(selectors) = preferred_version_selectors else {
        return false;
    };
    selectors
        .iter()
        .any(|(selector, entry)| {
            if selector == version_range {
                return false;
            }
            let (selector_type, _) = selector_info(entry);
            selector_type == VersionSelectorType::Version
                && semver_satisfies_loose(selector, version_range)
                && !meta.versions.contains_key(selector)
        })
}

/// The exact selector a pick for `version_range` is proven to land on,
/// whatever the registry publishes after the packument was cached. Each
/// exact selector that satisfies the range is guaranteed its own weight plus
/// every preferred range it satisfies; an out-of-range one is discarded by
/// max/min satisfying. The heaviest must exceed what the range and tag
/// selectors could give any other version, and every other exact selector
/// must stay below it even with every tag's weight added, so a tie never
/// qualifies. `None` when no exact selector satisfies the range, a selector
/// is zero-weighted (the prioritizer's replaceable seed sentinel), or the
/// proof does not hold.
pub(crate) fn dominant_lockfile_version(
    version_range: &str,
    preferred_version_selectors: Option<&VersionSelectors>,
) -> Option<String> {
    let (mut exact, mut ranges, mut tags) = (Vec::new(), Vec::new(), 0_u64);
    for (selector, entry) in preferred_version_selectors? {
        match selector_info(entry) {
            _ if selector == version_range => {}
            (_, 0) => return None,
            (VersionSelectorType::Version, weight)
                if semver_satisfies_loose(selector, version_range) =>
            {
                exact.push((selector, u64::from(weight)));
            }
            (VersionSelectorType::Version, _) => {}
            (VersionSelectorType::Range, weight) => ranges.push((selector, u64::from(weight))),
            (VersionSelectorType::Tag, weight) => tags += u64::from(weight),
        }
    }
    for (version, weight) in &mut exact {
        *weight += ranges
            .iter()
            .filter(|range| semver_satisfies_loose(version, range.0))
            .map(|range| range.1)
            .sum::<u64>();
    }
    let movable = tags
        + ranges
            .iter()
            .map(|range| range.1)
            .sum::<u64>();
    let &(winner, top) = exact.iter().max_by_key(|(_, weight)| *weight)?;
    let others_stay_below = exact
        .iter()
        .all(|&(version, weight)| version == winner || weight + tags < top);
    (top > movable && others_stay_below).then(|| winner.clone())
}

pub(super) fn selector_info(entry: &VersionSelectorEntry) -> (VersionSelectorType, u32) {
    match entry {
        VersionSelectorEntry::Plain(selector_type) => {
            (*selector_type, RESOLVED_VERSION_SELECTOR_WEIGHT)
        }
        VersionSelectorEntry::Weighted(weighted) => (weighted.selector_type, weighted.weight),
    }
}

/// How strongly a preference table favors a version: the sum of the
/// weights of the preferred selectors that name it. The sum is a `u64`
/// because thousands of manifest ranges matching one version add up past
/// `u32::MAX`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Add, AddAssign)]
pub(super) struct PreferenceWeight(u64);

impl From<u32> for PreferenceWeight {
    fn from(selector_weight: u32) -> Self {
        selector_weight.pipe(u64::from).pipe(PreferenceWeight)
    }
}

/// The version a preferred pick lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PreferredPick<'meta> {
    /// A version the packument lists.
    Listed(VersionIndex),
    /// A dist-tag target the packument does not list.
    Unlisted(&'meta str),
}

impl<'meta> PreferredPick<'meta> {
    pub(super) fn version(self, versions: &'meta PackageVersions) -> &'meta str {
        match self {
            PreferredPick::Listed(index) => versions.key(index),
            PreferredPick::Unlisted(version) => version,
        }
    }
}

/// A version the packument lists that satisfies the requested range.
struct ListedCandidate<'meta> {
    index: VersionIndex,
    semver: &'meta Version,
    weight: PreferenceWeight,
}

/// A dist-tag target that satisfies the requested range but that the
/// packument does not list. A pick can still land on it.
struct UnlistedCandidate<'meta> {
    version: &'meta str,
    semver: Version,
    weight: PreferenceWeight,
}

/// The versions a preferred pick chooses among, weighted by the
/// preferred selectors that name them.
///
/// A pick only ever lands on a version that satisfies the requested
/// range, so the table holds only those. Every satisfying version starts
/// at weight zero and gains the weight of each selector that names it.
/// The pick then takes the heaviest weight and chooses among the versions
/// that carry it.
///
/// The listed candidates keep the order [`pnpm_registry::SemverOrder`]
/// ranks them in, from the highest version to the lowest, so a `range`
/// selector updates every weight in one pass over the parsed versions.
pub(super) struct PreferenceTable<'meta> {
    versions: &'meta PackageVersions,
    listed: Vec<ListedCandidate<'meta>>,
    unlisted: Vec<UnlistedCandidate<'meta>>,
}

impl<'meta> PreferenceTable<'meta> {
    /// Weigh the versions of `meta` that satisfy `version_range` by every
    /// selector in `preferred_version_selectors` except the range itself.
    /// `None` when the range does not parse, since nothing satisfies it.
    pub(super) fn new(
        meta: &'meta Package,
        version_range: &str,
        preferred_version_selectors: &'meta VersionSelectors,
    ) -> Option<Self> {
        let range = cached_range(version_range)?;
        let mut table = PreferenceTable::unweighted(&meta.versions, &range);
        for (selector, entry) in preferred_version_selectors {
            if selector != version_range {
                table.add_selector(meta, selector, entry, &range);
            }
        }
        Some(table)
    }

    /// Every listed version that satisfies `range`, at weight zero.
    fn unweighted(versions: &'meta PackageVersions, range: &Range) -> Self {
        let listed = versions
            .semver_order()
            .descending()
            .filter(|(_, semver)| semver.satisfies(range))
            .map(|(index, semver)| ListedCandidate {
                index,
                semver,
                weight: PreferenceWeight::default(),
            })
            .collect();
        PreferenceTable { versions, listed, unlisted: Vec::new() }
    }

    /// Add the weight of one preferred selector to every candidate it
    /// names.
    fn add_selector(
        &mut self,
        meta: &'meta Package,
        selector: &str,
        entry: &VersionSelectorEntry,
        range: &Range,
    ) {
        let (selector_type, weight) = selector_info(entry);
        let weight = PreferenceWeight::from(weight);
        match selector_type {
            VersionSelectorType::Tag => {
                if let Some(target) = meta.dist_tag(selector) {
                    self.add_to_tag_target(target, range, weight);
                }
            }
            VersionSelectorType::Range => {
                if let Some(selector_range) = cached_range(selector) {
                    self.add_to_range(&selector_range, weight);
                }
            }
            VersionSelectorType::Version => {
                if let Some(index) = self.versions.index_of(selector) {
                    self.add_to_listed(index, selector, weight);
                }
            }
        }
    }

    /// The heaviest weight any candidate carries, or `None` when no
    /// version satisfies the range.
    pub(super) fn heaviest(&self) -> Option<PreferenceWeight> {
        let listed = self.listed
            .iter()
            .map(|candidate| candidate.weight)
            .max();
        let unlisted = self.unlisted
            .iter()
            .map(|candidate| candidate.weight)
            .max();
        listed.max(unlisted)
    }

    /// The weight of the candidate spelled `version`, or `None` when
    /// `version` is not a candidate.
    pub(super) fn weight_of(&self, version: &str) -> Option<PreferenceWeight> {
        match self.versions.index_of(version) {
            Some(index) => {
                let semver = Version::parse(version).ok()?;
                self.position_of(index, &semver)
                    .map(|position| self.listed[position].weight)
            }
            None => self.unlisted
                .iter()
                .find(|candidate| candidate.version == version)
                .map(|candidate| candidate.weight),
        }
    }

    /// The highest candidate of `weight` that `accept` admits, or among
    /// equal versions the lexically first. A candidate the packument does
    /// not list is always admitted.
    pub(super) fn highest(
        &self,
        weight: PreferenceWeight,
        mut accept: impl FnMut(VersionIndex) -> bool,
    ) -> Option<PreferredPick<'meta>> {
        let listed = self.listed
            .iter()
            .filter(|candidate| candidate.weight == weight)
            .find(|candidate| accept(candidate.index));
        let unlisted = self.unlisted
            .iter()
            .filter(|candidate| candidate.weight == weight)
            .min_by(|left, right| {
                right.semver
                    .cmp(&left.semver)
                    .then_with(|| left.version.cmp(right.version))
            });
        self.prefer(listed, unlisted, Ordering::Greater)
    }

    /// The lowest candidate of `weight`, or among equal versions the
    /// lexically first.
    pub(super) fn lowest(&self, weight: PreferenceWeight) -> Option<PreferredPick<'meta>> {
        let listed = self.listed
            .iter()
            .rposition(|candidate| candidate.weight == weight)
            .map(|position| {
                let lowest = &self.listed[position];
                // Equal versions sit together, lexically first at the
                // lowest position.
                let tie_start = self.listed[..position]
                    .iter()
                    .rposition(|higher| higher.semver != lowest.semver)
                    .map_or(0, |different| different + 1);
                self.listed[tie_start..position]
                    .iter()
                    .find(|tied| tied.weight == weight)
                    .unwrap_or(lowest)
            });
        let unlisted = self.unlisted
            .iter()
            .filter(|candidate| candidate.weight == weight)
            .min_by(|left, right| {
                left.semver
                    .cmp(&right.semver)
                    .then_with(|| left.version.cmp(right.version))
            });
        self.prefer(listed, unlisted, Ordering::Less)
    }

    /// The better of a listed and an unlisted candidate: the one whose
    /// version compares as `wanted` against the other's, or the lexically
    /// first of equal versions.
    fn prefer(
        &self,
        listed: Option<&ListedCandidate<'meta>>,
        unlisted: Option<&UnlistedCandidate<'meta>>,
        wanted: Ordering,
    ) -> Option<PreferredPick<'meta>> {
        let listed_pick = listed.map(|candidate| PreferredPick::Listed(candidate.index));
        let (Some(listed), Some(unlisted)) = (listed, unlisted) else {
            return listed_pick.or_else(|| {
                unlisted.map(|candidate| PreferredPick::Unlisted(candidate.version))
            });
        };
        let unlisted_wins = match unlisted.semver.cmp(listed.semver) {
            Ordering::Equal => unlisted.version < self.versions.key(listed.index),
            ordering => ordering == wanted,
        };
        if unlisted_wins {
            return unlisted.version.pipe(PreferredPick::Unlisted).pipe(Some);
        }
        listed_pick
    }

    fn add_to_range(&mut self, selector_range: &Range, weight: PreferenceWeight) {
        for candidate in &mut self.listed {
            if candidate.semver.satisfies(selector_range) {
                candidate.weight += weight;
            }
        }
    }

    /// Add `weight` to the dist-tag target `version`, which may be a
    /// version the packument does not list.
    fn add_to_tag_target(&mut self, version: &'meta str, range: &Range, weight: PreferenceWeight) {
        match self.versions.index_of(version) {
            Some(index) => self.add_to_listed(index, version, weight),
            None => self.add_to_unlisted(version, range, weight),
        }
    }

    /// Add `weight` to the listed version at `index`, spelled `version`,
    /// when it is a candidate.
    fn add_to_listed(&mut self, index: VersionIndex, version: &str, weight: PreferenceWeight) {
        let Ok(semver) = Version::parse(version) else { return };
        if let Some(position) = self.position_of(index, &semver) {
            self.listed[position].weight += weight;
        }
    }

    fn add_to_unlisted(&mut self, version: &'meta str, range: &Range, weight: PreferenceWeight) {
        if let Some(candidate) = self.unlisted
            .iter_mut()
            .find(|candidate| candidate.version == version)
        {
            candidate.weight += weight;
            return;
        }
        let Ok(semver) = Version::parse(version) else { return };
        if semver.satisfies(range) {
            self.unlisted.push(UnlistedCandidate { version, semver, weight });
        }
    }

    /// Where the listed version at `index`, parsed as `semver`, sits among
    /// the candidates, or `None` when it does not satisfy the range.
    fn position_of(&self, index: VersionIndex, semver: &Version) -> Option<usize> {
        let tie_start = self.listed.partition_point(|candidate| candidate.semver > semver);
        self.listed[tie_start..]
            .iter()
            .take_while(|candidate| candidate.semver == semver)
            .position(|candidate| candidate.index == index)
            .map(|offset| tie_start + offset)
    }
}

#[cfg(test)]
mod tests;
