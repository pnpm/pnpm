//! Where each snapshot's slot is, and which directories hold slots.

use super::{
    RuntimeSlots,
    VirtualStoreLayout,
    is_single_gvs_path_component,
};
use pnpm_graph_hasher::join_global_virtual_store_path;
use pnpm_lockfile::PackageKey;
use std::path::{
    Path,
    PathBuf,
};

impl VirtualStoreLayout {
    /// Absolute directory that holds `node_modules/<name>` for one
    /// snapshot. Falls back to
    /// [`PkgNameVerPeer::to_virtual_store_name`](pnpm_lockfile::PkgNameVerPeer::to_virtual_store_name)
    /// when GVS is off, or when GVS is on but the key isn't in the
    /// precomputed map (which would indicate a bug; every snapshot
    /// the install touches must have been visited in
    /// [`Self::new`]; the fallback is defensive rather than expected
    /// to fire).
    #[must_use]
    pub fn slot_dir(&self, key: &PackageKey) -> PathBuf {
        if let Some(slot_dir) = self.runtime_slots
            .as_ref()
            .and_then(|runtime_slots| runtime_slots.slot_dir(key))
        {
            return slot_dir;
        }
        let suffix = match &self.gvs_suffixes {
            Some(map) => map
                .get(key)
                .cloned()
                .unwrap_or_else(|| key.to_virtual_store_name(self.virtual_store_dir_max_length)),
            None => key.to_virtual_store_name(self.virtual_store_dir_max_length),
        };
        // The flat non-GVS `to_virtual_store_name` fallback carries no
        // `/`, so it too can route through the GVS join (which then just
        // pushes it as a single component).
        join_global_virtual_store_path(self.package_store_dir.clone(), &suffix)
    }

    /// Whether `key`'s virtual-store slot is lexically contained within the store
    /// (and within the package directory in global-virtual-store mode).
    #[must_use]
    pub fn is_slot_contained(&self, key: &PackageKey) -> bool {
        let slot_dir = self.slot_dir(key);
        let store_dir = self.slot_store_dir(key);
        if !pnpm_fs::is_subdir(store_dir, &slot_dir) {
            return false;
        }
        if self.is_global_slot(key) {
            return is_gvs_slot_contained(store_dir.to_path_buf(), key, &slot_dir);
        }
        true
    }

    /// Whether the snapshot's slot is in the global virtual store, so
    /// other projects share it. Every slot is under
    /// [`Self::enable_global_virtual_store`], and a runtime's slot is in
    /// a project-local install too.
    #[must_use]
    pub(crate) fn is_global_slot(&self, key: &PackageKey) -> bool {
        self.enable_global_virtual_store() || self.runtime_slot_store_dir(key).is_some()
    }

    /// The directory that holds the snapshot's slot:
    /// [`Self::package_store_dir`], unless the slot is a runtime's in a
    /// project-local install.
    fn slot_store_dir(&self, key: &PackageKey) -> &Path {
        self.runtime_slot_store_dir(key).unwrap_or(&self.package_store_dir)
    }

    /// Whether `path` is in a directory this layout places slots in, so a
    /// link to it is one an install created.
    #[must_use]
    pub(crate) fn holds_slot_path(&self, path: &Path) -> bool {
        pnpm_fs::is_subdir(&self.package_store_dir, path)
            || self.runtime_slots
                .as_deref()
                .is_some_and(|runtime_slots| {
                    pnpm_fs::is_subdir(runtime_slots.global_virtual_store_dir(), path)
                })
    }

    /// Whether the snapshot is a runtime this project-local layout places
    /// in the global virtual store.
    #[must_use]
    pub(crate) fn is_runtime_slot(&self, key: &PackageKey) -> bool {
        self.runtime_slot_store_dir(key).is_some()
    }

    fn runtime_slot_store_dir(&self, key: &PackageKey) -> Option<&Path> {
        self.runtime_slots
            .as_deref()
            .filter(|runtime_slots| runtime_slots.contains(key))
            .map(RuntimeSlots::global_virtual_store_dir)
    }
}

fn is_gvs_slot_contained(store_dir: PathBuf, key: &PackageKey, slot_dir: &Path) -> bool {
    let name = key.name.to_string();
    let prefix = if name.starts_with('@') { "" } else { "@/" };
    let package_dir = pnpm_fs::join_slash_separated_path(store_dir, &format!("{prefix}{name}"));
    if !pnpm_fs::is_subdir(&package_dir, slot_dir) {
        return false;
    }
    let parent_norm = pnpm_fs::lexical_normalize(&package_dir);
    let child_norm = pnpm_fs::lexical_normalize(slot_dir);
    let Ok(relative) = child_norm.strip_prefix(&parent_norm) else {
        return false;
    };
    let mut components = relative.components();
    let (
        Some(std::path::Component::Normal(version)),
        Some(std::path::Component::Normal(_hash)),
        None,
    ) = (components.next(), components.next(), components.next())
    else {
        return false;
    };
    is_single_gvs_path_component(&version.to_string_lossy())
}
