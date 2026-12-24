use super::{
    BomRef,
    SbomComponent,
    metadata::{
        extract_bugs_url,
        extract_description,
        extract_repository,
    },
};
use pnpm_deps_restorer::VirtualStoreLayout;
use pnpm_lockfile::PkgNameVerPeer;
use pnpm_package_manifest::{
    extract_author,
    extract_homepage,
    extract_license,
    safe_read_package_json_from_dir,
};
use std::{
    collections::HashSet,
    path::PathBuf,
};

/// The installed manifests the walk reads component metadata from.
///
/// A component takes its metadata from the first installed copy any importer
/// reaches. One whose first importer has no installed copy takes it from a
/// later importer's, so a merged report does not depend on which project was
/// installed.
#[derive(Default)]
pub(super) struct ManifestReads {
    /// The `bom_ref` of each component that carries the metadata of a manifest.
    described: HashSet<BomRef>,
    /// Package directories already read, whether a manifest was found or not.
    read_dirs: HashSet<PathBuf>,
}

impl ManifestReads {
    /// Records that the component `bom_ref` already carries a manifest's
    /// metadata, such as a linked workspace project's own.
    pub(super) fn mark_described(&mut self, bom_ref: BomRef) {
        self.described.insert(bom_ref);
    }

    /// Fills `component`'s metadata from the copy of `key` installed in
    /// `layout`, unless the component already has a manifest's metadata or
    /// that directory was read before.
    pub(super) fn describe(
        &mut self,
        component: &mut SbomComponent,
        key: &PkgNameVerPeer,
        layout: Option<&VirtualStoreLayout>,
    ) {
        let Some(layout) = layout else {
            return;
        };
        if self.described.contains(&component.bom_ref) {
            return;
        }
        let pkg_dir = layout
            .slot_dir(key)
            .join("node_modules")
            .join(&component.name);
        if self.read_dirs.contains(&pkg_dir) {
            return;
        }
        let manifest = safe_read_package_json_from_dir(&pkg_dir);
        self.read_dirs.insert(pkg_dir);
        let Ok(Some(manifest)) = manifest else {
            return;
        };
        component.license = extract_license(&manifest);
        component.description = extract_description(&manifest);
        component.author = extract_author(&manifest);
        component.homepage = extract_homepage(&manifest);
        component.repository = extract_repository(&manifest);
        component.bugs_url = extract_bugs_url(&manifest);
        self.mark_described(component.bom_ref.clone());
    }
}
