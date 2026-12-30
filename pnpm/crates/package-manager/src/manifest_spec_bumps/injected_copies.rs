//! The ranges that the `packages` entries of a project's injected copies
//! record.

use super::{
    ImporterBump,
    ImporterBumps,
    ImporterDeclarations,
};
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
    PackageMetadata,
    ProjectSnapshot,
};
use pnpm_package_manifest::DependencyGroup;
use std::{
    collections::HashMap,
    path::{
        Path,
        PathBuf,
    },
};

/// Move the ranges that the directory packages copied from a bumped importer
/// record.
pub(super) fn apply_injected_copy_bumps(
    lockfile: &mut Lockfile,
    manifests: &ImporterBumps,
    declarations: &ImporterDeclarations<'_>,
) {
    if manifests.is_empty() {
        return;
    }
    let bumps_by_dir = bumps_by_copied_dir(lockfile, manifests, declarations);
    for metadata in lockfile.packages.iter_mut().flat_map(HashMap::values_mut) {
        let LockfileResolution::Directory(directory) = &metadata.resolution else { continue };
        let bumps = match outside_publisher(&lockfile.importers, &directory.directory) {
            Some(importer_id) => recorded_bumps(manifests, declarations, importer_id),
            None => bumps_by_dir
                .get(&directory.source_dir(Path::new("")))
                .cloned()
                .unwrap_or_default(),
        };
        for bump in bumps {
            move_recorded_range(metadata, bump);
        }
    }
}

/// The importer whose directory `recorded` leaves to reach the directory the
/// importer publishes from. It describes the copy, as the frozen install
/// check reads it.
fn outside_publisher<'a>(
    importers: &'a HashMap<String, ProjectSnapshot>,
    recorded: &str,
) -> Option<&'a str> {
    let (project, publish_dir) =
        pnpm_resolving_npm_resolver::split_outside_publish_directory(recorded)?;
    let (importer_id, importer) = importers.get_key_value(project)?;
    let same_dir = |dir: &str| pnpm_fs::lexical_normalize(&Path::new(project).join(dir));
    (same_dir(importer.linked_publish_directory()?) == same_dir(publish_dir)).then_some(
        &**importer_id,
    )
}

/// The bumps other copies record, by the directory it is made from, relative to the
/// lockfile. They come from the project whose manifest describes the directory:
/// the nearest one above it that publishes from it, else the one in it. See
/// [`pnpm_resolving_local_resolver::local_directory_manifest`].
fn bumps_by_copied_dir<'a>(
    lockfile: &Lockfile,
    manifests: &'a ImporterBumps,
    declarations: &ImporterDeclarations<'_>,
) -> HashMap<PathBuf, Vec<&'a ImporterBump>> {
    let mut describing_importers: HashMap<PathBuf, &str> = manifests
        .keys()
        .map(|importer_id| (pnpm_fs::lexical_normalize(Path::new(importer_id)), &**importer_id))
        .collect();
    let mut published_dirs: Vec<(PathBuf, PathBuf, &str)> = lockfile.importers
        .iter()
        .filter_map(|(importer_id, importer)| {
            let project_dir = pnpm_fs::lexical_normalize(Path::new(importer_id));
            let publish_dir = importer.publish_directory.as_deref()?;
            let publish_dir = pnpm_fs::lexical_normalize(&project_dir.join(publish_dir));
            (publish_dir != project_dir && publish_dir.starts_with(&project_dir)).then_some((
                project_dir,
                publish_dir,
                &**importer_id,
            ))
        })
        .collect();
    published_dirs.sort_by_key(|(project_dir, _, _)| project_dir.components().count());
    for (_, publish_dir, importer_id) in published_dirs {
        describing_importers.insert(publish_dir, importer_id);
    }
    describing_importers
        .into_iter()
        .map(|(dir, importer_id)| (dir, recorded_bumps(manifests, declarations, importer_id)))
        .collect()
}

fn recorded_bumps<'a>(
    manifests: &'a ImporterBumps,
    declarations: &ImporterDeclarations<'_>,
    importer_id: &str,
) -> Vec<&'a ImporterBump> {
    manifests
        .get(importer_id)
        .into_iter()
        .flatten()
        .filter(|bump| !is_shadowed_optional(declarations, importer_id, bump))
        .collect()
}

/// Whether `dependencies` declares the bumped optional dependency too. A copy
/// records one range for it, the one from `dependencies`.
fn is_shadowed_optional(
    declarations: &ImporterDeclarations<'_>,
    importer_id: &str,
    bump: &ImporterBump,
) -> bool {
    bump.manifest_group == DependencyGroup::Optional
        && declarations.declares(importer_id, DependencyGroup::Prod, &bump.alias.to_string())
}

/// Only an entry that still carries the declared text moves, because a
/// manifest hook may have given the copy another range.
fn move_recorded_range(metadata: &mut PackageMetadata, bump: &ImporterBump) {
    let alias = bump.alias.to_string();
    recorded_ranges_mut(metadata, bump.manifest_group)
        .into_iter()
        .flatten()
        .filter_map(|recorded| recorded.get_mut(&alias))
        .filter(|range| **range == bump.declared)
        .for_each(|range| range.clone_from(&bump.bumped));
}

/// Where a directory package records the ranges its manifest declares under
/// `group`. It records no dev dependencies.
fn recorded_ranges_mut(
    metadata: &mut PackageMetadata,
    group: DependencyGroup,
) -> [Option<&mut HashMap<String, String>>; 2] {
    match group {
        DependencyGroup::Prod | DependencyGroup::Optional => {
            let Some(specifiers) = metadata.specifiers.as_mut() else { return [None, None] };
            [specifiers.dependencies.as_mut(), specifiers.optional_dependencies.as_mut()]
        }
        DependencyGroup::Peer => [metadata.peer_dependencies.as_mut(), None],
        DependencyGroup::Dev => [None, None],
    }
}
