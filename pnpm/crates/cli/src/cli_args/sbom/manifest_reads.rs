use super::{
    HashSet,
    Path,
    PathBuf,
    PkgNameVerPeer,
    SbomComponent,
    VirtualStoreLayout,
    extract_author,
    extract_bugs_url,
    extract_description,
    extract_homepage,
    extract_license,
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
    /// `--gather-license-texts`: components also carry the license texts
    /// found in their installed package directory.
    gather_license_texts: bool,
}

impl ManifestReads {
    pub(super) fn new(gather_license_texts: bool) -> Self {
        Self { gather_license_texts, ..Default::default() }
    }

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
        if self.gather_license_texts {
            component.license_texts = read_license_texts(&pkg_dir);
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
        self.mark_described(component.purl.clone());
    }
}

/// The license texts shipped in an installed package directory, ordered by
/// file name. Best-effort: entries that cannot be read as text are skipped.
fn read_license_texts(pkg_dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(pkg_dir) else {
        return Vec::new();
    };
    let mut file_names: Vec<_> = entries
        .flatten()
        .map(|entry| entry.file_name())
        .filter(|name| is_license_file_name(name))
        .collect();
    file_names.sort_unstable();
    file_names
        .into_iter()
        .filter_map(|name| std::fs::read_to_string(pkg_dir.join(name)).ok())
        .collect()
}

fn is_license_file_name(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    let lowercase = name.to_ascii_lowercase();
    lowercase.starts_with("license")
        || lowercase.starts_with("licence")
        || lowercase.starts_with("copying")
}

#[cfg(test)]
mod tests;
