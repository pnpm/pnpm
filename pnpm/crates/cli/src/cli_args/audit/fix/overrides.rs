use std::collections::{
    BTreeMap,
    BTreeSet,
    HashMap,
};

use indexmap::IndexMap;
use node_semver::{
    Range,
    Version,
};
use pnpm_config_parse_overrides::parse_pkg_and_parent_selector;
use pnpm_matcher::WildcardMatcher;
use pnpm_registry::RangeSpecStyle;
use pnpm_semver_include_prerelease::parse_strict_semver_range;

use crate::cli_args::audit::{
    AuditAdvisory,
    is_range_subset,
    min_version_from_range,
    patched_range_for_style,
};

/// Build the override map from fixable advisories, omitting entries
/// whose vulnerable ranges are subsumed by another advisory for the same package.
#[allow(dead_code, reason = "called by audit remediation tests")]
pub(crate) fn create_overrides(
    advisories: &BTreeMap<String, AuditAdvisory>,
    range_spec_style: RangeSpecStyle,
) -> BTreeMap<String, String> {
    let pruned = prune_subsumed_advisories(advisories);
    create_overrides_from_pruned(&pruned, range_spec_style)
}

pub(crate) fn create_overrides_from_pruned(
    advisories: &BTreeMap<String, AuditAdvisory>,
    range_spec_style: RangeSpecStyle,
) -> BTreeMap<String, String> {
    let mut overrides = BTreeMap::new();
    for advisory in advisories.values() {
        let Some(patched) = advisory.patched_versions.as_deref() else { continue };
        let key = format!("{}@{}", advisory.module_name, advisory.vulnerable_versions);
        overrides.insert(key, patched_range_for_style(patched, range_spec_style));
    }
    overrides
}

/// Filter out advisories whose vulnerable ranges are subsumed by another advisory
/// for the same package with an equal or greater minimum patched version.
pub(crate) fn prune_subsumed_advisories(
    advisories: &BTreeMap<String, AuditAdvisory>,
) -> BTreeMap<String, AuditAdvisory> {
    let mut by_module: HashMap<&str, Vec<(&str, &AuditAdvisory)>> = HashMap::new();
    for (id, advisory) in advisories {
        by_module
            .entry(&advisory.module_name)
            .or_default()
            .push((id.as_str(), advisory));
    }

    let mut result = BTreeMap::new();
    for module_advisories in by_module.values() {
        for (id, advisory) in filter_unsubsumed_advisories(module_advisories) {
            result.insert((*id).to_string(), (*advisory).clone());
        }
    }
    result
}

fn filter_unsubsumed_advisories<'a>(
    advisories: &[(&'a str, &'a AuditAdvisory)],
) -> Vec<(&'a str, &'a AuditAdvisory)> {
    if advisories.len() <= 1 {
        return advisories.to_vec();
    }
    advisories
        .iter()
        .enumerate()
        .filter(|&(candidate_index, &(_, candidate))| {
            !advisories
                .iter()
                .enumerate()
                .any(|(other_index, &(_, other))| {
                    is_advisory_subsumed(candidate, candidate_index, other, other_index)
                })
        })
        .map(|(_, item)| *item)
        .collect()
}

fn is_advisory_subsumed(
    candidate: &AuditAdvisory,
    candidate_index: usize,
    other: &AuditAdvisory,
    other_index: usize,
) -> bool {
    if candidate_index == other_index {
        return false;
    }
    let (Some(candidate_patched), Some(other_patched)) =
        (&candidate.patched_versions, &other.patched_versions)
    else {
        return false;
    };
    let candidate_range = candidate.vulnerable_versions.trim();
    let other_range = other.vulnerable_versions.trim();

    if !is_range_subset(candidate_range, other_range) {
        return false;
    }

    let (Some(candidate_min), Some(other_min)) =
        (min_version_from_range(candidate_patched), min_version_from_range(other_patched))
    else {
        return false;
    };

    if other_min < candidate_min {
        return false;
    }

    if is_range_subset(other_range, candidate_range) {
        if other_min > candidate_min {
            return true;
        }
        return candidate_index > other_index;
    }

    true
}

/// How [`fix_existing_overrides`] handled the existing overrides that still
/// allow a vulnerable version.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ExistingOverrideFixes {
    /// `selector → new value` of each rewritten override.
    pub(crate) rewritten: BTreeMap<String, String>,
    /// Selectors no single value can fix: a wildcard target, which also
    /// governs packages with no advisory, or a package whose patched ranges
    /// all allow a vulnerable version.
    pub(crate) unresolved: Vec<String>,
}

/// Fix the existing overrides that still pin `advisories`' packages to a
/// vulnerable version. Such an override shadows the added fix: it may
/// outrank the added `name@vulnerable-range` override, or apply to edges that
/// override never matches.
///
/// An override qualifies when its target matches an advisory's package and
/// its value is a semver range that allows a vulnerable version. The new
/// value is the lowest patched range of the package that allows no
/// vulnerable version of it. A convergence selector (`name@`) gets the bare
/// version it requires. `skipped` selectors (such as those an `updateConfig`
/// hook added, which the workspace manifest does not declare) and the
/// selectors `added` already sets are left out.
pub(crate) fn fix_existing_overrides(
    existing: &IndexMap<String, String>,
    skipped: &BTreeSet<String>,
    added: &BTreeMap<String, String>,
    advisories: &BTreeMap<String, AuditAdvisory>,
    range_spec_style: RangeSpecStyle,
) -> ExistingOverrideFixes {
    let mut fixes = ExistingOverrideFixes::default();
    let candidates = existing
        .iter()
        .filter(|(selector, _)| !skipped.contains(*selector) && !added.contains_key(*selector));
    for (selector, value) in candidates {
        match fix_for_override(selector, value, advisories, range_spec_style) {
            OverrideFix::Replace(replacement) => {
                fixes.rewritten.insert(selector.clone(), replacement);
            }
            OverrideFix::Unresolved => fixes.unresolved.push(selector.clone()),
            OverrideFix::NotNeeded => {}
        }
    }
    fixes
}

enum OverrideFix {
    NotNeeded,
    Replace(String),
    /// No single value fixes the override.
    Unresolved,
}

fn fix_for_override(
    selector: &str,
    value: &str,
    advisories: &BTreeMap<String, AuditAdvisory>,
    range_spec_style: RangeSpecStyle,
) -> OverrideFix {
    let Ok((_, target)) = parse_pkg_and_parent_selector(selector) else {
        return OverrideFix::NotNeeded;
    };
    let Some(value_range) = parse_strict_semver_range(value) else {
        return OverrideFix::NotNeeded;
    };
    let package_advisories = PackageAdvisories::new(&target.name, advisories);
    let Some(floor) = package_advisories.required_fix(&value_range) else {
        return OverrideFix::NotNeeded;
    };
    if target.name.contains('*') {
        return OverrideFix::Unresolved;
    }
    let style = if target.bare_specifier.as_deref() == Some("") {
        RangeSpecStyle::Patch
    } else {
        range_spec_style
    };
    package_advisories
        .safe_patched_range(&floor, style)
        .map_or(OverrideFix::Unresolved, OverrideFix::Replace)
}

/// One advisory's vulnerable range and, when it has a fix, its patched range
/// with that range's minimum version.
struct ParsedAdvisory<'a> {
    vulnerable: Range,
    patched: Option<(Version, &'a str)>,
}

/// The advisories whose package a target name pattern matches.
struct PackageAdvisories<'a> {
    advisories: Vec<ParsedAdvisory<'a>>,
}

impl<'a> PackageAdvisories<'a> {
    /// Vulnerable ranges are parsed the way the audit report matches
    /// installed versions against them, so both agree on what is vulnerable.
    fn new(target_name: &str, advisories: &'a BTreeMap<String, AuditAdvisory>) -> Self {
        let matcher = WildcardMatcher::new(target_name);
        let advisories = advisories
            .values()
            .filter(|advisory| matcher.matches(&advisory.module_name))
            .filter_map(|advisory| {
                let vulnerable = advisory.vulnerable_versions.parse::<Range>().ok()?;
                let patched = advisory.patched_versions
                    .as_deref()
                    .and_then(|patched| Some((min_version_from_range(patched)?, patched)));
                Some(ParsedAdvisory { vulnerable, patched })
            })
            .collect();
        Self { advisories }
    }

    fn allows_vulnerable(&self, range: &Range) -> bool {
        self.advisories
            .iter()
            .any(|advisory| advisory.vulnerable.allows_any(range))
    }

    /// The lowest version a fix for `value_range` must reach: the highest
    /// patched version among the advisories `value_range` overlaps. `None`
    /// when it overlaps none.
    fn required_fix(&self, value_range: &Range) -> Option<Version> {
        let overlapping: Vec<&ParsedAdvisory> = self.advisories
            .iter()
            .filter(|advisory| advisory.vulnerable.allows_any(value_range))
            .collect();
        if overlapping.is_empty() {
            return None;
        }
        Some(
            overlapping
                .iter()
                .filter_map(|advisory| advisory.patched.as_ref().map(|(min, _)| min.clone()))
                .max()
                .unwrap_or_else(|| Version::from((0, 0, 0))),
        )
    }

    /// The lowest patched range, in `style`, whose minimum version is at
    /// least `floor` and that allows no vulnerable version. `None` when no
    /// patched range qualifies.
    fn safe_patched_range(&self, floor: &Version, style: RangeSpecStyle) -> Option<String> {
        let mut candidates: Vec<&(Version, &str)> = self.advisories
            .iter()
            .filter_map(|advisory| advisory.patched.as_ref())
            .filter(|(min, _)| min >= floor)
            .collect();
        candidates.sort_by(|(lhs, _), (rhs, _)| lhs.cmp(rhs));
        candidates
            .into_iter()
            .map(|(_, patched)| patched_range_for_style(patched, style))
            .find(|candidate| {
                candidate
                    .parse::<Range>()
                    .is_ok_and(|range| !self.allows_vulnerable(&range))
            })
    }
}
