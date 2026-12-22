use pnpm_deps_restorer::VirtualStoreLayout;
use std::collections::HashMap;

/// Where the installed packages an SBOM reads metadata from live.
pub(super) enum InstalledLayouts {
    /// `--lockfile-only`: nothing is read from disk.
    LockfileOnly,
    /// The layout of the one lockfile every importer shares.
    Shared(VirtualStoreLayout),
    PerImporter(DedicatedLayouts),
}

/// The layouts dedicated lockfiles were installed with. A snapshot key names
/// a package only within its own lockfile: `file:../lib` in two projects is
/// two directories, installed in two virtual stores.
#[derive(Default)]
pub(super) struct DedicatedLayouts {
    layouts: Vec<VirtualStoreLayout>,
    /// The index in `layouts` of each workspace importer's lockfile.
    by_importer: HashMap<String, usize>,
}

/// The install holding one importer's packages.
#[derive(Clone, Copy)]
pub(super) struct Install<'a> {
    /// Tells the installs of one report apart. The walk visits a package once
    /// per install, since each may hold copies the others lack.
    pub(super) id: usize,
    pub(super) layout: &'a VirtualStoreLayout,
}

impl InstalledLayouts {
    /// The install holding the packages of `importer_id`'s dependency graph.
    pub(super) fn for_importer(&self, importer_id: &str) -> Option<Install<'_>> {
        match self {
            InstalledLayouts::LockfileOnly => None,
            InstalledLayouts::Shared(layout) => Some(Install { id: 0, layout }),
            InstalledLayouts::PerImporter(dedicated) => dedicated.for_importer(importer_id),
        }
    }

    pub(super) fn reads_installed_packages(&self) -> bool {
        match self {
            InstalledLayouts::LockfileOnly => false,
            InstalledLayouts::Shared(_) | InstalledLayouts::PerImporter(_) => true,
        }
    }
}

impl DedicatedLayouts {
    /// Records the layout one lockfile was installed with, for the workspace
    /// importers it records. An importer keeps the first lockfile it was
    /// recorded with.
    pub(super) fn add<'a>(
        &mut self,
        layout: VirtualStoreLayout,
        importer_ids: impl Iterator<Item = &'a String>,
    ) {
        let id = self.layouts.len();
        self.layouts.push(layout);
        for importer_id in importer_ids {
            self.by_importer.entry(importer_id.clone()).or_insert(id);
        }
    }

    fn for_importer(&self, importer_id: &str) -> Option<Install<'_>> {
        let id = *self.by_importer.get(importer_id)?;
        let layout = self.layouts.get(id)?;
        Some(Install { id, layout })
    }
}
