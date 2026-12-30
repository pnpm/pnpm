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
    let bumps_by_dir = bumps_by_copied_dir(lockfile, manifests, declarations);
    for metadata in lockfile.packages.iter_mut().flat_map(HashMap::values_mut) {
        let LockfileResolution::Directory(directory) = &metadata.resolution else { continue };
        let bumps = bumps_by_dir.get(&directory.source_dir(Path::new("")));
        for bump in bumps.into_iter().flatten() {
            move_recorded_range(metadata, bump);
        }
    }
}

/// The bumps a copy records, by each directory a copy of their importer is
/// made from, relative to the lockfile: the project, and the
/// `publishConfig.directory` injected in place of it.
fn bumps_by_copied_dir<'a>(
    lockfile: &Lockfile,
    manifests: &'a ImporterBumps,
    declarations: &ImporterDeclarations<'_>,
) -> HashMap<PathBuf, Vec<&'a ImporterBump>> {
    let mut bumps_by_dir = HashMap::new();
    for (importer_id, bumps) in manifests {
        let bumps: Vec<&ImporterBump> = bumps
            .iter()
            .filter(|bump| !is_shadowed_optional(declarations, importer_id, bump))
            .collect();
        let project_dir = Path::new(importer_id);
        let publish_dir = lockfile.importers
            .get(importer_id)
            .and_then(|importer| importer.publish_directory.as_deref());
        if let Some(publish_dir) = publish_dir {
            let publish_dir = pnpm_fs::lexical_normalize(&project_dir.join(publish_dir));
            bumps_by_dir.insert(publish_dir, bumps.clone());
        }
        bumps_by_dir.insert(pnpm_fs::lexical_normalize(project_dir), bumps);
    }
    bumps_by_dir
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
