use super::{
    super::{
        OutdatedPackage,
        workspace::{
            DependentProject,
            OutdatedInWorkspace,
        },
    },
    dependency_type_label,
};
use std::collections::HashMap;

/// JSON output is keyed by package name. A name that occurs more than once in
/// the report, such as one package installed at several versions across a
/// workspace, is keyed by name, current version, and dependency type instead,
/// so that no entry overwrites another.
struct JsonKeys<'a> {
    counts: HashMap<&'a str, usize>,
}

impl<'a> JsonKeys<'a> {
    fn new(packages: impl Iterator<Item = &'a OutdatedPackage>) -> Self {
        let mut counts = HashMap::new();
        for pkg in packages {
            *counts.entry(pkg.package_name.as_str()).or_default() += 1;
        }
        JsonKeys { counts }
    }

    fn key(&self, pkg: &OutdatedPackage) -> String {
        if self.counts
            .get(pkg.package_name.as_str())
            .is_none_or(|&count| count == 1)
        {
            return pkg.package_name.clone();
        }
        let suffix = dependency_type_label(pkg)
            .map(|label| format!(" ({label})"))
            .unwrap_or_default();
        format!("{}@{}{suffix}", pkg.package_name, pkg.current_str())
    }
}

pub(crate) fn render_json(outdated: &[OutdatedPackage], long: bool) -> String {
    let keys = JsonKeys::new(outdated.iter());
    let mut map = serde_json::Map::new();
    for pkg in outdated {
        let dependency_type: &'static str =
            if pkg.github_action { "githubAction" } else { pkg.belongs_to.into() };
        let mut entry = serde_json::json!({
            "current": pkg.current_str(),
            "latest": pkg.target_str(),
            "wanted": pkg.wanted_str(),
            "isDeprecated": pkg.metadata.deprecated.is_some(),
            "dependencyType": dependency_type,
        });
        if long {
            entry["latestManifest"] = serde_json::json!({
                "name": pkg.package_name,
                "version": pkg.target_str(),
                "deprecated": pkg.metadata.deprecated,
                "homepage": pkg.metadata.links.homepage,
                "publishedAt": pkg.metadata.published_at.map(pnpm_time::format_millis),
            });
        }
        map.insert(keys.key(pkg), entry);
    }
    serde_json::to_string_pretty(&serde_json::Value::Object(map))
        .expect("serialize outdated report to JSON")
}

/// One entry of the recursive JSON report: a package at one current
/// version in one dependency type. Entries that differ only in their
/// target share one, which shows the first of them.
pub(crate) struct RecursiveJsonEntry<'a> {
    pub(crate) package: &'a OutdatedPackage,
    dependents: Vec<&'a DependentProject>,
}

pub(crate) fn recursive_json_entries(
    outdated: &[OutdatedInWorkspace],
) -> Vec<RecursiveJsonEntry<'_>> {
    let mut entries: Vec<RecursiveJsonEntry<'_>> = Vec::new();
    let mut entry_indexes = HashMap::new();
    for workspace_entry in outdated {
        let package = &workspace_entry.package;
        let dependency_type: &'static str = package.belongs_to.into();
        let index = *entry_indexes
            .entry((package.package_name.as_str(), package.current_str(), dependency_type))
            .or_insert_with(|| {
                entries.push(RecursiveJsonEntry { package, dependents: Vec::new() });
                entries.len() - 1
            });
        entries[index].dependents.extend(&workspace_entry.dependents);
    }
    entries
}

fn recursive_entry_value(entry: &RecursiveJsonEntry<'_>, long: bool) -> serde_json::Value {
    let package = entry.package;
    let dependency_type: &'static str =
        if package.github_action { "githubAction" } else { package.belongs_to.into() };
    let mut value = serde_json::json!({
        "current": package.current_str(),
        "latest": package.target_str(),
        "wanted": package.wanted_str(),
        "isDeprecated": package.metadata.deprecated.is_some(),
        "dependencyType": dependency_type,
        "dependentPackages": entry.dependents.iter().map(|dependent| serde_json::json!({
            "name": dependent.name,
            "location": dependent.location.to_string_lossy(),
        })).collect::<Vec<_>>(),
    });
    if long {
        value["latestManifest"] = serde_json::json!({
            "name": package.package_name,
            "version": package.target_str(),
            "deprecated": package.metadata.deprecated,
            "homepage": package.metadata.links.homepage,
            "publishedAt": package.metadata.published_at.map(pnpm_time::format_millis),
        });
    }
    value
}

/// The key each of `packages` has in the JSON report of them, in order.
/// Packages that render as one entry share its key.
pub(crate) fn report_keys(packages: &[&OutdatedPackage]) -> Vec<String> {
    let keys = JsonKeys::new(packages.iter().copied());
    packages
        .iter()
        .map(|pkg| keys.key(pkg))
        .collect()
}

pub(crate) fn render_recursive_json(entries: &[RecursiveJsonEntry<'_>], long: bool) -> String {
    let keys = JsonKeys::new(entries.iter().map(|entry| entry.package));
    let mut map = serde_json::Map::new();
    for entry in entries {
        map.insert(keys.key(entry.package), recursive_entry_value(entry, long));
    }
    serde_json::to_string_pretty(&serde_json::Value::Object(map))
        .expect("serialize recursive outdated report to JSON")
}
