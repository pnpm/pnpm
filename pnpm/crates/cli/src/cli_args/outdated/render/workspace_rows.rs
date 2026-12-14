//! The rows of the recursive table and list. The JSON report keeps one
//! entry per dependency type instead.

use super::{
    super::{
        OutdatedInWorkspace,
        OutdatedPackage,
        workspace::DependentProject,
    },
    dependency_type_label,
};
use std::{
    borrow::Cow,
    collections::{
        HashMap,
        HashSet,
    },
};

/// One package moving from one version to another, merged across the
/// dependency types the projects declare it as.
pub(in super::super) struct WorkspaceRow<'a> {
    pub(in super::super) package: &'a OutdatedPackage,
    /// The qualifier the merged entries share, if they share one.
    pub(super) dependency_type_label: Option<&'static str>,
    /// The projects with this package at this version. Set only when the
    /// package and version alone do not say what to update: the package
    /// has more than one row, or its projects declare it with more than one
    /// specifier.
    pub(in super::super) dependents: Option<Vec<&'a DependentProject>>,
}

pub(in super::super) fn workspace_rows(outdated: &[OutdatedInWorkspace]) -> Vec<WorkspaceRow<'_>> {
    let rows = merge_dependency_types(outdated);
    let ambiguous = ambiguous_packages(&rows);
    rows.into_iter()
        .map(|(mut row, dependents)| {
            if ambiguous.contains(&package_identity(row.package)) {
                row.dependents = Some(dependents);
            }
            row
        })
        .collect()
}

type RowWithDependents<'a> = (WorkspaceRow<'a>, Vec<&'a DependentProject>);

fn merge_dependency_types(outdated: &[OutdatedInWorkspace]) -> Vec<RowWithDependents<'_>> {
    let mut rows: Vec<RowWithDependents<'_>> = Vec::new();
    let mut row_indexes: HashMap<(PackageIdentity<'_>, Cow<'_, str>, Cow<'_, str>), usize> =
        HashMap::new();
    for entry in outdated {
        let package = &entry.package;
        let label = dependency_type_label(package);
        let index = *row_indexes
            .entry((package_identity(package), package.current_str(), package.target_str()))
            .or_insert_with(|| {
                let row = WorkspaceRow { package, dependency_type_label: label, dependents: None };
                rows.push((row, Vec::new()));
                rows.len() - 1
            });
        let (row, dependents) = &mut rows[index];
        if row.dependency_type_label != label {
            row.dependency_type_label = None;
        }
        for dependent in &entry.dependents {
            if !dependents
                .iter()
                .any(|known| known.location == dependent.location)
            {
                dependents.push(dependent);
            }
        }
    }
    rows
}

type PackageIdentity<'a> = (&'static str, bool, &'a str);

fn package_identity(package: &OutdatedPackage) -> PackageIdentity<'_> {
    (package.metadata.update_prefix, package.github_action, package.package_name.as_str())
}

/// The packages whose rows need their dependents listed.
fn ambiguous_packages<'a>(rows: &[RowWithDependents<'a>]) -> HashSet<PackageIdentity<'a>> {
    let mut row_counts: HashMap<PackageIdentity<'a>, usize> = HashMap::new();
    let mut specifiers: HashMap<PackageIdentity<'a>, HashSet<Option<&'a str>>> = HashMap::new();
    for (row, dependents) in rows {
        let identity = package_identity(row.package);
        *row_counts.entry(identity).or_default() += 1;
        specifiers
            .entry(identity)
            .or_default()
            .extend(dependents.iter().map(|dependent| dependent.declared_specifier.as_deref()));
    }
    row_counts
        .into_iter()
        .filter(|(identity, row_count)| *row_count > 1 || specifiers[identity].len() > 1)
        .map(|(identity, _)| identity)
        .collect()
}
