use crate::{
    EnvImporterSnapshot,
    EnvLockfile,
    EnvLockfileSettings,
    SpecifierAndResolution,
};
use std::collections::{
    BTreeMap,
    HashMap,
};

use super::{
    Winner,
    assign_if_changed,
    merge_into_btree_map,
    merge_into_map,
    merge_snapshot_in_place,
    spread_in_place,
    take_changed,
    winner,
};

/// [`crate::merge_lockfile_changes()`] for the env document, the config and
/// package-manager dependencies pnpm records ahead of the project
/// lockfile. Two branches that each added a config dependency conflict
/// here rather than in the main document, and the same rules apply:
/// union the entries, prefer the higher version where both sides
/// resolved one.
#[must_use]
pub fn merge_env_lockfile_changes(ours: &EnvLockfile, theirs: &EnvLockfile) -> EnvLockfile {
    let mut merged = ours.clone();
    merge_env_lockfile_changes_into(&mut merged, theirs);
    merged
}

/// Fold `theirs` into `ours` in place without cloning `theirs` upfront.
pub(crate) fn merge_env_lockfile_changes_into(ours: &mut EnvLockfile, theirs: &EnvLockfile) {
    ours.lockfile_version = take_changed(&ours.lockfile_version, &theirs.lockfile_version);
    merge_env_settings_into(ours, theirs);
    merge_env_importers_into(&mut ours.importers, &theirs.importers);
    merge_into_map(&mut ours.packages, &theirs.packages, spread_in_place);
    merge_into_map(&mut ours.snapshots, &theirs.snapshots, merge_snapshot_in_place);
}

/// Sides resolved for different platforms leave a coverage no policy
/// matches, as [`super::config::merge_settings`] does for the main document.
fn merge_env_settings_into(ours: &mut EnvLockfile, theirs: &EnvLockfile) {
    if ours.resolve_platforms() != theirs.resolve_platforms() {
        ours.settings = Some(EnvLockfileSettings { resolve_platforms: Some(Vec::new()) });
    }
}

fn merge_env_importers_into(
    ours: &mut HashMap<String, EnvImporterSnapshot>,
    theirs: &HashMap<String, EnvImporterSnapshot>,
) {
    for (id, our_importer) in ours.iter_mut() {
        let Some(their_importer) = theirs.get(id) else { continue };
        merge_into_btree_map(
            &mut our_importer.config_dependencies,
            &their_importer.config_dependencies,
            merge_specifier_and_resolution_in_place,
        );
        merge_optional_specifier_map_into(
            &mut our_importer.package_manager_dependencies,
            their_importer.package_manager_dependencies.as_ref(),
        );
    }
    for (id, their_importer) in theirs {
        if !ours.contains_key(id) {
            ours.insert(id.clone(), their_importer.clone());
        }
    }
}

/// [`merge_into_btree_map`] for a group pnpm omits when empty, so a merge
/// of two absent groups stays absent.
fn merge_optional_specifier_map_into(
    ours: &mut Option<BTreeMap<String, SpecifierAndResolution>>,
    theirs: Option<&BTreeMap<String, SpecifierAndResolution>>,
) {
    let Some(their_map) = theirs else { return };
    match ours {
        Some(our_map) => {
            merge_into_btree_map(our_map, their_map, merge_specifier_and_resolution_in_place);
        }
        None => *ours = Some(their_map.clone()),
    }
}

fn merge_specifier_and_resolution_in_place(
    ours: &mut SpecifierAndResolution,
    theirs: &SpecifierAndResolution,
) {
    assign_if_changed(&mut ours.specifier, &theirs.specifier);
    if ours.version != theirs.version
        && matches!(winner(&ours.version, &theirs.version), Winner::Theirs)
    {
        ours.version.clone_from(&theirs.version);
    }
}
