use super::{
    SelectedProject,
    lockfile::importer_package_dirs,
    path_compare::ProjectPathKey,
    resolution::{
        ResolveBases,
        resolve_importer_dep_version,
    },
};
use pnpm_lockfile::{
    ImporterDepVersion,
    Lockfile,
};
use pnpm_package_manifest::DependencyGroup;
use std::{
    collections::HashMap,
    path::Path,
};

/// The importers of the source lockfile that a deploy reads.
pub(super) struct DeployedImporters<'a> {
    /// The deployed project's importer first, then those of the linked and
    /// injected workspace projects the deploy installs with it.
    pub(super) ids: indexmap::IndexSet<&'a str>,
    /// Whether one of them links a directory that is no workspace project,
    /// whose dependencies need fresh resolution.
    pub(super) has_external_link: bool,
}

impl<'a> DeployedImporters<'a> {
    /// `groups` are the dependency groups the deploy installs for the
    /// project at `project_id`. A workspace project it reaches is installed
    /// as a dependency, without its devDependencies.
    pub(super) fn walk(
        lockfile: &'a Lockfile,
        selected: &SelectedProject,
        lockfile_dir: &Path,
        project_id: &'a str,
        groups: &[DependencyGroup],
    ) -> Self {
        let projects = std::cell::OnceCell::new();
        let mut ids = indexmap::IndexSet::from([project_id]);
        let mut has_external_link = false;
        let mut index = 0;
        while let Some(&id) = ids.get_index(index) {
            index += 1;
            let root = lockfile_dir.join(id);
            let included = if id == project_id { groups } else { runtime_groups(groups) };
            let bases = ResolveBases { link_base: &root, file_base: lockfile_dir };
            for (target, is_link) in local_dependencies(lockfile, id, included, &bases) {
                let by_dir =
                    projects.get_or_init(|| importer_ids_by_dir(lockfile, selected, lockfile_dir));
                match by_dir.get(&ProjectPathKey::new(&target)) {
                    Some(id) => {
                        ids.insert(*id);
                    }
                    None => has_external_link |= is_link,
                }
            }
        }
        Self { ids, has_external_link }
    }
}

fn runtime_groups(included: &[DependencyGroup]) -> &'static [DependencyGroup] {
    if included.contains(&DependencyGroup::Optional) {
        &[DependencyGroup::Prod, DependencyGroup::Optional]
    } else {
        &[DependencyGroup::Prod]
    }
}

fn local_dependencies<'a>(
    lockfile: &'a Lockfile,
    id: &str,
    groups: &'a [DependencyGroup],
    bases: &'a ResolveBases<'a>,
) -> impl Iterator<Item = (std::path::PathBuf, bool)> + 'a {
    lockfile.importers
        .get(id)
        .into_iter()
        .flat_map(move |snapshot| snapshot.dependencies_by_groups(groups.iter().copied()))
        .filter_map(move |(_, dependency)| {
            let local = resolve_importer_dep_version(&dependency.version, bases)?;
            Some((local.resolved_path, matches!(dependency.version, ImporterDepVersion::Link(_))))
        })
}

fn importer_ids_by_dir<'a>(
    lockfile: &'a Lockfile,
    selected: &SelectedProject,
    lockfile_dir: &Path,
) -> HashMap<ProjectPathKey, &'a str> {
    let mut ids = HashMap::new();
    for (id, snapshot) in &lockfile.importers {
        let root = lockfile_dir.join(id);
        for dir in importer_package_dirs(&root, snapshot, &selected.projects_by_path) {
            ids.insert(ProjectPathKey::new(&dir), id.as_str());
        }
    }
    ids
}
