//! Round-trip mismatch detection and incremental section updates.

use super::{
    super::{
        super::{
            NextSections,
            NextSnapshotEntry,
            NextSnapshots,
            read,
        },
        Explicit,
        children,
        importers::{
            importer_dependencies,
            next_importer,
        },
    },
    Snapshot,
    Snapshots,
};
use crate::{
    Lockfile,
    PackageKey,
    PkgName,
};
use rayon::prelude::*;

pub(in crate::next_format) struct DirtySections<'a> {
    snapshot_keys: Vec<&'a PackageKey>,
    importer_ids: Vec<&'a str>,
}

impl DirtySections<'_> {
    pub(in crate::next_format) fn is_empty(&self) -> bool {
        self.snapshot_keys.is_empty() && self.importer_ids.is_empty()
    }
}

impl<'a> Snapshots<'a> {
    /// Marks every reference that read back to another snapshot, returning
    /// which snapshots and importers changed.
    pub(in crate::next_format) fn mark_mismatches<'l>(
        &self,
        lockfile: &'l Lockfile,
        rebuilt: &read::Rebuilt<'_>,
        explicit: &mut Explicit,
    ) -> DirtySections<'l>
    where
        'a: 'l,
    {
        let mut snapshot_keys = Vec::new();
        for (key, name) in self.snapshot_mismatches(rebuilt) {
            if explicit.mark_snapshot_reference(key, name) {
                snapshot_keys.push(key);
            }
        }
        snapshot_keys.dedup();
        let mut importer_ids = Vec::new();
        for (id, name) in importer_mismatches(lockfile, rebuilt) {
            if explicit.mark_importer_reference(id, name) {
                importer_ids.push(id);
            }
        }
        importer_ids.dedup();
        DirtySections { snapshot_keys, importer_ids }
    }

    pub(in crate::next_format) fn update_sections(
        &self,
        sections: &mut NextSections,
        lockfile: &Lockfile,
        explicit: &Explicit,
        dirty: &DirtySections<'_>,
    ) {
        if let Some(section_snapshots) = sections.snapshots.as_mut() {
            for &key in &dirty.snapshot_keys {
                let Some(&(package, index)) = self.index.get(key) else { continue };
                let (package_key, group) = &self.by_package[package];
                if let Some(list) = section_snapshots.get_mut(package_key) {
                    list[index] = group[index].next_entry(explicit, self);
                }
            }
        }
        for &id in &dirty.importer_ids {
            if let Some(importer) = lockfile.importers.get(id) {
                sections.importers.insert(
                    id.to_string(),
                    next_importer(id, importer, explicit, self),
                );
            }
        }
    }

    pub(in super::super) fn set_unbound_peer_names<'s>(
        &self,
        section_snapshots: &'s mut NextSnapshots,
        key: &PackageKey,
    ) -> Option<&'s NextSnapshotEntry> {
        let &(package, index) = self.index.get(key)?;
        let (package_key, group) = &self.by_package[package];
        let unbound = group[index].unbound_peer_names();
        let next_entry = &mut section_snapshots.get_mut(package_key)?[index];
        next_entry.unbound_peer_dependencies = Some(unbound);
        Some(next_entry)
    }

    fn snapshot_mismatches(&self, rebuilt: &read::Rebuilt<'_>) -> Vec<(&'a PackageKey, &PkgName)> {
        self.by_package
            .par_iter()
            .flat_map_iter(|(package, snapshots)| {
                snapshots
                    .iter()
                    .enumerate()
                    .flat_map(move |(index, snapshot)| snapshot.mismatches(rebuilt, package, index))
            })
            .collect()
    }
}

impl<'a> Snapshot<'a> {
    /// The references of this snapshot that read back to another snapshot: all
    /// its bindings when its own key read back wrong, and every child that
    /// read back to another key.
    fn mismatches<'v>(
        &'v self,
        rebuilt: &read::Rebuilt<'_>,
        package: &PackageKey,
        index: usize,
    ) -> Vec<(&'a PackageKey, &'v PkgName)> {
        let wrong_key = rebuilt.snapshot_key(package, index) != Some(self.key);
        let bindings = self.binding_names().filter(|_| wrong_key);
        let changed_children = children(self.entry)
            .filter_map(|(alias, reference)| {
                let expected = reference.resolve(alias)?;
                (rebuilt.child_key(package, index, alias) != Some(&expected)).then_some(alias)
            });
        bindings
            .chain(changed_children)
            .map(|name| (self.key, name))
            .collect()
    }
}

/// The importer references that read back to another snapshot.
fn importer_mismatches<'l>(
    lockfile: &'l Lockfile,
    rebuilt: &read::Rebuilt<'_>,
) -> Vec<(&'l str, &'l PkgName)> {
    lockfile.importers
        .iter()
        .flat_map(|(id, importer)| {
            importer_dependencies(importer)
                .filter(move |(alias, spec)| {
                    spec.version
                        .resolved_key(alias)
                        .is_some_and(|expected| {
                            rebuilt.importer_child_key(id, alias) != Some(&expected)
                        })
                })
                .map(move |(alias, _)| (id.as_str(), alias))
        })
        .collect()
}
