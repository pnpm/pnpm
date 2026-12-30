//! Where a slot's directories are, and creating them.

use super::CreateVirtualDirError;
use crate::{
    VirtualStoreLayout,
    safe_join_modules_dir::{
        InvalidDependencyAliasError,
        safe_join_modules_dir,
    },
};
use pnpm_lockfile::PackageKey;
use std::{
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

pub(super) struct SlotPaths {
    pub(super) slot_dir: PathBuf,
    pub(super) node_modules: PathBuf,
    pub(super) save_path: PathBuf,
}

impl SlotPaths {
    /// Refuses a slot outside the virtual store.
    pub(super) fn of(
        layout: &VirtualStoreLayout,
        package_key: &PackageKey,
    ) -> Result<Self, CreateVirtualDirError> {
        if !layout.is_slot_contained(package_key) {
            return Err(CreateVirtualDirError::InvalidAlias(InvalidDependencyAliasError {
                modules: layout.package_store_dir().to_path_buf(),
                alias: package_key.to_string(),
            }));
        }
        let slot_dir = layout.slot_dir(package_key);
        let node_modules = slot_dir.join("node_modules");
        let save_path = safe_join_modules_dir(&node_modules, &package_key.name.to_string())
            .map_err(CreateVirtualDirError::InvalidAlias)?;
        Ok(Self { slot_dir, node_modules, save_path })
    }
}

/// Two direct `mkdir`s instead of one `create_dir_all` on the deepest path:
/// the recursive form probes bottom-up with a failing `mkdir` per missing
/// ancestor before creating them top-down, which on the APFS-serialized
/// metadata path costs a large install ~3 extra syscalls per slot. The
/// virtual-store root exists (steady state), only its absence falls back to
/// the recursive form.
pub(super) fn create_slot_dirs(
    slot_dir: &Path,
    virtual_node_modules_dir: &Path,
) -> Result<(), CreateVirtualDirError> {
    match fs::create_dir(slot_dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(slot_dir)
                .map_err(|error| CreateVirtualDirError::CreateSlotDir {
                    dir: slot_dir.to_path_buf(),
                    error,
                })?;
        }
        Err(error) => {
            return Err(CreateVirtualDirError::CreateSlotDir {
                dir: slot_dir.to_path_buf(),
                error,
            });
        }
    }
    match fs::create_dir(virtual_node_modules_dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(CreateVirtualDirError::CreateNodeModulesDir {
            dir: virtual_node_modules_dir.to_path_buf(),
            error,
        }),
    }
}
