//! Drop the entries and versions a policy list no longer needs.

use super::{
    VersionedNames,
    has_negated_entry,
    merge::render_merged_spec,
    parse_version_policy_rule,
    policy_version_key,
};

/// Package name → the exact versions the freshly resolved lockfile
/// records for it. A package resolved only from a non-semver source
/// (git, tarball, `file:`) maps to an empty set: its presence can still
/// be confirmed, but no exact version can. Input of
/// [`drop_unresolved_package_version_specs`].
pub type ResolvedPackageVersions =
    std::collections::BTreeMap<String, std::collections::BTreeSet<String>>;

/// The `minimumReleaseAgeExcludePrune` pass over a
/// `minimumReleaseAgeExclude` list: prune every spec against `resolved`,
/// the versions the lockfile written by the just-finished install
/// records. Entry order is preserved.
///
/// - `name@v1 || v2` keeps the resolved versions only; a narrowed entry
///   is rewritten in semver order with ` || ` between versions.
///   An emptied entry is dropped.
/// - A bare `name` (no version part, no `*`) is dropped when the
///   lockfile no longer resolves the package at all.
/// - Bare names stay when a list with a `!` entry would lose its last name
///   or pattern. The `!` entry would then cover every other package.
/// - Name patterns and specs that fail parsing are kept
///   verbatim, the pass never rejects a hand-written entry.
#[must_use]
pub fn drop_unresolved_package_version_specs(
    specs: &[String],
    resolved: &ResolvedPackageVersions,
) -> Vec<String> {
    prune_package_version_specs(specs, resolved)
        .into_iter()
        .flatten()
        .collect()
}

/// The result of [`drop_unresolved_package_version_specs`] for each spec, with
/// `None` for a dropped one.
#[must_use]
pub fn prune_package_version_specs(
    specs: &[String],
    resolved: &ResolvedPackageVersions,
) -> Vec<Option<String>> {
    let pruned: Vec<Option<String>> = specs
        .iter()
        .map(|spec| drop_unresolved_spec(spec, resolved))
        .collect();
    if !has_negated_entry(specs)
        || pruned
            .iter()
            .flatten()
            .any(|spec| selects_names(spec))
    {
        return pruned;
    }
    specs
        .iter()
        .zip(pruned)
        .map(|(spec, pruned)| if selects_names(spec) { Some(spec.clone()) } else { pruned })
        .collect()
}

/// Prune against one project's lockfile while allowing other projects to
/// account for entries retained in a workspace-wide policy.
#[must_use]
pub fn prune_project_version_specs(
    recorded: &[String],
    retained: &[String],
    resolved: &ResolvedPackageVersions,
) -> Vec<String> {
    let mut possible = resolved.clone();
    for spec in retained {
        let Ok(rule) = parse_version_policy_rule(spec, VersionedNames::LiteralOrScopedPattern)
        else {
            continue;
        };
        possible
            .entry(rule.package_name.to_string())
            .or_default()
            .extend(rule.exact_versions);
    }
    drop_unresolved_package_version_specs(recorded, &possible)
}

/// `specs` without the exact versions in `dropped`, except for those
/// `retained` still names.
#[must_use]
pub fn drop_package_version_specs(
    specs: &[String],
    dropped: &ResolvedPackageVersions,
    retained: &[String],
) -> Vec<String> {
    let mut kept = ResolvedPackageVersions::new();
    for spec in specs {
        let Ok(rule) = parse_version_policy_rule(spec, VersionedNames::Literal) else { continue };
        kept.entry(rule.package_name.to_string())
            .or_default()
            .extend(rule.exact_versions);
    }
    for (name, versions) in dropped {
        if let Some(kept) = kept.get_mut(name) {
            for version in versions {
                kept.remove(policy_version_key(version));
            }
        }
    }
    prune_project_version_specs(specs, retained, &kept)
}

/// Selectors that pruning would drop or narrow.
pub fn unused_package_version_specs<'a>(
    specs: &'a [String],
    resolved: &ResolvedPackageVersions,
) -> impl Iterator<Item = &'a str> {
    specs
        .iter()
        .zip(prune_package_version_specs(specs, resolved))
        .filter(|(spec, pruned)| pruned.as_ref() != Some(*spec))
        .map(|(spec, _)| spec.as_str())
}

fn selects_names(spec: &str) -> bool {
    parse_version_policy_rule(spec, VersionedNames::LiteralOrScopedPattern)
        .is_ok_and(|rule| rule.selects_names())
}

fn drop_unresolved_spec(spec: &str, resolved: &ResolvedPackageVersions) -> Option<String> {
    let Ok(parsed) = parse_version_policy_rule(spec, VersionedNames::LiteralOrScopedPattern) else {
        return Some(spec.to_string());
    };
    if parsed.package_name.starts_with('!') || parsed.package_name.contains(['*', '?']) {
        return Some(spec.to_string());
    }
    let resolved_versions = resolved.get(parsed.package_name)?;
    if parsed.exact_versions.is_empty() {
        return Some(spec.to_string());
    }
    let mut kept = parsed.exact_versions;
    let original_len = kept.len();
    kept.retain(|version| {
        if resolved_versions.contains(version) {
            return true;
        }
        let prefix = format!("{version}+");
        resolved_versions
            .range(prefix.clone()..)
            .take_while(|resolved| resolved.starts_with(&prefix))
            .any(|resolved| policy_version_key(resolved) == version)
    });
    if kept.is_empty() {
        return None;
    }
    if kept.len() == original_len {
        return Some(spec.to_string());
    }
    Some(render_merged_spec(parsed.package_name.to_string(), Some(kept)))
}
