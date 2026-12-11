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

use miette::IntoDiagnostic;
use pnpm_config::Config;

use crate::cli_args::audit::{
    AuditAdvisory,
    is_range_subset,
    min_version_from_range,
    patched_range_for_style,
    report::sanitize_control_chars,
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
    /// governs packages with no advisory, a value with no computable lowest
    /// version to keep the rewrite on, or a package whose patched ranges all
    /// allow a vulnerable version.
    pub(crate) unresolved: Vec<String>,
    /// Ids of the advisories whose patched range a rewrite uses.
    pub(crate) fixing_advisories: BTreeSet<String>,
}

/// Fix the existing overrides that still pin `advisories`' packages to a
/// vulnerable version. Such an override shadows the added fix: it may
/// outrank the added `name@vulnerable-range` override, or apply to edges that
/// override never matches.
///
/// An override qualifies when its target matches an advisory's package and
/// its value is a semver range that allows a vulnerable version. The new
/// value is the lowest patched range of the package that allows no
/// vulnerable version of it and is not below the lowest version the old
/// value allows. A convergence selector (`name@`) gets the bare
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
            OverrideFix::Replace { value, advisory_id } => {
                fixes.rewritten.insert(selector.clone(), value);
                fixes.fixing_advisories.insert(advisory_id);
            }
            OverrideFix::Unresolved => fixes.unresolved.push(selector.clone()),
            OverrideFix::NotNeeded => {}
        }
    }
    fixes
}

enum OverrideFix {
    NotNeeded,
    Replace {
        value: String,
        advisory_id: String,
    },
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
    if !package_advisories.allows_vulnerable(&value_range) {
        return OverrideFix::NotNeeded;
    }
    if target.name.contains('*') {
        return OverrideFix::Unresolved;
    }
    let style = if target.bare_specifier.as_deref() == Some("") {
        RangeSpecStyle::Patch
    } else {
        range_spec_style
    };
    let Some(floor) = value_range.min_version() else {
        return OverrideFix::Unresolved;
    };
    package_advisories
        .safe_patched_range(&floor, style)
        .map_or(OverrideFix::Unresolved, |(value, advisory_id)| OverrideFix::Replace {
            value,
            advisory_id: advisory_id.to_string(),
        })
}

/// One advisory's vulnerable range and, when it has a fix, its patched range
/// with that range's minimum version.
struct ParsedAdvisory<'a> {
    id: &'a str,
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
            .iter()
            .filter(|(_, advisory)| matcher.matches(&advisory.module_name))
            .filter_map(|(id, advisory)| {
                let vulnerable = advisory.vulnerable_versions.parse::<Range>().ok()?;
                let patched = advisory.patched_versions
                    .as_deref()
                    .and_then(|patched| Some((min_version_from_range(patched)?, patched)));
                Some(ParsedAdvisory { id, vulnerable, patched })
            })
            .collect();
        Self { advisories }
    }

    fn allows_vulnerable(&self, range: &Range) -> bool {
        self.advisories
            .iter()
            .any(|advisory| advisory.vulnerable.allows_any(range))
    }

    /// The lowest patched range, in `style`, whose minimum version is at
    /// least `floor` and that allows no vulnerable version. `None` when no
    /// patched range qualifies. The floor keeps a rewrite from downgrading
    /// the release line the old value pins. Returns the range with the id of
    /// the advisory it comes from.
    fn safe_patched_range(
        &self,
        floor: &Version,
        style: RangeSpecStyle,
    ) -> Option<(String, &'a str)> {
        let mut candidates: Vec<(&Version, &str, &'a str)> = self.advisories
            .iter()
            .filter_map(|advisory| {
                let (min, patched) = advisory.patched.as_ref()?;
                Some((min, *patched, advisory.id))
            })
            .filter(|(min, _, _)| *min >= floor)
            .collect();
        candidates.sort_by_key(|(min, _, _)| *min);
        candidates
            .into_iter()
            .map(|(_, patched, id)| (patched_range_for_style(patched, style), id))
            .find(|(candidate, _)| {
                candidate
                    .parse::<Range>()
                    .is_ok_and(|range| !self.allows_vulnerable(&range))
            })
    }
}

/// Run [`fix_existing_overrides`] over the workspace's overrides with the
/// configured save style.
pub(crate) fn existing_override_fixes(
    config: &Config,
    advisories: &BTreeMap<String, AuditAdvisory>,
    added: &BTreeMap<String, String>,
) -> ExistingOverrideFixes {
    config.overrides
        .as_ref()
        .map(|existing| {
            fix_existing_overrides(
                existing,
                &config.hook_added_overrides,
                added,
                advisories,
                RangeSpecStyle::from_save_options(config.save_exact, config.save_prefix.as_deref()),
            )
        })
        .unwrap_or_default()
}

/// Write the `added` overrides and the rewritten existing ones to the
/// workspace manifest.
pub(crate) fn write_overrides(
    settings_dir: &std::path::Path,
    added: &BTreeMap<String, String>,
    existing_fixes: &ExistingOverrideFixes,
) -> miette::Result<()> {
    let entries = existing_fixes.rewritten
        .iter()
        .chain(added)
        .map(|(key, value)| (key.as_str(), value.as_str()));
    pnpm_workspace_manifest_writer::set_overrides(settings_dir, entries)
        .map_err(miette::Report::new)
        .map_err(|err| err.wrap_err("write overrides to pnpm-workspace.yaml"))
}

/// The user-facing summary of the override fix. "No fixes were made" leads
/// it when nothing was written.
pub(crate) fn override_fix_summary(
    added: &BTreeMap<String, String>,
    existing_fixes: &ExistingOverrideFixes,
) -> miette::Result<String> {
    let ExistingOverrideFixes { rewritten, unresolved, .. } = existing_fixes;
    let mut sections = Vec::new();
    if !added.is_empty() {
        let json = serde_json::to_string_pretty(added).into_diagnostic()?;
        sections.push(format!(
            "{} overrides were added to pnpm-workspace.yaml to fix vulnerabilities.\nRun \"pnpm install\" to apply the fixes.\n\nThe added overrides:\n{json}",
            added.len(),
        ));
    }
    if !rewritten.is_empty() {
        let json = serde_json::to_string_pretty(rewritten).into_diagnostic()?;
        sections.push(format!(
            "{} existing overrides were updated because they allowed a vulnerable version:\n{json}",
            rewritten.len(),
        ));
    }
    if sections.is_empty() {
        sections.push("No fixes were made".to_string());
    }
    if !unresolved.is_empty() {
        let selectors: Vec<String> = unresolved
            .iter()
            .map(|selector| sanitize_control_chars(selector))
            .collect();
        sections.push(format!(
            "{} existing overrides still allow a vulnerable version and need a manual update:\n{}",
            unresolved.len(),
            selectors.join("\n"),
        ));
    }
    Ok(sections.join("\n\n"))
}
