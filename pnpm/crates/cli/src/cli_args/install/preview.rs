use crate::state::State;
use pnpm_package_manager::{
    InstallPreviewDiff,
    SnapshotDiff,
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        Mutex,
    },
};

/// Dedicated lockfiles resolve concurrently. Publish one ordered report
/// only after every project has succeeded.
#[derive(Debug, Default, Clone)]
pub(crate) struct InstallPreview(Arc<Mutex<BTreeMap<String, InstallPreviewDiff>>>);

impl InstallPreview {
    pub(crate) fn record(&self, state: &State, mut diff: InstallPreviewDiff) {
        redact_urls(&mut diff);
        let dir = state.lockfile_dir();
        let root = state.config.workspace_dir.as_deref().unwrap_or_else(|| state.project_dir());
        let id = pnpm_workspace::importer_id_from_root_dir(root, dir);
        self.0
            .lock()
            .expect("install preview")
            .insert(id, diff);
    }

    pub(crate) fn print(&self) {
        let diffs = self.0.lock().expect("install preview");
        let preview = Preview {
            schema_version: 1,
            has_changes: diffs
                .values()
                .any(|diff| {
                    !diff.lockfile.is_empty() || !diff.resolved_importers.is_empty()
                }),
            lockfiles: diffs
                .iter()
                .map(|(dir, preview)| {
                    let diff = &preview.lockfile;
                    (
                        dir.as_str(),
                        LockfileChanges {
                            importers: changes(&diff.importers),
                            resolved_importers: changes(&preview.resolved_importers),
                            packages: PackageChanges {
                                added: &diff.added_packages,
                                removed: &diff.removed_packages,
                                updated: changes(&diff.updated_packages),
                            },
                        },
                    )
                })
                .collect(),
        };
        let json = serde_json::to_string(&preview).expect("install preview serializes");
        pnpm_diagnostics::println!("{json}");
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Preview<'a> {
    schema_version: u32,
    has_changes: bool,
    lockfiles: BTreeMap<&'a str, LockfileChanges<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LockfileChanges<'a> {
    importers: BTreeMap<&'a str, DependencyChanges<'a>>,
    resolved_importers: BTreeMap<&'a str, DependencyChanges<'a>>,
    packages: PackageChanges<'a>,
}

#[derive(Serialize)]
struct PackageChanges<'a> {
    added: &'a [String],
    removed: &'a [String],
    updated: BTreeMap<&'a str, DependencyChanges<'a>>,
}

#[derive(Serialize)]
struct DependencyChanges<'a> {
    added: BTreeMap<&'a str, &'a str>,
    removed: BTreeMap<&'a str, &'a str>,
    updated: BTreeMap<&'a str, Update<'a>>,
}

#[derive(Serialize)]
struct Update<'a> {
    from: &'a str,
    to: &'a str,
}

fn changes(diffs: &[SnapshotDiff]) -> BTreeMap<&str, DependencyChanges<'_>> {
    diffs
        .iter()
        .map(|diff| {
            let deps = DependencyChanges {
                added: aliases(&diff.added),
                removed: aliases(&diff.removed),
                updated: diff.updated
                    .iter()
                    .map(|(alias, from, to)| (alias.as_str(), Update { from, to }))
                    .collect(),
            };
            (diff.id.as_str(), deps)
        })
        .collect()
}

fn aliases(entries: &[(String, String)]) -> BTreeMap<&str, &str> {
    entries
        .iter()
        .map(|(alias, value)| (alias.as_str(), value.as_str()))
        .collect()
}

fn redact_urls(preview: &mut InstallPreviewDiff) {
    let diff = &mut preview.lockfile;
    for id in diff.added_packages.iter_mut().chain(&mut diff.removed_packages) {
        redact_reference(id);
    }
    for snapshot in &mut diff.updated_packages {
        redact_reference(&mut snapshot.id);
    }
    for snapshot in diff.importers
        .iter_mut()
        .chain(&mut preview.resolved_importers)
        .chain(&mut diff.updated_packages)
    {
        for (_, value) in snapshot.added.iter_mut().chain(&mut snapshot.removed) {
            redact_reference(value);
        }
        for (_, from, to) in &mut snapshot.updated {
            redact_reference(from);
            redact_reference(to);
        }
    }
}

fn redact_reference(value: &mut String) {
    if value.contains("://") {
        *value = pnpm_network::redact_and_sanitize(value);
        value.truncate(without_url_suffix(value).len());
    }
}

fn without_url_suffix(value: &str) -> &str {
    if let Some(start) = value.find("://")
        && let Some(suffix) = value[start..].find(['?', '#'])
    {
        return &value[..start + suffix];
    }
    value
}

pub(crate) fn redact_error(message: &str) -> String {
    let sanitized = pnpm_network::redact_and_sanitize_multiline(message);
    let mut result = String::new();
    for token in sanitized.split_inclusive(char::is_whitespace) {
        let word = token.trim_end();
        result.push_str(without_url_suffix(word));
        result.push_str(&token[word.len()..]);
    }
    result
}
