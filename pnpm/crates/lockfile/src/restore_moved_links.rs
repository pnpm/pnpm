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
    ResolvedDependencySpec,
    SnapshotDepRef,
};
use pnpm_fs::{
    lexical_normalize_posix,
    relative_path,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use std::{
    cell::OnceCell,
    collections::HashMap,
    path::Path,
};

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
/// reference is restored when it points at the reconciled one. A reference
/// the fold introduced whole, either in an importer the fold added or as a
/// new edge on an importer the fold kept, has no `pre_merge` reference to
/// restore, so its link is rewritten to the reconciled target instead.
/// Explicit `link:` references name a fixed directory, so they are left
/// alone even when they point at a moved target.
///
/// An injected package's snapshot link moves to the reconciled target when
/// the package's own importer links that alias there, unless the snapshot
/// key binds the child as a peer or has a hash that cannot be recovered: the
/// key names the old target.
///
/// `merged_link_targets` holds the [`importer_link_target`] of every importer
/// in the lockfile before reconciliation, including importers a filtered
/// install did not select, so a target two importers share is not taken for
/// one importer's. Reports whether any reference was restored.
pub fn restore_moved_links(
    lockfile: &mut Lockfile,
    pre_merge_importers: &HashMap<String, ProjectSnapshot>,
    merged_link_targets: &HashMap<String, String>,
    manifests: &[(String, &PackageManifest)],
) -> bool {
    let Some(reconciled_targets) =
        reconciled_link_targets(&lockfile.importers, merged_link_targets)
    else {
        return false;
    };
    let mut restored = false;
    for (importer_id, manifest) in manifests {
        let Some(importer) = lockfile.importers.get_mut(importer_id) else { continue };
        let pre_merge = pre_merge_importers.get(importer_id);
        let target =
            MovedLinkContext { importer_id, manifest, reconciled_targets: &reconciled_targets };
        restored |= target.restore_importer(importer, pre_merge);
    }
    restore_snapshot_links(lockfile, &reconciled_targets, manifests) || restored
}

/// Each merged link target mapped to the reconciled targets of the importers
/// that had it, or `None` when no importer's target moved.
fn reconciled_link_targets<'merged>(
    importers: &HashMap<String, ProjectSnapshot>,
    merged_link_targets: &'merged HashMap<String, String>,
) -> Option<HashMap<&'merged str, Vec<String>>> {
    let mut reconciled_targets: HashMap<&str, Vec<String>> = HashMap::new();
    let mut any_moved = false;
    for (importer_id, merged_target) in merged_link_targets {
        let Some(importer) = importers.get(importer_id) else { continue };
        let reconciled_target = importer_link_target(importer_id, importer);
        any_moved |= reconciled_target != *merged_target;
        reconciled_targets
            .entry(merged_target.as_str())
            .or_default()
            .push(reconciled_target);
    }
    any_moved.then_some(reconciled_targets)
}

/// Each moved target that a single importer had, mapped to its reconciled one.
fn moved_link_targets<'targets>(
    reconciled_targets: &'targets HashMap<&str, Vec<String>>,
) -> HashMap<&'targets str, &'targets str> {
    reconciled_targets
        .iter()
        .filter_map(|(merged_target, targets)| match targets.as_slice() {
            [reconciled] if reconciled != merged_target => {
                Some((*merged_target, reconciled.as_str()))
            }
            _ => None,
        })
        .collect()
}

fn restore_snapshot_links(
    lockfile: &mut Lockfile,
    reconciled_targets: &HashMap<&str, Vec<String>>,
    manifests: &[(String, &PackageManifest)],
) -> bool {
    let stale = stale_snapshot_links(
        lockfile,
        &moved_link_targets(reconciled_targets),
        &directory_owners(&lockfile.importers),
        &manifests_by_importer(manifests),
    );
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

fn manifests_by_importer<'manifest>(
    manifests: &'manifest [(String, &'manifest PackageManifest)],
) -> HashMap<&'manifest str, &'manifest PackageManifest> {
    manifests
        .iter()
        .map(|(importer_id, manifest)| (importer_id.as_str(), *manifest))
        .collect()
}

/// Each directory an injected snapshot can copy, mapped to the importer that
/// owns it: the importer root and its reconciled link target. A directory two
/// importers claim maps to `None`.
fn directory_owners(importers: &HashMap<String, ProjectSnapshot>) -> HashMap<String, Option<&str>> {
    let mut owners: HashMap<String, Option<&str>> = HashMap::new();
    for (importer_id, importer) in importers {
        for directory in [normalize_dir(importer_id), importer_link_target(importer_id, importer)] {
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
    moved_targets: &HashMap<&str, &str>,
    owners: &HashMap<String, Option<&str>>,
    manifests: &HashMap<&str, &PackageManifest>,
) -> Vec<StaleLink> {
    let mut stale = Vec::new();
    for (key, snapshot) in lockfile.snapshots.iter().flatten() {
        let Some(injected) = InjectedSnapshot::of(lockfile, key, owners, manifests) else {
            continue;
        };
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
                            reconciled: reconciled.to_owned(),
                        })
                    }),
            );
        }
    }
    stale
}

/// The snapshot of an injected workspace package, with the importer that
/// owns the directory it copies and that importer's manifest.
struct InjectedSnapshot<'lockfile, 'manifest> {
    key: &'lockfile PackageKey,
    entries: LockfileEntries<'lockfile>,
    importer_id: &'lockfile str,
    importer: &'lockfile ProjectSnapshot,
    manifest: &'manifest PackageManifest,
    peers: OnceCell<BoundProviders>,
}

impl<'lockfile, 'manifest> InjectedSnapshot<'lockfile, 'manifest> {
    fn of(
        lockfile: &'lockfile Lockfile,
        key: &'lockfile PackageKey,
        owners: &HashMap<String, Option<&'lockfile str>>,
        manifests: &HashMap<&str, &'manifest PackageManifest>,
    ) -> Option<Self> {
        let metadata = lockfile.packages
            .as_ref()?
            .get(&key.without_peer())?;
        let LockfileResolution::Directory(DirectoryResolution { directory }) = &metadata.resolution
        else {
            return None;
        };
        let importer_id = (*owners.get(&normalize_dir(directory))?)?;
        Some(Self {
            key,
            entries: lockfile.into(),
            importer_id,
            importer: lockfile.importers.get(importer_id)?,
            manifest: manifests.get(importer_id)?,
            peers: OnceCell::new(),
        })
    }

    /// The reconciled target `reference` moves to, or `None` when it stays.
    fn stale_target<'moved>(
        &self,
        alias: &PkgName,
        reference: &SnapshotDepRef,
        moved_targets: &HashMap<&str, &'moved str>,
    ) -> Option<&'moved str> {
        let SnapshotDepRef::Link(target) = reference else { return None };
        moved_targets
            .get(normalize_dir(target).as_str())
            .copied()
            .filter(|reconciled| self.importer_links(alias, reconciled))
            .filter(|_| !self.binds_as_peer(alias, reference))
    }

    /// Whether the importer links `alias` to `target` under the specifier
    /// the injected child resolves from.
    fn importer_links(&self, alias: &PkgName, target: &str) -> bool {
        let Some(child_specifier) = self.child_specifier(alias) else { return false };
        self.importer
            .dependencies_by_groups([DependencyGroup::Prod, DependencyGroup::Optional])
            .any(|(name, spec)| {
                name == alias
                    && spec.specifier == child_specifier
                    && matches!(&spec.version, ImporterDepVersion::Link(path)
                        if resolve_link(self.importer_id, path) == target)
            })
    }

    /// The manifest specifier of the injected child `alias`. An injected
    /// package resolves a child declared in both `dependencies` and
    /// `optionalDependencies` from `dependencies`, while its importer records
    /// the `optionalDependencies` one.
    fn child_specifier(&self, alias: &PkgName) -> Option<&'manifest str> {
        let alias = alias.to_string();
        [DependencyGroup::Prod, DependencyGroup::Optional]
            .into_iter()
            .find_map(|group| {
                self.manifest
                    .dependencies([group])
                    .find_map(|(name, specifier)| (name == alias).then_some(specifier))
            })
    }

    /// A hash that cannot be recovered might bind any child, so it counts as
    /// binding this one.
    fn binds_as_peer(&self, alias: &PkgName, reference: &SnapshotDepRef) -> bool {
        let peers = self.peers.get_or_init(|| BoundProviders::of_snapshot(self.entries, self.key));
        peers.is_hashed()
            || reference
                .peer_provider_key(alias)
                .is_some_and(|provider| peers.binds_snapshot(&provider))
    }
}

struct MovedLinkContext<'ctx> {
    importer_id: &'ctx str,
    manifest: &'ctx PackageManifest,
    /// Each merged link target mapped to the reconciled targets of the
    /// importers that had it. Several importers can share one merged target.
    reconciled_targets: &'ctx HashMap<&'ctx str, Vec<String>>,
}

impl MovedLinkContext<'_> {
    fn restore_importer(
        &self,
        importer: &mut ProjectSnapshot,
        pre_merge: Option<&ProjectSnapshot>,
    ) -> bool {
        let mut restored_specifiers = Vec::new();
        for (group, field) in [
            (DependencyGroup::Prod, &mut importer.dependencies),
            (DependencyGroup::Dev, &mut importer.dev_dependencies),
            (DependencyGroup::Optional, &mut importer.optional_dependencies),
        ] {
            let Some(dependencies) = field.as_mut() else { continue };
            let pre_deps = pre_merge.and_then(|pre| pre.get_map_by_group(group));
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
        pre_deps: Option<&ResolvedDependencyMap>,
        restored_specifiers: &mut Vec<(String, String)>,
    ) {
        let declared_specs: HashMap<&str, &str> = self.manifest
            .dependencies([group])
            .collect();
        for (dep_name, merged_spec) in dependencies.iter_mut() {
            let dep_key = dep_name.to_string();
            let declared_spec = declared_specs.get(dep_key.as_str()).copied();
            let restored = match pre_deps.and_then(|pre_deps| pre_deps.get(dep_name)) {
                Some(pre_spec) => self.restore_from_pre_merge(merged_spec, pre_spec, declared_spec),
                None => self.rewrite_fold_added(merged_spec, declared_spec),
            };
            if restored {
                restored_specifiers.push((dep_key, merged_spec.specifier.clone()));
            }
        }
    }

    fn restore_from_pre_merge(
        &self,
        merged_spec: &mut ResolvedDependencySpec,
        pre_spec: &ResolvedDependencySpec,
        declared_spec: Option<&str>,
    ) -> bool {
        let expected_spec = declared_spec.unwrap_or(&merged_spec.specifier);
        let restore = pre_spec.specifier == expected_spec
            && self.is_moved_link(&merged_spec.version, &pre_spec.version);
        if restore {
            *merged_spec = pre_spec.clone();
        }
        restore
    }

    fn rewrite_fold_added(
        &self,
        merged_spec: &mut ResolvedDependencySpec,
        declared_spec: Option<&str>,
    ) -> bool {
        let specifier = merged_spec.specifier.as_str();
        if declared_spec.is_some_and(|declared| declared != specifier)
            || specifier.starts_with("link:")
        {
            return false;
        }
        let Some(version) = self.moved_link_rewrite(&merged_spec.version) else { return false };
        merged_spec.version = version;
        true
    }

    /// The `link:` to the reconciled target, or `None` when `version` does
    /// not point at a moved target that a single importer owns.
    fn moved_link_rewrite(&self, version: &ImporterDepVersion) -> Option<ImporterDepVersion> {
        let link_path = version.as_link_target()?;
        let resolved = resolve_link(self.importer_id, link_path);
        let [reconciled_target] = self.reconciled_targets.get(resolved.as_str())?.as_slice() else {
            return None;
        };
        if *reconciled_target == resolved {
            return None;
        }
        let relative = relative_path(Path::new(self.importer_id), Path::new(reconciled_target));
        let relative = relative.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
        let relative = if relative.is_empty() { ".".to_owned() } else { relative };
        Some(ImporterDepVersion::Link(relative))
    }

    fn is_moved_link(&self, merged: &ImporterDepVersion, pre: &ImporterDepVersion) -> bool {
        let (ImporterDepVersion::Link(merged_path), ImporterDepVersion::Link(pre_path)) =
            (merged, pre)
        else {
            return false;
        };
        merged_path != pre_path
            && self.reconciled_targets
                .get(resolve_link(self.importer_id, merged_path).as_str())
                .is_some_and(|targets| targets.contains(&resolve_link(self.importer_id, pre_path)))
    }
}

/// The lockfile-relative directory an importer's `link:` path points at.
fn resolve_link(importer_id: &str, link_path: &str) -> String {
    normalize_dir(&format!("{importer_id}/{link_path}"))
}

#[cfg(test)]
mod tests;
