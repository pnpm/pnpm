use crate::resolve_dependency_tree::{
    DependencySpec,
    importer_catalog_references,
    importer_direct_groups,
    importer_direct_wanted_specs,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};

use super::{
    ResolveImporterError,
    ResolveImporterOptions,
};

pub(crate) struct DirectSeeds {
    pub(crate) initial_wanted: Vec<DependencySpec>,
    pub(crate) parent_pkg_aliases: HashSet<String>,
    /// See [`importer_catalog_references`].
    pub(crate) catalog_references: HashMap<String, String>,
}

impl DirectSeeds {
    pub(crate) fn of<DependencyGroupList>(
        manifest: &PackageManifest,
        dependency_groups: DependencyGroupList,
        opts: &ResolveImporterOptions,
    ) -> Result<Self, ResolveImporterError>
    where
        DependencyGroupList: IntoIterator<Item = DependencyGroup>,
    {
        let groups = importer_direct_groups(dependency_groups, opts.peers.auto_install_peers);
        let initial_wanted = importer_direct_wanted_specs(
            manifest,
            groups.iter().copied(),
            opts.peers.auto_install_peers,
            &opts.resolution.catalogs,
            opts.resolution.catalogs_dir.as_deref(),
        )?;
        Ok(Self {
            parent_pkg_aliases: initial_wanted
                .iter()
                .map(|spec| spec.alias.clone())
                .collect(),
            initial_wanted,
            catalog_references: if opts.resolution.catalogs.is_empty() {
                HashMap::default()
            } else {
                importer_catalog_references(manifest, &groups)
            },
        })
    }
}
