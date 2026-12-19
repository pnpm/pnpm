//! npm `semver` version and range semantics, built on `node_semver`.

pub use exact_version::parse_exact_version;
pub use operator_spacing::glue_operators_to_versions;
pub use semver_range::{
    ANY_VERSION_RANGE,
    is_any_version_range,
    is_valid_semver_range,
    parse_strict_semver_range,
};
pub use subset::{
    ParsedSemverRange,
    is_semver_subset,
};
pub use version_change::{
    VersionChange,
    classify_version_change,
    split_at_changed_field,
};

use node_semver::{
    Range,
    Version,
};
use semver_range::{
    NULL_SET_COMPARATOR,
    desugar_include_prerelease_range,
};

mod exact_version;
mod operator_spacing;
mod semver_range;
mod subset;
mod version_change;

/// A semver range evaluated the way npm's `semver` does with
/// `includePrerelease: true`.
///
/// The option does two things, and only the first is what its name
/// suggests. It drops the rule that a prerelease is eligible only for
/// comparators carrying a prerelease of the same `major.minor.patch`.
/// Separately, it lowers a bound npm itself synthesized for an omitted
/// component to that version's `-0` prerelease: `^18.x` becomes
/// `>=18.0.0-0`, while the explicit `^18.0.0` stays `>=18.0.0` and goes
/// on rejecting `18.0.0-rc.1`.
///
/// [`Range::satisfies`] hardcodes the eligibility rule and exposes no
/// options, so neither half can be reached through it.
pub struct IncludePrereleaseRange {
    /// The `||`-separated alternatives. A version satisfies the range
    /// when it satisfies every comparator of any one alternative; an
    /// alternative with no comparators is npm's `*`.
    alternatives: Vec<Vec<Range>>,
}

impl IncludePrereleaseRange {
    /// Parses `range` the way npm's strict parser does. A range npm
    /// rejects is satisfied by nothing; [`Self::try_parse`] tells it apart.
    #[must_use]
    pub fn parse(range: &str) -> Self {
        Self::try_parse(range).unwrap_or(IncludePrereleaseRange { alternatives: Vec::new() })
    }

    /// Parses `range` the way npm's strict parser does, or returns `None`
    /// when npm rejects any one of its comparators.
    #[must_use]
    pub fn try_parse(range: &str) -> Option<Self> {
        let alternatives = desugar_include_prerelease_range(range)?
            .iter()
            .filter(|set| {
                !set.iter()
                    .any(|comp| comp == NULL_SET_COMPARATOR)
            })
            .map(|set| parse_comparators(set))
            .collect::<Option<_>>()?;
        Some(IncludePrereleaseRange { alternatives })
    }

    /// Whether `version` lies inside any one of the range's
    /// `||`-separated alternatives, under no prerelease eligibility rule.
    #[must_use]
    pub fn satisfies(&self, version: &Version) -> bool {
        // The eligibility rule `includePrerelease` drops only ever
        // excludes prereleases, so for a release `node_semver` already
        // answers with the endpoint test, and answers it without the
        // single-version range the prerelease path has to build.
        if !version.is_prerelease() {
            return self.alternatives
                .iter()
                .any(|alternative| {
                    alternative
                        .iter()
                        .all(|comparator| comparator.satisfies(version))
                });
        }
        // Overlap with a single-version range is the endpoint test
        // [`Range::satisfies`] does, minus the eligibility rule.
        let Ok(point) = version.to_string().parse::<Range>() else { return false };
        self.alternatives
            .iter()
            .any(|alternative| {
                alternative
                    .iter()
                    .all(|comparator| comparator.allows_any(&point))
            })
    }
}

fn parse_comparators(set: &[String]) -> Option<Vec<Range>> {
    set.iter()
        .filter(|comp| !comp.is_empty())
        .map(|comp| comp.parse())
        .map(Result::ok)
        .collect()
}

#[cfg(test)]
mod tests;
