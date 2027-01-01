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
        redact_package(id);
    }
    for snapshot in &mut diff.updated_packages {
        redact_package(&mut snapshot.id);
    }
    for snapshot in &mut diff.importers {
        redact_dependencies(snapshot, redact_reference);
    }
    for snapshot in preview.resolved_importers.iter_mut().chain(&mut diff.updated_packages) {
        redact_dependencies(snapshot, redact_package);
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

fn redact_package(id: &mut String) {
    if !id.contains(':') {
        return;
    }
    let base = pnpm_deps_path::remove_suffix(id);
    let suffix = &id[base.len()..];
    if !suffix.is_empty() && safe_peer_suffix(suffix) {
        let mut package = base.to_owned();
        redact_reference(&mut package);
        package.push_str(suffix);
        *id = package;
    } else {
        redact_reference(id);
    }
}

fn safe_peer_suffix(suffix: &str) -> bool {
    use pnpm_lockfile::PeerBindings;
    if suffix.contains(['?', '#', ':']) {
        return false;
    }
    match PeerBindings::from_suffix(suffix) {
        Some(PeerBindings::Hashed) => true,
        Some(PeerBindings::Explicit(parts)) => parts
            .iter()
            .all(|part| {
                part.starts_with("patch_hash=")
                    || part
                        .parse::<pnpm_lockfile::PkgNameVerPeer>()
                        .is_ok_and(|key| key.suffix.version_semver().is_some())
            }),
        None => false,
    }
}

fn redact_reference(value: &mut String) {
    if !value.contains(':') {
        return;
    }
    let sanitized = pnpm_network::redact_and_sanitize(value);
    let lower = sanitized.to_ascii_lowercase();
    let http = lower.find("http:");
    let https = lower.find("https:");
    if let Some(start) = http.into_iter().chain(https).min()
        && !sanitized[..start].contains("://")
    {
        let (prefix, url) = sanitized.split_at(start);
        *value = format!("{prefix}{}", pnpm_network::redact_url_for_display(url));
    } else if let Some(start) = sanitized.find("://") {
        let end = sanitized[start..]
            .find(['?', '#'])
            .map(|offset| start + offset)
            .unwrap_or(sanitized.len());
        *value = sanitized[..end].to_string();
    }
}

pub(crate) fn redact_error(message: &str) -> String {
    let sanitized = pnpm_network::redact_and_sanitize_multiline(message);
    let mut result = String::new();
    for token in sanitized.split_inclusive(char::is_whitespace) {
        let word = token.trim_end();
        let mut value = word.to_string();
        redact_reference(&mut value);
        result.push_str(&value);
        result.push_str(&token[word.len()..]);
    }
    result
}

#[cfg(test)]
mod tests;
