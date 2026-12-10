use super::{
    HashMap,
    VirtualStoreLayout,
};

/// Where the installed packages an SBOM reads metadata from live.
pub(super) enum InstalledLayouts {
    /// `--lockfile-only`: nothing is read from disk.
    LockfileOnly,
    /// The layout of the one lockfile every importer shares.
    Shared(VirtualStoreLayout),
    /// Dedicated lockfiles, keyed by workspace importer id. A snapshot key
    /// names a package only within its own lockfile: `file:../lib` in two
    /// projects is two directories, installed in two virtual stores.
    PerImporter(HashMap<String, VirtualStoreLayout>),
}

impl InstalledLayouts {
    /// The layout holding the packages of `importer_id`'s dependency graph.
    pub(super) fn for_importer(&self, importer_id: &str) -> Option<&VirtualStoreLayout> {
        match self {
            InstalledLayouts::LockfileOnly => None,
            InstalledLayouts::Shared(layout) => Some(layout),
            InstalledLayouts::PerImporter(by_importer) => by_importer.get(importer_id),
        }
    }

    pub(super) fn reads_installed_packages(&self) -> bool {
        match self {
            InstalledLayouts::LockfileOnly => false,
            InstalledLayouts::Shared(_) | InstalledLayouts::PerImporter(_) => true,
        }
    }
}
