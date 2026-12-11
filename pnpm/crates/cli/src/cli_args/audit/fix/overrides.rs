use std::collections::{
    BTreeMap,
    BTreeSet,
    HashMap,
};

use indexmap::IndexMap;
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

/// Rewrite the existing overrides that still pin `advisories`' packages to a
/// vulnerable version. Such an override shadows the fix: it may outrank the
/// added `name@vulnerable-range` override, or apply to edges that override
/// never matches. Returns `selector → new value` for each rewritten override.
///
/// An override qualifies when its target name matches the advisory's package
/// and its value is a semver range that allows a vulnerable version. The
/// value becomes the patched range of the advisory with the highest patched
/// version among those it allows. `skipped` selectors (such as those an
/// `updateConfig` hook added, which the workspace manifest does not declare)
/// and the selectors `added` already sets are left out.
pub(crate) fn rewrite_vulnerable_overrides(
    existing: &IndexMap<String, String>,
    skipped: &BTreeSet<String>,
    added: &BTreeMap<String, String>,
    advisories: &BTreeMap<String, AuditAdvisory>,
    range_spec_style: RangeSpecStyle,
) -> BTreeMap<String, String> {
    existing
        .iter()
        .filter(|(selector, _)| !skipped.contains(*selector) && !added.contains_key(*selector))
        .filter_map(|(selector, value)| {
            let patched = highest_patched_range_allowed_by(selector, value, advisories)?;
            Some((selector.clone(), patched_range_for_style(patched, range_spec_style)))
        })
        .collect()
}

fn highest_patched_range_allowed_by<'a>(
    selector: &str,
    value: &str,
    advisories: &'a BTreeMap<String, AuditAdvisory>,
) -> Option<&'a str> {
    let (_, target) = parse_pkg_and_parent_selector(selector).ok()?;
    let value_range = parse_strict_semver_range(value)?;
    let target_name = WildcardMatcher::new(&target.name);
    advisories
        .values()
        .filter(|advisory| target_name.matches(&advisory.module_name))
        .filter(|advisory| {
            parse_strict_semver_range(&advisory.vulnerable_versions)
                .is_some_and(|vulnerable| vulnerable.allows_any(&value_range))
        })
        .filter_map(|advisory| {
            let patched = advisory.patched_versions.as_deref()?;
            Some((min_version_from_range(patched)?, patched))
        })
        .max_by(|(lhs, _), (rhs, _)| lhs.cmp(rhs))
        .map(|(_, patched)| patched)
}
