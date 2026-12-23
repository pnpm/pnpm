//! The packages-diff summary of an install that lists its new projects.
//! Each line is one change, merged across the projects that made it and
//! attributed to them unless only the current project did. A new project
//! shows only the dependencies the command requested.

use super::{
    DepKind,
    DiffBuckets,
    PackageDiff,
    ReporterState,
    SUMMARY_ORDER,
    manifest_diff::{
        diff_key,
        manifest_dep_versions,
        remove_optional_from_prod,
    },
    paths::normalized_prefix,
    summary::{
        Change,
        bucket_changes,
    },
};
use crate::format::format_prefix_no_trim;
use node_semver::{
    Range,
    Version,
};
use pnpm_reporter::SummaryLog;
use pnpm_text_sanitize::sanitize_inline;
use std::collections::{
    BTreeMap,
    HashMap,
    HashSet,
};

/// What a `pnpm:summary` tells about the workspace it closes. Prefixes
/// are normalized against the reporter's cwd.
#[derive(Debug)]
pub(super) struct WorkspaceSummary {
    root: String,
    current_project: String,
    new_projects: HashSet<String>,
    project_names: HashMap<String, String>,
}

impl WorkspaceSummary {
    pub(super) fn new(cwd: &str, log: &SummaryLog, new_projects: &[String]) -> Self {
        WorkspaceSummary {
            root: normalized_prefix(cwd, &log.prefix),
            current_project: normalized_prefix(cwd, cwd),
            new_projects: new_projects
                .iter()
                .map(|prefix| normalized_prefix(cwd, prefix))
                .collect(),
            project_names: log.project_names
                .iter()
                .flatten()
                .map(|(prefix, name)| (normalized_prefix(cwd, prefix), name.clone()))
                .collect(),
        }
    }
}

/// One rendered line: changes equal in every field are the same line. The
/// field order is the order the lines sort in.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct ChangeKey<'a> {
    name: &'a str,
    added: bool,
    /// The package behind an alias.
    aliased: Option<&'a str>,
    replaced_version: Option<&'a str>,
    version: Option<&'a str>,
    from: Option<&'a str>,
}

/// The dependencies each project with no previous install was asked for,
/// keyed by normalized prefix.
pub(super) type NewProjectRequests<'a> = HashMap<&'a str, RequestedDependencies>;

/// A command that edits manifests reports each project's manifest before
/// the install and after it. The manifest after it arrives once the
/// summary may have rendered, so the manifest before also tells: a
/// dependency it did not declare, or declared with a range the installed
/// version is outside of, was requested.
pub(super) struct RequestedDependencies {
    declared_before: Option<HashMap<String, String>>,
    changed: HashSet<String>,
}

impl RequestedDependencies {
    fn contains(&self, diff: &PackageDiff) -> bool {
        if self.changed.contains(&diff.name) {
            return true;
        }
        let Some(declared_before) = &self.declared_before else {
            return false;
        };
        match declared_before.get(&diff.name) {
            None => true,
            Some(spec) => {
                diff.added
                    && diff.version
                        .as_deref()
                        .is_some_and(|version| is_outside_range(version, spec))
            }
        }
    }
}

struct WorkspaceChange<'a> {
    change: Change<'a>,
    projects: Vec<&'a str>,
}

impl ReporterState {
    /// The lines of each dependency kind. A line names the projects that
    /// made its change only when the changes differ in their projects:
    /// when they all share them, the names tell no line apart.
    pub(super) fn workspace_summary_lines(
        &self,
        workspace: &WorkspaceSummary,
        requests: &NewProjectRequests<'_>,
    ) -> Vec<(DepKind, Vec<String>)> {
        let sections: Vec<(DepKind, Vec<WorkspaceChange<'_>>)> = SUMMARY_ORDER
            .into_iter()
            .map(|kind| (kind, self.workspace_changes(workspace, requests, kind)))
            .collect();
        let mut project_sets = sections
            .iter()
            .flat_map(|(_, changes)| changes)
            .map(|change| &change.projects);
        let first = project_sets.next();
        let names_projects = project_sets.any(|projects| Some(projects) != first);
        sections
            .into_iter()
            .map(|(kind, changes)| {
                let lines = changes
                    .into_iter()
                    .map(|WorkspaceChange { change, projects }| {
                        let suffix = if names_projects {
                            self.projects_suffix(&projects)
                        } else {
                            String::new()
                        };
                        format!("{}{suffix}", self.diff_line(&change))
                    })
                    .collect();
                (kind, lines)
            })
            .collect()
    }

    fn workspace_changes<'a>(
        &'a self,
        workspace: &'a WorkspaceSummary,
        requests: &NewProjectRequests<'_>,
        kind: DepKind,
    ) -> Vec<WorkspaceChange<'a>> {
        let mut changes: BTreeMap<ChangeKey<'_>, WorkspaceChange<'_>> = BTreeMap::new();
        for (prefix, buckets) in self.project_diffs(workspace) {
            let requested = requests.get(prefix);
            for change in bucket_changes(&buckets[diff_key(kind)]) {
                if self.is_hidden_linked(change.diff)
                    || requested.is_some_and(|requested| !requested.contains(change.diff))
                {
                    continue;
                }
                changes
                    .entry(change_key(&change))
                    .or_insert_with(|| WorkspaceChange { change, projects: Vec::new() })
                    .projects
                    .push(prefix);
            }
        }
        let mut changes: Vec<WorkspaceChange<'_>> = changes.into_values().collect();
        for change in &mut changes {
            change.projects.sort_unstable();
        }
        changes
    }

    fn project_diffs<'a>(
        &'a self,
        workspace: &'a WorkspaceSummary,
    ) -> impl Iterator<Item = (&'a str, &'a DiffBuckets)> {
        std::iter::once((workspace.current_project.as_str(), &self.summary.diff))
            .chain(
                self.summary.other_projects
                    .iter()
                    .map(|(prefix, buckets)| (prefix.as_str(), buckets)),
            )
    }

    /// A command that edits manifests reports a project's manifest after
    /// the summary. Until a new project's arrives, the summary cannot tell
    /// which of its dependencies the command requested.
    pub(super) fn awaits_updated_manifest(&self) -> bool {
        let Some(workspace) = &self.summary.workspace else {
            return false;
        };
        self.options.scope.edits_manifests
            && workspace.new_projects
                .iter()
                .any(|prefix| {
                    self.summary.manifest_diffs
                        .get(prefix)
                        .is_some_and(|edit| {
                            edit.initial.is_some() && edit.updated.is_none()
                        })
                })
    }

    pub(super) fn new_project_requests<'a>(
        &self,
        workspace: &'a WorkspaceSummary,
    ) -> NewProjectRequests<'a> {
        workspace.new_projects
            .iter()
            .map(|prefix| (prefix.as_str(), self.requested_dependencies(prefix)))
            .collect()
    }

    fn requested_dependencies(&self, prefix: &str) -> RequestedDependencies {
        let edit = self.summary.manifest_diffs
            .get(prefix)
            .filter(|_| self.options.scope.edits_manifests);
        let initial = edit.and_then(|edit| edit.initial.as_ref()).map(remove_optional_from_prod);
        let updated = edit.and_then(|edit| edit.updated.as_ref()).map(remove_optional_from_prod);
        let mut requested =
            RequestedDependencies { declared_before: None, changed: HashSet::new() };
        let Some(initial) = initial else {
            return requested;
        };
        let mut declared_before = HashMap::new();
        for kind in [DepKind::Peer, DepKind::Prod, DepKind::Optional, DepKind::Dev] {
            let before = manifest_dep_versions(&initial, kind.header());
            if let Some(updated) = &updated {
                let after = manifest_dep_versions(updated, kind.header());
                requested.changed.extend(
                    before
                        .iter()
                        .chain(&after)
                        .filter(|(name, spec)| {
                            before.get(*name) != Some(spec) || after.get(*name) != Some(spec)
                        })
                        .map(|(name, _)| name.clone()),
                );
            }
            declared_before.extend(before);
        }
        requested.declared_before = Some(declared_before);
        requested
    }

    /// The projects that made a change. Empty when only the current
    /// project made it.
    fn projects_suffix(&self, projects: &[&str]) -> String {
        self.projects_label(projects)
            .map(|names| format!("  {}", self.rendering.colors.grey(&names)))
            .unwrap_or_default()
    }

    /// `None` when the current project is the only one of `projects`
    /// (normalized prefixes). Otherwise "in" and the name of the one
    /// project, or how many projects there are.
    fn projects_label(&self, projects: &[impl AsRef<str>]) -> Option<String> {
        let current_project = normalized_prefix(&self.rendering.cwd, &self.rendering.cwd);
        match projects {
            [project] if project.as_ref() == current_project => None,
            [project] => Some(format!(
                "in {}",
                sanitize_inline(&self.project_label(project.as_ref(), &current_project)),
            )),
            _ => Some(format!("in {} projects", projects.len())),
        }
    }

    /// The project's package name, or its path relative to the workspace
    /// root when it has none.
    fn project_label(&self, project: &str, current_project: &str) -> String {
        let workspace = self.summary.workspace.as_ref();
        if let Some(name) =
            workspace.and_then(|workspace| workspace.project_names.get(project))
        {
            return name.clone();
        }
        let root = match workspace {
            Some(workspace) => workspace.root.as_str(),
            None => current_project,
        };
        format_prefix_no_trim(root, project)
    }
}

fn change_key<'a>(change: &Change<'a>) -> ChangeKey<'a> {
    let diff = change.diff;
    let aliased = diff.real_name
        .as_deref()
        .filter(|real_name| *real_name != diff.name);
    ChangeKey {
        name: &diff.name,
        added: diff.added,
        aliased,
        replaced_version: change.replaced_version(),
        version: diff.version.as_deref(),
        from: diff.from.as_deref(),
    }
}

/// Whether `version` is outside the semver range `spec`. A specifier that
/// is not a range, such as an alias or a link, is never outside.
fn is_outside_range(version: &str, spec: &str) -> bool {
    match (Range::parse(spec), Version::parse(version)) {
        (Ok(range), Ok(version)) => !range.satisfies(&version),
        _ => false,
    }
}
