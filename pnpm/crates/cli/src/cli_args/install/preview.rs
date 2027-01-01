pub(crate) use add::AddPreview;

mod add;
use add::Edits;

use crate::state::State;
use pnpm_package_manager::{
    InstallPreviewDiff,
    LockfileDiff,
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
        self.print_report(None);
    }

    fn print_report(&self, edits: Option<&Edits>) {
        let diffs = self.0.lock().expect("install preview");
        let preview = Preview {
            schema_version: 1,
            edits,
            has_changes: edits.is_some_and(Edits::has_changes)
                || diffs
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
                            importers: changes(&diff.importers).collect(),
                            resolved_importers: changes(&preview.resolved_importers).collect(),
                            packages: package_changes(diff),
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
    #[serde(flatten)]
    edits: Option<&'a Edits>,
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
    // Distinct snapshot IDs may look identical after URL redaction.
    updated: Vec<PackageUpdate<'a>>,
}

#[derive(Serialize)]
struct PackageUpdate<'a> {
    id: &'a str,
    #[serde(flatten)]
    changes: DependencyChanges<'a>,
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

fn package_changes(diff: &LockfileDiff) -> PackageChanges<'_> {
    PackageChanges {
        added: &diff.added_packages,
        removed: &diff.removed_packages,
        updated: changes(&diff.updated_packages)
            .map(|(id, changes)| PackageUpdate { id, changes })
            .collect(),
    }
}

fn changes(diffs: &[SnapshotDiff]) -> impl Iterator<Item = (&str, DependencyChanges<'_>)> {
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
    for snapshot in &mut diff.importers {
        redact_dependencies(snapshot, redact_specifier);
    }
    for snapshot in preview.resolved_importers.iter_mut().chain(&mut diff.updated_packages) {
        redact_dependencies(snapshot, redact_reference);
    }
}

fn redact_dependencies(snapshot: &mut SnapshotDiff, redact: fn(&mut String)) {
    for (_, value) in snapshot.added.iter_mut().chain(&mut snapshot.removed) {
        redact(value);
    }
    for (_, from, to) in &mut snapshot.updated {
        redact(from);
        redact(to);
    }
}

fn redact_specifier(value: &mut String) {
    if !pnpm_local_spec::is_local_filesystem_specifier(value) {
        redact_reference(value);
    }
}

fn redact_reference(value: &mut String) {
    if !value.contains(':') {
        return;
    }
    let offset = reference_url_offset(value);
    if offset == value.len() {
        return;
    }
    let sanitized = pnpm_network::redact_and_sanitize(&value[offset..]);
    let Some(start) = url_start(&sanitized) else {
        return;
    };
    value.truncate(offset);
    let (prefix, url) = sanitized.split_at(start);
    value.push_str(prefix);
    let end = url
        .find(['?', '#'])
        .unwrap_or(url.len());
    let url = &url[..end];
    // Parsing can rewrite a literal path component like `http:fixture`.
    // Only reserialize URLs that could still contain userinfo.
    if url.contains('@')
        && pnpm_network::has_http_scheme(url)
        && !url::Url::parse(url)
            .is_ok_and(|parsed| parsed.username().is_empty() && parsed.password().is_none())
    {
        value.push_str(&pnpm_network::redact_url_for_display(url));
    } else {
        value.push_str(url);
    }
}

// A local path can contain HTTP-like text. Only its peer bindings
// can refer to remote tarballs.
fn reference_url_offset(value: &str) -> usize {
    let local = pnpm_local_spec::is_local_filesystem_specifier(value)
        || pnpm_deps_path::version_separator_index(value)
            .is_some_and(|index| {
                !value[..index].contains(':')
                    && pnpm_local_spec::is_local_filesystem_specifier(&value[index + 1..])
            });
    if !local {
        return 0;
    }
    if !value.ends_with(')') {
        return value.len();
    }
    // A peer URL can contain unmatched parentheses. Identify each
    // name@version from the left without relying on a balanced suffix.
    for (open, _) in value.match_indices('(') {
        let start = open + 1;
        let peer = value[start..]
            .split(['(', ')'])
            .next()
            .unwrap_or_default();
        if let Some(at) = pnpm_deps_path::version_separator_index(peer)
            && url_start(&peer[at + 1..]).is_some()
        {
            return start + at + 1;
        }
    }
    value.len()
}

fn url_start(value: &str) -> Option<usize> {
    let lower = value.to_ascii_lowercase();
    [lower.find("http:"), lower.find("https:"), lower.find("://")]
        .into_iter()
        .flatten()
        .min()
}

pub(crate) fn redact_error(message: &str) -> String {
    let mut sanitized = pnpm_network::redact_and_sanitize_multiline(message);
    // URLs embedded in diagnostics can contain literal spaces, so there
    // is no reliable boundary at which to resume displaying the message.
    if let Some(start) = url_start(&sanitized)
        && sanitized[start..].contains(['?', '#', '@'])
    {
        sanitized.truncate(start);
        sanitized.push_str("[redacted URL]");
    }
    sanitized
}

#[cfg(test)]
mod tests;
