use crate::{
    CatalogSnapshots,
    LockfileSettings,
    ResolvedCatalogEntry,
};
use indexmap::IndexMap;
use std::collections::BTreeMap;

use super::{
    Winner,
    take_changed,
    winner,
};

fn graph_affecting_settings(settings: &LockfileSettings) -> impl PartialEq + '_ {
    (
        settings.auto_install_peers,
        settings.dedupe_peers,
        settings.exclude_links_from_lockfile,
        settings.add_missing_peer_types,
        settings.inject_workspace_packages,
        settings.peers_suffix_max_length,
        settings.integrity_target,
        &settings.resolution,
    )
}

fn agreed_resolution_settings(
    ours: Option<&LockfileSettings>,
    theirs: Option<&LockfileSettings>,
) -> crate::ResolutionSettings {
    match (ours, theirs) {
        (Some(ours), Some(theirs))
            if graph_affecting_settings(ours) == graph_affecting_settings(theirs)
                && !ours.resolution.auto_dedupe.unwrap_or(false) =>
        {
            ours.resolution.clone()
        }
        _ => crate::ResolutionSettings::default(),
    }
}

/// A merged graph is no resolution's output when the two sides resolved under
/// different settings or with `autoDedupe: true` (since merging can re-introduce
/// duplicate versions across branches), so clear [`crate::ResolutionSettings`]
/// in those cases and preserve matching non-`autoDedupe` settings so frozen
/// branch-lockfile merges on identical config still verify.
pub(super) fn merge_settings(
    ours: Option<&LockfileSettings>,
    theirs: Option<&LockfileSettings>,
) -> Option<LockfileSettings> {
    let agreed_resolution = agreed_resolution_settings(ours, theirs);
    let merged = match (ours, theirs) {
        (None, None) => None,
        (Some(ours), None) => Some(ours.clone()),
        (None, Some(theirs)) => Some(theirs.clone()),
        (Some(ours), Some(theirs)) => Some(LockfileSettings {
            auto_install_peers: ours.auto_install_peers || theirs.auto_install_peers,
            dedupe_peers: ours.dedupe_peers.or(theirs.dedupe_peers),
            exclude_links_from_lockfile: ours.exclude_links_from_lockfile
                || theirs.exclude_links_from_lockfile,
            add_missing_peer_types: ours.add_missing_peer_types.or(theirs.add_missing_peer_types),
            inject_workspace_packages: ours.inject_workspace_packages
                || theirs.inject_workspace_packages,
            peers_suffix_max_length: ours.peers_suffix_max_length
                .or(theirs.peers_suffix_max_length),
            integrity_target: ours.integrity_target,
            resolve_platforms: ours.resolve_platforms.clone(),
            gh_release_tools: None,
            resolution: agreed_resolution.clone(),
        }),
    };
    let equal_coverage = ours.and_then(|settings| settings.resolve_platforms.as_ref())
        == theirs.and_then(|settings| settings.resolve_platforms.as_ref());
    merged.map(|settings| LockfileSettings {
        // An empty list cannot be configured and makes a mixed graph stale for every policy.
        resolve_platforms: if equal_coverage {
            settings.resolve_platforms
        } else {
            Some(Vec::new())
        },
        gh_release_tools: merged_release_tools(ours, theirs),
        resolution: agreed_resolution,
        ..settings
    })
}

/// The `ghReleaseTools` hash of each repository either side records. A
/// repository the sides disagree on, or that only one of them records, gets
/// an empty hash. No entry hashes to it, so the next install resolves the
/// repository's tools again whatever the configuration says about it.
fn merged_release_tools(
    ours: Option<&LockfileSettings>,
    theirs: Option<&LockfileSettings>,
) -> Option<BTreeMap<String, String>> {
    let empty = BTreeMap::new();
    let ours = recorded_release_tools(ours).unwrap_or(&empty);
    let theirs = recorded_release_tools(theirs).unwrap_or(&empty);
    let merged: BTreeMap<String, String> = ours
        .iter()
        .chain(theirs)
        .map(|(repository, hash)| {
            let agreed = ours.get(repository) == theirs.get(repository);
            (repository.clone(), if agreed { hash.clone() } else { String::new() })
        })
        .collect();
    (!merged.is_empty()).then_some(merged)
}

pub(super) fn merge_catalogs(
    ours: Option<&CatalogSnapshots>,
    theirs: Option<&CatalogSnapshots>,
) -> Option<CatalogSnapshots> {
    if ours.is_none() && theirs.is_none() {
        return None;
    }
    let mut merged: CatalogSnapshots = ours.cloned().unwrap_or_default();
    for (catalog_name, their_entries) in theirs.cloned().unwrap_or_default() {
        let our_entries = merged.entry(catalog_name).or_default();
        for (dep_name, their_entry) in their_entries {
            let entry = match our_entries.get(&dep_name) {
                Some(our_entry) => merge_catalog_entry(our_entry, &their_entry),
                None => their_entry,
            };
            our_entries.insert(dep_name, entry);
        }
    }
    (!merged.is_empty()).then_some(merged)
}

fn merge_catalog_entry(
    ours: &ResolvedCatalogEntry,
    theirs: &ResolvedCatalogEntry,
) -> ResolvedCatalogEntry {
    ResolvedCatalogEntry {
        specifier: take_changed(&ours.specifier, &theirs.specifier),
        version: match winner(&ours.version, &theirs.version) {
            Winner::Ours => ours.version.clone(),
            Winner::Theirs => theirs.version.clone(),
        },
    }
}

pub(super) fn merge_overrides(
    ours: Option<&IndexMap<String, String>>,
    theirs: Option<&IndexMap<String, String>>,
) -> Option<IndexMap<String, String>> {
    match (ours, theirs) {
        (None, None) => None,
        (Some(ours), None) => (!ours.is_empty()).then(|| ours.clone()),
        (None, Some(theirs)) => (!theirs.is_empty()).then(|| theirs.clone()),
        (Some(ours), Some(theirs)) => {
            let mut merged = ours.clone();
            for (key, value) in theirs {
                merged.insert(key.clone(), value.clone());
            }
            (!merged.is_empty()).then_some(merged)
        }
    }
}

pub(super) fn merge_patched_dependencies(
    ours: Option<&BTreeMap<String, String>>,
    theirs: Option<&BTreeMap<String, String>>,
) -> Option<BTreeMap<String, String>> {
    match (ours, theirs) {
        (None, None) => None,
        (Some(ours), None) => (!ours.is_empty()).then(|| ours.clone()),
        (None, Some(theirs)) => (!theirs.is_empty()).then(|| theirs.clone()),
        (Some(ours), Some(theirs)) => {
            let mut merged = ours.clone();
            for (key, value) in theirs {
                merged.insert(key.clone(), value.clone());
            }
            (!merged.is_empty()).then_some(merged)
        }
    }
}

pub(super) fn merge_time(
    ours: Option<&BTreeMap<String, String>>,
    theirs: Option<&BTreeMap<String, String>>,
) -> Option<BTreeMap<String, String>> {
    match (ours, theirs) {
        (None, None) => None,
        (Some(ours), None) => (!ours.is_empty()).then(|| ours.clone()),
        (None, Some(theirs)) => (!theirs.is_empty()).then(|| theirs.clone()),
        (Some(ours), Some(theirs)) => {
            let mut merged = ours.clone();
            for (key, value) in theirs {
                merged.insert(key.clone(), value.clone());
            }
            (!merged.is_empty()).then_some(merged)
        }
    }
}

fn recorded_release_tools(
    settings: Option<&LockfileSettings>,
) -> Option<&BTreeMap<String, String>> {
    settings?.gh_release_tools.as_ref()
}
