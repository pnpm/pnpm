use crate::{
    BoundProviders,
    DirectoryResolution,
    ImporterDepVersion,
    Lockfile,
    LockfileEntries,
    LockfileResolution,
    PackageKey,
    PkgName,
    ProjectSnapshot,
    ResolvedDependencyMap,
    SnapshotDepRef,
};
use pnpm_fs::lexical_normalize_posix;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use std::collections::HashMap;

/// The lockfile-relative directory that `link:` references to the importer
/// at `importer_id` point at, following the `publishConfig.directory` and
/// `linkDirectory` rules of the workspace resolver.
#[must_use]
pub fn importer_link_target(importer_id: &str, importer: &ProjectSnapshot) -> String {
    match importer.linked_publish_directory() {
        Some(publish_directory) => normalize_dir(&format!("{importer_id}/{publish_directory}")),
        None => normalize_dir(importer_id),
    }
}

/// Normalize `dir` without a trailing slash, so `dist/` and `dist` compare equal.
fn normalize_dir(dir: &str) -> String {
    let normalized = lexical_normalize_posix(dir);
    match normalized.strip_suffix('/') {
        Some(trimmed) if !trimmed.is_empty() => trimmed.to_owned(),
        _ => normalized,
    }
}

/// Reconciling `publishDirectory` or `linkDirectory` moves where links to an
/// importer point. A dependent's `link:` reference that the fold took from the
/// branch lockfile still points at the old target, so the `pre_merge`
/// reference is restored when it points at the reconciled one.
///
/// An injected package's snapshot link moves to the reconciled target when
/// the package's own importer links that alias there, unless the snapshot
/// key binds the child as a peer or has a hash that cannot be recovered: the
/// key names the old target.
///
/// `merged_link_targets` holds each importer's [`importer_link_target`] before
/// reconciliation. Reports whether any reference was restored.
pub fn restore_moved_links(
    lockfile: &mut Lockfile,
    pre_merge_importers: &HashMap<String, ProjectSnapshot>,
    merged_link_targets: &HashMap<String, String>,
    manifests: &[(String, &PackageManifest)],
) -> bool {
    let moved_targets = moved_link_targets(&lockfile.importers, merged_link_targets);
    if moved_targets.is_empty() {
        return false;
    }
    let mut restored = false;
    for (importer_id, manifest) in manifests {
        let (Some(importer), Some(pre_merge)) =
            (lockfile.importers.get_mut(importer_id), pre_merge_importers.get(importer_id))
        else {
            continue;
        };
        let target = MovedLinkContext { importer_id, manifest, moved_targets: &moved_targets };
        restored |= target.restore_importer(importer, pre_merge);
    }
    restore_snapshot_links(lockfile, &moved_targets, merged_link_targets) || restored
}

/// Each moved importer's link target before reconciliation, mapped to the
/// reconciled one.
fn moved_link_targets<'merged>(
    importers: &HashMap<String, ProjectSnapshot>,
    merged_link_targets: &'merged HashMap<String, String>,
) -> HashMap<&'merged str, String> {
    merged_link_targets
        .iter()
        .filter_map(|(importer_id, merged_target)| {
            let reconciled_target = importer_link_target(importer_id, importers.get(importer_id)?);
            (reconciled_target != *merged_target).then_some((
                merged_target.as_str(),
                reconciled_target,
            ))
        })
        .collect()
}

fn restore_snapshot_links(
    lockfile: &mut Lockfile,
    moved_targets: &HashMap<&str, String>,
    merged_link_targets: &HashMap<String, String>,
) -> bool {
    let owners = directory_owners(&lockfile.importers, merged_link_targets);
    let stale = stale_snapshot_links(lockfile, moved_targets, &owners);
    let Some(snapshots) = lockfile.snapshots.as_mut() else { return false };
    let mut restored = false;
    for StaleLink { key, group, alias, reconciled } in stale {
        let Some(snapshot) = snapshots.get_mut(&key) else { continue };
        let dependencies = match group {
            SnapshotGroup::Prod => &mut snapshot.dependencies,
            SnapshotGroup::Optional => &mut snapshot.optional_dependencies,
        };
        if let Some(reference) = dependencies
            .as_mut()
            .and_then(|deps| deps.get_mut(&alias))
        {
            *reference = SnapshotDepRef::Link(reconciled);
            restored = true;
        }
    }
    restored
}

/// Each directory an injected snapshot can copy, mapped to the importer that
/// owns it: the importer root, and its link target before and after
/// reconciliation. A directory two importers claim maps to `None`.
fn directory_owners<'importers>(
    importers: &'importers HashMap<String, ProjectSnapshot>,
    merged_link_targets: &HashMap<String, String>,
) -> HashMap<String, Option<&'importers str>> {
    let mut owners: HashMap<String, Option<&str>> = HashMap::new();
    for (importer_id, importer) in importers {
        let directories = [
            Some(normalize_dir(importer_id)),
            Some(importer_link_target(importer_id, importer)),
            merged_link_targets.get(importer_id).cloned(),
        ];
        for directory in directories.into_iter().flatten() {
            let owner = owners
                .entry(directory)
                .or_insert(Some(importer_id));
            *owner = owner.filter(|owner| *owner == importer_id);
        }
    }
    owners
}

#[derive(Clone, Copy)]
enum SnapshotGroup {
    Prod,
    Optional,
}

/// One snapshot `link:` reference [`restore_moved_links`] rewrites.
struct StaleLink {
    key: PackageKey,
    group: SnapshotGroup,
    alias: PkgName,
    reconciled: String,
}

fn stale_snapshot_links(
    lockfile: &Lockfile,
    moved_targets: &HashMap<&str, String>,
    owners: &HashMap<String, Option<&str>>,
) -> Vec<StaleLink> {
    let mut stale = Vec::new();
    for (key, snapshot) in lockfile.snapshots.iter().flatten() {
        let Some(injected) = InjectedSnapshot::of(lockfile, key, owners) else { continue };
        let groups = [
            (SnapshotGroup::Prod, &snapshot.dependencies),
            (SnapshotGroup::Optional, &snapshot.optional_dependencies),
        ];
        for (group, dependencies) in groups {
            stale.extend(
                dependencies
                    .iter()
                    .flatten()
                    .filter_map(|(alias, reference)| {
                        let reconciled = injected.stale_target(alias, reference, moved_targets)?;
                        Some(StaleLink {
                            key: key.clone(),
                            group,
                            alias: alias.clone(),
                            reconciled: reconciled.clone(),
                        })
                    }),
            );
        }
    }
    stale
}

/// The snapshot of an injected workspace package, with the importer that
/// owns the directory it copies.
struct InjectedSnapshot<'lockfile> {
    key: &'lockfile PackageKey,
    entries: LockfileEntries<'lockfile>,
    importer_id: &'lockfile str,
    importer: &'lockfile ProjectSnapshot,
}

impl<'lockfile> InjectedSnapshot<'lockfile> {
    fn of(
        lockfile: &'lockfile Lockfile,
        key: &'lockfile PackageKey,
        owners: &HashMap<String, Option<&'lockfile str>>,
    ) -> Option<Self> {
        let metadata = lockfile.packages
            .as_ref()?
            .get(&key.without_peer())?;
        let LockfileResolution::Directory(DirectoryResolution { directory }) = &metadata.resolution
        else {
            return None;
        };
        let importer_id = (*owners.get(&normalize_dir(directory))?)?;
        let importer = lockfile.importers.get(importer_id)?;
        Some(Self { key, entries: lockfile.into(), importer_id, importer })
    }

    /// The reconciled target `reference` moves to, or `None` when it stays.
    fn stale_target<'moved>(
        &self,
        alias: &PkgName,
        reference: &SnapshotDepRef,
        moved_targets: &'moved HashMap<&str, String>,
    ) -> Option<&'moved String> {
        let SnapshotDepRef::Link(target) = reference else { return None };
        moved_targets
            .get(normalize_dir(target).as_str())
            .filter(|reconciled| self.importer_links(alias, reconciled))
            .filter(|_| !self.binds_as_peer(alias, reference))
    }

    fn importer_links(&self, alias: &PkgName, target: &str) -> bool {
        self.importer
            .dependencies_by_groups([DependencyGroup::Prod, DependencyGroup::Optional])
            .any(|(name, spec)| {
                name == alias
                    && matches!(&spec.version, ImporterDepVersion::Link(path)
                        if resolve_link(self.importer_id, path) == target)
            })
    }

    /// A hash that cannot be recovered might bind any child, so it counts as
    /// binding this one.
    fn binds_as_peer(&self, alias: &PkgName, reference: &SnapshotDepRef) -> bool {
        let peers = BoundProviders::of_snapshot(self.entries, self.key);
        peers.is_hashed()
            || reference
                .peer_provider_key(alias)
                .is_some_and(|provider| peers.binds_snapshot(&provider))
    }
}

struct MovedLinkContext<'ctx> {
    importer_id: &'ctx str,
    manifest: &'ctx PackageManifest,
    moved_targets: &'ctx HashMap<&'ctx str, String>,
}

impl MovedLinkContext<'_> {
    fn restore_importer(
        &self,
        importer: &mut ProjectSnapshot,
        pre_merge: &ProjectSnapshot,
    ) -> bool {
        let mut restored_specifiers = Vec::new();
        for (group, field) in [
            (DependencyGroup::Prod, &mut importer.dependencies),
            (DependencyGroup::Dev, &mut importer.dev_dependencies),
            (DependencyGroup::Optional, &mut importer.optional_dependencies),
        ] {
            let (Some(dependencies), Some(pre_deps)) =
                (field.as_mut(), pre_merge.get_map_by_group(group))
            else {
                continue;
            };
            self.restore_group(group, dependencies, pre_deps, &mut restored_specifiers);
        }
        if restored_specifiers.is_empty() {
            return false;
        }
        if let Some(specifiers) = importer.specifiers.as_mut() {
            specifiers.extend(restored_specifiers);
        }
        true
    }

    fn restore_group(
        &self,
        group: DependencyGroup,
        dependencies: &mut ResolvedDependencyMap,
        pre_deps: &ResolvedDependencyMap,
        restored_specifiers: &mut Vec<(String, String)>,
    ) {
        let declared_specs: HashMap<&str, &str> = self.manifest
            .dependencies([group])
            .collect();
        for (dep_name, merged_spec) in dependencies.iter_mut() {
            let Some(pre_spec) = pre_deps.get(dep_name) else { continue };
            let dep_key = dep_name.to_string();
            let expected_spec = declared_specs
                .get(dep_key.as_str())
                .copied()
                .unwrap_or(merged_spec.specifier.as_str());
            if pre_spec.specifier == expected_spec
                && self.is_moved_link(&merged_spec.version, &pre_spec.version)
            {
                *merged_spec = pre_spec.clone();
                restored_specifiers.push((dep_key, pre_spec.specifier.clone()));
            }
        }
    }

    fn is_moved_link(&self, merged: &ImporterDepVersion, pre: &ImporterDepVersion) -> bool {
        let (ImporterDepVersion::Link(merged_path), ImporterDepVersion::Link(pre_path)) =
            (merged, pre)
        else {
            return false;
        };
        merged_path != pre_path
            && self.moved_targets
                .get(resolve_link(self.importer_id, merged_path).as_str())
                .is_some_and(|reconciled_target| {
                    *reconciled_target == resolve_link(self.importer_id, pre_path)
                })
    }
}

/// The lockfile-relative directory an importer's `link:` path points at.
fn resolve_link(importer_id: &str, link_path: &str) -> String {
    normalize_dir(&format!("{importer_id}/{link_path}"))
}

#[cfg(test)]
mod tests;
