//! Merge policy specs into canonical entries.

use crate::{
    VersionPolicyError,
    VersionedNames,
    has_negated_entry,
    parse_version_policy_rule,
};
use node_semver::npm;
use std::cmp::Ordering;

/// Merge a list of package-version-policy specs into one canonical entry per
/// package, preserving first-seen package order. Specs for the same package
/// are combined: a bare name/pattern absorbs any version-specific specs for
/// that package (every version excluded); otherwise the exact versions are
/// deduplicated, sorted by semver, and joined into a single `name@v1 || v2`
/// entry. Keeps `minimumReleaseAgeExclude` canonical when `pnpm audit --fix`
/// appends patched versions. Beside a `!` entry, which may take the bare name
/// back out, versions stay a separate entry.
pub fn merge_package_version_specs<Iter, Spec>(
    specs: Iter,
) -> Result<Vec<String>, VersionPolicyError>
where
    Iter: IntoIterator<Item = Spec>,
    Spec: AsRef<str>,
{
    let specs: Vec<Spec> = specs.into_iter().collect();
    let absorbs = !has_negated_entry(&specs);
    // `None` => a bare name/pattern matched (every version); `Some(vec)` =>
    // the accumulated exact versions in first-seen order.
    let mut by_package: MergedSpecs = indexmap::IndexMap::new();
    for spec in &specs {
        let parsed =
            parse_version_policy_rule(spec.as_ref(), VersionedNames::LiteralOrScopedPattern)?;
        let name = parsed.package_name.to_string();
        let entry = if absorbs || parsed.exact_versions.is_empty() {
            MergedEntry::Package(name)
        } else {
            MergedEntry::Versions(name)
        };
        absorb_spec(&mut by_package, entry, parsed.exact_versions);
    }
    Ok(by_package
        .into_iter()
        .map(|(MergedEntry::Package(name) | MergedEntry::Versions(name), versions)| {
            render_merged_spec(name, versions)
        })
        .collect())
}

type MergedSpecs = indexmap::IndexMap<MergedEntry, Option<Vec<String>>>;

/// The entry a spec merges into, by package name.
#[derive(PartialEq, Eq, Hash)]
enum MergedEntry {
    /// Holds every spec of the package. A bare one absorbs the versions.
    Package(String),
    /// Holds the versions apart from a bare spec that a `!` entry may cancel.
    Versions(String),
}

/// Fold one parsed spec into the accumulator.
fn absorb_spec(by_package: &mut MergedSpecs, entry: MergedEntry, exact_versions: Vec<String>) {
    let Some(slot) = by_package.get_mut(&entry) else {
        let versions = (!exact_versions.is_empty()).then_some(exact_versions);
        by_package.insert(entry, versions);
        return;
    };
    if exact_versions.is_empty() {
        *slot = None;
        return;
    }
    let Some(existing) = slot else { return };
    existing.extend(exact_versions);
}

/// One package's canonical entry: the bare name, or `name@v1 || v2` with the
/// versions in semver order.
pub(crate) fn render_merged_spec(name: String, versions: Option<Vec<String>>) -> String {
    let Some(mut versions) = versions else { return name };
    versions.sort_by(|left, right| {
        npm::compare(left, right, false)
            .unwrap_or(Ordering::Equal)
            .then_with(|| left.cmp(right))
    });
    versions.dedup();
    format!("{name}@{}", versions.join(" || "))
}
