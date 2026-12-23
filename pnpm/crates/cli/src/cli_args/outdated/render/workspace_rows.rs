//! The rows of the recursive table and list. The JSON report keeps one
//! entry per dependency type instead.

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
use std::{
    borrow::Cow,
    collections::{
        HashMap,
        HashSet,
    },
    path::Path,
};

/// One package moving from one version to another, merged across the
/// dependency types the projects declare it as.
pub(in super::super) struct WorkspaceRow<'a> {
    pub(in super::super) package: &'a OutdatedPackage,
    /// The qualifier the merged entries share, if they share one.
    pub(super) dependency_type_label: Option<&'static str>,
    /// The projects with this package at this version. Set only when the
    /// package and version alone do not say which projects to update: the
    /// package has more than one row, its projects declare it with more
    /// than one specifier, or some project that declares it is not outdated.
    pub(in super::super) dependents: Option<Vec<&'a DependentProject>>,
}

pub(in super::super) fn workspace_rows(outdated: &[OutdatedInWorkspace]) -> Vec<WorkspaceRow<'_>> {
    let rows = merge_dependency_types(outdated);
    let ambiguous = ambiguous_packages(&rows);
    rows.into_iter()
        .map(|merged| {
            let mut row = merged.row;
            if ambiguous.contains(&PackageIdentity::of(row.package)) {
                row.dependents = Some(merged.dependents);
            }
            row
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PackageIdentity<'a> {
    update_prefix: &'static str,
    is_github_action: bool,
    name: &'a str,
}

impl<'a> PackageIdentity<'a> {
    fn of(package: &'a OutdatedPackage) -> Self {
        PackageIdentity {
            update_prefix: package.metadata.update_prefix,
            is_github_action: package.github_action,
            name: &package.package_name,
        }
    }
}

/// Entries that differ in any of these render differently, so they stay
/// apart.
#[derive(PartialEq, Eq, Hash)]
struct RowKey<'a> {
    package: PackageIdentity<'a>,
    current: Cow<'a, str>,
    target: Cow<'a, str>,
    deprecated: Option<&'a str>,
}

struct MergedRow<'a> {
    row: WorkspaceRow<'a>,
    dependents: Vec<&'a DependentProject>,
    locations: HashSet<&'a Path>,
    specifiers: HashSet<Option<&'a str>>,
    declaring_projects: Option<usize>,
}

impl<'a> MergedRow<'a> {
    fn new(package: &'a OutdatedPackage) -> Self {
        MergedRow {
            row: WorkspaceRow {
                package,
                dependency_type_label: dependency_type_label(package),
                dependents: None,
            },
            dependents: Vec::new(),
            locations: HashSet::new(),
            specifiers: HashSet::new(),
            declaring_projects: None,
        }
    }

    fn add(&mut self, entry: &'a OutdatedInWorkspace) {
        if self.row.dependency_type_label != dependency_type_label(&entry.package) {
            self.row.dependency_type_label = None;
        }
        self.declaring_projects = self.declaring_projects.max(entry.declaring_projects);
        for dependent in &entry.dependents {
            self.specifiers.insert(dependent.declared_specifier.as_deref());
            if self.locations.insert(&dependent.location) {
                self.dependents.push(dependent);
            }
        }
    }
}

fn merge_dependency_types(outdated: &[OutdatedInWorkspace]) -> Vec<MergedRow<'_>> {
    let mut rows: Vec<MergedRow<'_>> = Vec::new();
    let mut row_indexes: HashMap<RowKey<'_>, usize> = HashMap::new();
    for entry in outdated {
        let package = &entry.package;
        let key = RowKey {
            package: PackageIdentity::of(package),
            current: package.current_str(),
            target: package.target_str(),
            deprecated: package.metadata.deprecated.as_deref(),
        };
        let index = *row_indexes
            .entry(key)
            .or_insert_with(|| {
                rows.push(MergedRow::new(package));
                rows.len() - 1
            });
        rows[index].add(entry);
    }
    rows
}

#[derive(Default)]
struct PackageSummary<'a> {
    rows: usize,
    locations: HashSet<&'a Path>,
    specifiers: HashSet<Option<&'a str>>,
    declaring_projects: Option<usize>,
}

impl PackageSummary<'_> {
    fn is_ambiguous(&self) -> bool {
        self.rows > 1
            || self.specifiers.len() > 1
            || self.declaring_projects.is_some_and(|declaring| self.locations.len() < declaring)
    }
}

/// The packages whose rows need their dependents listed.
fn ambiguous_packages<'a>(rows: &[MergedRow<'a>]) -> HashSet<PackageIdentity<'a>> {
    let mut summaries: HashMap<PackageIdentity<'a>, PackageSummary<'a>> = HashMap::new();
    for merged in rows {
        let summary = summaries
            .entry(PackageIdentity::of(merged.row.package))
            .or_default();
        summary.rows += 1;
        summary.locations.extend(&merged.locations);
        summary.specifiers.extend(&merged.specifiers);
        summary.declaring_projects = summary.declaring_projects.max(merged.declaring_projects);
    }
    summaries
        .into_iter()
        .filter(|(_, summary)| summary.is_ambiguous())
        .map(|(identity, _)| identity)
        .collect()
}
