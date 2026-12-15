//! Fold one lockfile's changes into another, how an install under
//! `mergeGitBranchLockfiles` combines the per-branch lockfiles with the
//! shared `pnpm-lock.yaml`.

pub use env::merge_env_lockfile_changes;
pub(crate) use env::merge_env_lockfile_changes_into;

use crate::{
    Lockfile,
    LockfileExtra,
    LockfileVersion,
    ProjectSnapshot,
    ResolvedDependencySpec,
    SnapshotDepRef,
    SnapshotEntry,
};
use node_semver::Version;
use serde::{
    Serialize,
    de::DeserializeOwned,
};
use std::{
    collections::{
        BTreeMap,
        HashMap,
        HashSet,
    },
    hash::Hash,
};

mod config;
mod env;

use config::{
    merge_catalogs_into,
    merge_settings,
    merge_string_btree_map_into,
    merge_string_index_map_into,
};

/// Merge `theirs` into `ours`, preferring the higher version wherever the
/// two disagree on how a dependency resolved.
#[must_use]
pub fn merge_lockfile_changes(ours: &Lockfile, theirs: &Lockfile) -> Lockfile {
    let mut merged = ours.clone();
    merge_lockfile_changes_into(&mut merged, theirs);
    merged
}

/// Fold `theirs` into `ours` in place, borrowing `theirs` so only entries
/// that enter or change `ours` are cloned.
pub(crate) fn merge_lockfile_changes_into(ours: &mut Lockfile, theirs: &Lockfile) {
    let untracked_hook = merged_untracked_hook(ours, theirs);
    let same_integrity_target = ours.integrity_target() == theirs.integrity_target();
    let our_integrity_target =
        ours.settings.as_ref().and_then(|settings| settings.integrity_target);

    ours.lockfile_version = newer_version(ours.lockfile_version, theirs.lockfile_version);
    if ours.pnpmfile_checksum.is_none() {
        ours.pnpmfile_checksum.clone_from(&theirs.pnpmfile_checksum);
    }
    if ours.package_extensions_checksum.is_none() {
        ours.package_extensions_checksum.clone_from(&theirs.package_extensions_checksum);
    }
    ours.ignored_optional_dependencies = union_of_lists(
        ours.ignored_optional_dependencies.as_deref(),
        theirs.ignored_optional_dependencies.as_deref(),
    );
    merge_importers_into(&mut ours.importers, &theirs.importers);
    // A side whose integrities name another hash lends no packages or
    // snapshots: the merged lockfile would pin both kinds. The resolution
    // that follows every merge resolves what is left out again.
    if same_integrity_target {
        merge_optional_map_into(&mut ours.packages, theirs.packages.as_ref(), spread_in_place);
        merge_optional_map_into(
            &mut ours.snapshots,
            theirs.snapshots.as_ref(),
            merge_snapshot_in_place,
        );
    }
    ours.settings = merge_settings(ours.settings.as_ref(), theirs.settings.as_ref());
    if let Some(settings) = &mut ours.settings {
        settings.integrity_target = our_integrity_target;
    }
    merge_catalogs_into(&mut ours.catalogs, theirs.catalogs.as_ref());
    merge_string_index_map_into(&mut ours.overrides, theirs.overrides.as_ref());
    merge_string_btree_map_into(
        &mut ours.patched_dependencies,
        theirs.patched_dependencies.as_ref(),
    );
    merge_string_btree_map_into(&mut ours.time, theirs.time.as_ref());
    merge_extra_into(&mut ours.extra, &theirs.extra);
    ours.set_untracked_pnpmfile_read_package_hook(untracked_hook);
}

fn merged_untracked_hook(ours: &Lockfile, theirs: &Lockfile) -> Option<bool> {
    match (
        ours.untracked_pnpmfile_read_package_hook(),
        theirs.untracked_pnpmfile_read_package_hook(),
    ) {
        (ours, theirs) if ours == theirs => ours,
        _ => Some(true),
    }
}

/// Union the top-level keys pnpm does not define, ours winning a conflict,
/// the same precedence the fields above use. Dropping them would delete the
/// state a tool driving pnpm records beside the lockfile from whichever
/// branch is being merged.
fn merge_extra_into(ours: &mut LockfileExtra, theirs: &LockfileExtra) {
    for (key, their_value) in theirs {
        if let Some(our_value) = ours.get_mut(key) {
            merge_extra_value_into(key, our_value, their_value);
        } else {
            ours.insert(key.clone(), their_value.clone());
        }
    }
}

fn merge_extra_value_into(key: &str, ours: &mut serde_json::Value, theirs: &serde_json::Value) {
    if (key == "neverBuiltDependencies" || key == "onlyBuiltDependencies")
        && let (serde_json::Value::Array(our_arr), serde_json::Value::Array(their_arr)) =
            (ours, theirs)
    {
        merge_extra_arrays(our_arr, their_arr);
    }
}

fn merge_extra_arrays(our_arr: &mut Vec<serde_json::Value>, their_arr: &[serde_json::Value]) {
    if their_arr.is_empty() {
        return;
    }
    let mut seen_strings: HashSet<&str> = our_arr
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    let mut seen_other: Vec<&serde_json::Value> = our_arr
        .iter()
        .filter(|item| !item.is_string())
        .collect();
    let mut additions = Vec::new();
    for item in their_arr {
        if is_unseen_extra_item(item, &mut seen_strings, &mut seen_other) {
            additions.push(item.clone());
        }
    }
    our_arr.extend(additions);
}

fn is_unseen_extra_item<'a>(
    item: &'a serde_json::Value,
    seen_strings: &mut HashSet<&'a str>,
    seen_other: &mut Vec<&'a serde_json::Value>,
) -> bool {
    if let Some(name) = item.as_str() {
        return seen_strings.insert(name);
    }
    if seen_other.contains(&item) {
        return false;
    }
    seen_other.push(item);
    true
}

/// Which side of a disagreement a merge keeps.
pub(super) enum Winner {
    Ours,
    Theirs,
}

/// pnpm's `mergeVersions` reduced to which side wins.
///
/// Both inputs are the rendered `version` of a resolved dependency, so
/// each may carry a peer suffix (`17.0.2(react@17.0.2)`) or not be semver
/// at all (`link:../pkg`). The suffix is not part of the comparison, and
/// anything neither side can parse resolves to theirs, the same "prefer
/// the incoming change" fallback pnpm applies.
pub(super) fn winner(ours: &str, theirs: &str) -> Winner {
    if ours == theirs {
        return Winner::Ours;
    }
    let without_peers = |version: &str| {
        version
            .split('(')
            .next()
            .unwrap_or(version)
            .to_owned()
    };
    match (without_peers(ours).parse::<Version>(), without_peers(theirs).parse::<Version>()) {
        (Ok(ours), Ok(theirs)) if ours > theirs => Winner::Ours,
        _ => Winner::Theirs,
    }
}

/// pnpm's `takeChangedValue`: the incoming value, unless it is what we
/// already had.
pub(super) fn take_changed(ours: &str, theirs: &str) -> String {
    if ours == theirs { ours.to_owned() } else { theirs.to_owned() }
}

pub(super) fn assign_if_changed(target: &mut String, source: &str) {
    if target != source {
        source.clone_into(target);
    }
}

fn newer_version(ours: LockfileVersion<9>, theirs: LockfileVersion<9>) -> LockfileVersion<9> {
    let key = |version: LockfileVersion<9>| (version.major, version.minor);
    if key(theirs) > key(ours) { theirs } else { ours }
}

fn union_of_lists(ours: Option<&[String]>, theirs: Option<&[String]>) -> Option<Vec<String>> {
    let mut seen = HashSet::new();
    let union: Vec<String> = ours
        .unwrap_or_default()
        .iter()
        .chain(theirs.unwrap_or_default())
        .filter(|entry| seen.insert(entry.as_str()))
        .cloned()
        .collect();
    (!union.is_empty()).then_some(union)
}

/// Merge `theirs` into `ours` key by key: an entry both sides carry goes
/// through `merge`, an entry only `theirs` carries is cloned on insert.
pub(super) fn merge_into_map<Key: Hash + Eq + Clone, Value: Clone>(
    merged: &mut HashMap<Key, Value>,
    theirs: &HashMap<Key, Value>,
    merge: impl Fn(&mut Value, &Value),
) {
    if merged.is_empty() {
        merged.clone_from(theirs);
        return;
    }
    for (key, their_value) in theirs {
        if let Some(our_value) = merged.get_mut(key) {
            merge(our_value, their_value);
        } else {
            merged.insert(key.clone(), their_value.clone());
        }
    }
}

/// [`merge_into_map`] for ordered maps.
pub(super) fn merge_into_btree_map<Key: Ord + Clone, Value: Clone>(
    merged: &mut BTreeMap<Key, Value>,
    theirs: &BTreeMap<Key, Value>,
    merge: impl Fn(&mut Value, &Value),
) {
    if merged.is_empty() {
        merged.clone_from(theirs);
        return;
    }
    for (key, their_value) in theirs {
        if let Some(our_value) = merged.get_mut(key) {
            merge(our_value, their_value);
        } else {
            merged.insert(key.clone(), their_value.clone());
        }
    }
}

fn merge_optional_map_into<Key: Hash + Eq + Clone, Value: Clone>(
    ours: &mut Option<HashMap<Key, Value>>,
    theirs: Option<&HashMap<Key, Value>>,
    merge: impl Fn(&mut Value, &Value),
) {
    let Some(their_map) = theirs else { return };
    match ours {
        Some(our_map) => merge_into_map(our_map, their_map, merge),
        None => *ours = Some(their_map.clone()),
    }
}

/// Same as [`merge_optional_map_into`], but an empty result collapses to
/// `None`, pnpm deletes a dependency group that merged to nothing rather
/// than recording an empty one.
fn merge_dependency_group_into<Key: Hash + Eq + Clone, Value: Clone>(
    ours: &mut Option<HashMap<Key, Value>>,
    theirs: Option<&HashMap<Key, Value>>,
    merge: impl Fn(&mut Value, &Value),
) {
    merge_optional_map_into(ours, theirs, merge);
    if ours.as_ref().is_some_and(HashMap::is_empty) {
        *ours = None;
    }
}

fn merge_importers_into(
    ours: &mut HashMap<String, ProjectSnapshot>,
    theirs: &HashMap<String, ProjectSnapshot>,
) {
    for (id, our_importer) in ours.iter_mut() {
        merge_importer_into(our_importer, theirs.get(id));
    }
    for (id, their_importer) in theirs {
        if !ours.contains_key(id) {
            let mut merged_importer = their_importer.clone();
            merge_importer_into(&mut merged_importer, None);
            ours.insert(id.clone(), merged_importer);
        }
    }
}

fn merge_importer_into(ours: &mut ProjectSnapshot, theirs: Option<&ProjectSnapshot>) {
    merge_dependency_group_into(
        &mut ours.specifiers,
        theirs.and_then(|importer| importer.specifiers.as_ref()),
        |our_spec, their_spec| assign_if_changed(our_spec, their_spec),
    );
    for (our_group, their_group) in [
        (&mut ours.dependencies, theirs.and_then(|importer| importer.dependencies.as_ref())),
        (
            &mut ours.dev_dependencies,
            theirs.and_then(|importer| importer.dev_dependencies.as_ref()),
        ),
        (
            &mut ours.optional_dependencies,
            theirs.and_then(|importer| importer.optional_dependencies.as_ref()),
        ),
    ] {
        merge_dependency_group_into(our_group, their_group, merge_resolved_dependency_in_place);
    }
    merge_dependencies_meta_into(
        &mut ours.dependencies_meta,
        theirs.and_then(|importer| importer.dependencies_meta.as_ref()),
    );
    if let Some(their_publish_dir) =
        theirs.and_then(|importer| importer.publish_directory.as_deref())
        && ours.publish_directory.as_deref() != Some(their_publish_dir)
    {
        ours.publish_directory = Some(their_publish_dir.to_owned());
    }
    ours.link_directory = ours.publish_directory
        .is_some()
        .then(|| theirs.and_then(|importer| importer.link_directory).or(ours.link_directory))
        .flatten()
        .filter(|link_directory| !link_directory);
}

fn merge_dependencies_meta_into(
    ours: &mut Option<serde_json::Value>,
    theirs: Option<&serde_json::Value>,
) {
    let mut our_fields = match ours.take() {
        Some(serde_json::Value::Object(fields)) => fields,
        _ => serde_json::Map::new(),
    };
    if let Some(serde_json::Value::Object(their_fields)) = theirs {
        for (dep_name, their_entry) in their_fields {
            if let Some(our_entry) = our_fields.get_mut(dep_name) {
                merge_meta_entry_into(our_entry, their_entry);
            } else {
                our_fields.insert(dep_name.clone(), their_entry.clone());
            }
        }
    }
    *ours = (!our_fields.is_empty()).then_some(serde_json::Value::Object(our_fields));
}

fn merge_meta_entry_into(ours: &mut serde_json::Value, theirs: &serde_json::Value) {
    if !ours.is_object() || !theirs.is_object() {
        assign_json_if_changed(ours, theirs);
        return;
    }
    let (Some(our_fields), Some(their_fields)) = (ours.as_object_mut(), theirs.as_object()) else {
        return;
    };
    for (key, value) in their_fields {
        if let Some(our_value) = our_fields.get_mut(key) {
            assign_json_if_changed(our_value, value);
        } else {
            our_fields.insert(key.clone(), value.clone());
        }
    }
}

fn assign_json_if_changed(target: &mut serde_json::Value, source: &serde_json::Value) {
    if target != source {
        target.clone_from(source);
    }
}

/// The v9 importer block inlines the specifier next to the resolved
/// version, where pnpm's in-memory lockfile keeps two parallel maps. Each
/// half still merges under its own rule: the specifier is a plain
/// "changed wins", the version a semver comparison.
fn merge_resolved_dependency_in_place(
    ours: &mut ResolvedDependencySpec,
    theirs: &ResolvedDependencySpec,
) {
    assign_if_changed(&mut ours.specifier, &theirs.specifier);
    if ours.version != theirs.version
        && matches!(winner(&ours.version.to_string(), &theirs.version.to_string()), Winner::Theirs)
    {
        ours.version.clone_from(&theirs.version);
    }
}

pub(super) fn merge_snapshot_in_place(ours: &mut SnapshotEntry, theirs: &SnapshotEntry) {
    if ours == theirs {
        if ours.dependencies.as_ref().is_some_and(HashMap::is_empty) {
            ours.dependencies = None;
        }
        if ours.optional_dependencies.as_ref().is_some_and(HashMap::is_empty) {
            ours.optional_dependencies = None;
        }
        return;
    }
    let mut dependencies = std::mem::take(&mut ours.dependencies);
    merge_dependency_group_into(
        &mut dependencies,
        theirs.dependencies.as_ref(),
        merge_snapshot_dep_ref_in_place,
    );
    let mut optional_dependencies = std::mem::take(&mut ours.optional_dependencies);
    merge_dependency_group_into(
        &mut optional_dependencies,
        theirs.optional_dependencies.as_ref(),
        merge_snapshot_dep_ref_in_place,
    );
    spread_in_place(ours, theirs);
    ours.dependencies = dependencies;
    ours.optional_dependencies = optional_dependencies;
}

fn merge_snapshot_dep_ref_in_place(ours: &mut SnapshotDepRef, theirs: &SnapshotDepRef) {
    if ours != theirs && matches!(winner(&ours.to_string(), &theirs.to_string()), Winner::Theirs) {
        ours.clone_from(theirs);
    }
}

/// JavaScript's `{ ...ours, ...theirs }` for a serde struct: every field
/// `theirs` records wins, and a field only `ours` records survives. pnpm
/// merges its package entries with that spread; a field-by-field port
/// would have to be revisited every time a lockfile entry grows a key.
///
/// Two entries under the same key describe one published version, so they
/// almost always already agree, and a spread of equal entries is one of
/// them. Taking that shortcut keeps the serialization round-trip off the
/// merge of two lockfiles that only differ in a handful of packages.
pub(super) fn spread_in_place<Entry: Serialize + DeserializeOwned + PartialEq>(
    ours: &mut Entry,
    theirs: &Entry,
) {
    if ours == theirs {
        return;
    }
    let mut merged = to_object(ours);
    merged.extend(to_object(theirs));
    *ours = serde_json::from_value(serde_json::Value::Object(merged))
        .expect("a spread of two lockfile entries deserializes back");
}

fn to_object<Entry: Serialize>(entry: &Entry) -> serde_json::Map<String, serde_json::Value> {
    match serde_json::to_value(entry) {
        Ok(serde_json::Value::Object(fields)) => fields,
        _ => unreachable!("a lockfile entry serializes to a JSON object"),
    }
}

#[cfg(test)]
mod tests;
