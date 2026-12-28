use super::{
    metadata::normalize_link_path,
    walk::TransitiveEdges,
};
use pnpm_lockfile::{
    Lockfile,
    PackageKey,
    ResolvedDependencySpec,
};
use std::collections::HashSet;

/// What the projects of one report reach without a `devDependencies` entry.
/// It covers every dependency group, so a report that leaves some out marks
/// the same components as development as one that has them all.
#[derive(Default)]
pub(super) struct RuntimeReach {
    pub(super) packages: HashSet<PackageKey>,
    pub(super) linked_importers: HashSet<String>,
}

impl RuntimeReach {
    pub(super) fn of_importers(
        lockfile: &Lockfile,
        importer_ids: Vec<String>,
        transitive: TransitiveEdges<'_>,
    ) -> Self {
        let mut reach = Self::default();
        let direct = reach.add_linked_importers(lockfile, importer_ids);
        reach.add_packages(lockfile, direct, transitive);
        reach
    }

    /// Follows the projects' links and returns the packages all of these
    /// projects depend on directly.
    fn add_linked_importers(
        &mut self,
        lockfile: &Lockfile,
        mut queue: Vec<String>,
    ) -> Vec<PackageKey> {
        let mut direct = Vec::new();
        let mut walked = HashSet::new();
        while let Some(importer_id) = queue.pop() {
            let Some(importer) = lockfile.importers.get(&importer_id) else {
                continue;
            };
            if !walked.insert(importer_id.clone()) {
                continue;
            }
            let runtime_groups = [&importer.dependencies, &importer.optional_dependencies];
            for (name, spec) in runtime_groups
                .into_iter()
                .flatten()
                .flatten()
            {
                if let Some(target_id) = linked_importer_id(lockfile, &importer_id, spec) {
                    self.linked_importers.insert(target_id.clone());
                    queue.push(target_id);
                }
                direct.extend(spec.version.resolved_key(name));
            }
        }
        direct
    }

    fn add_packages(
        &mut self,
        lockfile: &Lockfile,
        mut queue: Vec<PackageKey>,
        transitive: TransitiveEdges<'_>,
    ) {
        while let Some(key) = queue.pop() {
            if self.packages.contains(&key) {
                continue;
            }
            if let Some(snapshot) = lockfile.snapshots
                .as_ref()
                .and_then(|snapshots| snapshots.get(&key))
            {
                queue.extend(transitive.children(&key, snapshot));
            }
            self.packages.insert(key);
        }
    }
}

/// The importer a `link:` dependency of `importer_id` resolves to.
pub(super) fn linked_importer_id(
    lockfile: &Lockfile,
    importer_id: &str,
    spec: &ResolvedDependencySpec,
) -> Option<String> {
    normalize_link_path(importer_id, spec.version.as_link_target()?)
        .filter(|target_id| lockfile.importers.contains_key(target_id))
}
