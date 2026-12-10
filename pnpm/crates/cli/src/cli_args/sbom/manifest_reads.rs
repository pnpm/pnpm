use super::{
    HashSet,
    PathBuf,
    PkgNameVerPeer,
    SbomComponent,
    VirtualStoreLayout,
    extract_author,
    extract_bugs_url,
    extract_description,
    extract_homepage,
    extract_repository,
    safe_read_package_json_from_dir,
};

/// The installed manifests the walk reads component metadata from.
///
/// A component takes its metadata from the first installed copy any importer
/// reaches. One whose first importer has no installed copy takes it from a
/// later importer's, so a merged report does not depend on which project was
/// installed.
#[derive(Default)]
pub(super) struct ManifestReads {
    /// Purls whose component carries the metadata of a manifest.
    described: HashSet<String>,
    /// Package directories already read, whether a manifest was found or not.
    read_dirs: HashSet<PathBuf>,
}

impl ManifestReads {
    /// Records that `purl`'s component already carries a manifest's
    /// metadata, such as a linked workspace project's own.
    pub(super) fn mark_described(&mut self, purl: String) {
        self.described.insert(purl);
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
        if self.described.contains(&component.purl) {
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
        component.license = manifest
            .get("license")
            .and_then(|value| value.as_str())
            .map(ToString::to_string);
        component.description = extract_description(&manifest);
        component.author = extract_author(&manifest);
        component.homepage = extract_homepage(&manifest);
        component.repository = extract_repository(&manifest);
        component.bugs_url = extract_bugs_url(&manifest);
        self.mark_described(component.purl.clone());
    }
}
