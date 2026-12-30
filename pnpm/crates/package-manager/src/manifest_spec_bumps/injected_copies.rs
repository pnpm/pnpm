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
    let bumps_by_outside_copy = bumps_by_outside_copy(lockfile, manifests, declarations);
    let bumps_by_dir = bumps_by_copied_dir(lockfile, manifests, declarations);
    for metadata in lockfile.packages.iter_mut().flat_map(HashMap::values_mut) {
        let LockfileResolution::Directory(directory) = &metadata.resolution else { continue };
        let bumps = bumps_by_outside_copy
            .get(&directory.directory)
            .or_else(|| bumps_by_dir.get(&directory.source_dir(Path::new(""))));
        for bump in bumps.into_iter().flatten() {
            move_recorded_range(metadata, bump);
        }
    }
}

/// The bumps a copy of an importer that publishes from outside itself records,
/// by the directory the copy is recorded with. That path names the importer,
/// which describes the copy. When nested importers spell it the same way, the
/// outermost one does.
fn bumps_by_outside_copy<'a>(
    lockfile: &Lockfile,
    manifests: &'a ImporterBumps,
    declarations: &ImporterDeclarations<'_>,
) -> HashMap<String, Vec<&'a ImporterBump>> {
    let mut publishers: Vec<(String, &str)> = lockfile.importers
        .iter()
        .filter_map(|(importer_id, importer)| {
            let package_dir = Path::new(importer_id).join(importer.linked_publish_directory()?);
            let recorded = pnpm_resolving_npm_resolver::recorded_workspace_package_dir(
                Path::new(""),
                &package_dir,
            );
            let recorded_path = Path::new(&recorded);
            (pnpm_fs::lexical_normalize(recorded_path) != recorded_path).then_some((
                recorded,
                &**importer_id,
            ))
        })
        .collect();
    publishers.sort_by_key(|(_, importer_id)| {
        std::cmp::Reverse(Path::new(importer_id).components().count())
    });
    publishers
        .into_iter()
        .map(|(recorded, importer_id)| {
            (recorded, recorded_bumps(manifests, declarations, importer_id))
        })
        .collect()
}

/// The bumps other copies record, by the directory they are made from, relative
/// to the lockfile. They come from the project whose manifest describes the directory:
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
