//! Prune a store whose global-virtual-store slots no project registers, such
//! as pnpm's store of package manager versions.
//!
//! Whatever runs a package from such a store calls [`use_slot`] on the
//! package's slot. [`StoreDir::prune_slots_unused_since_last_prune`] keeps
//! the slots used since the last prune, the slots still in use, and the
//! slots they link. It removes the rest and clears the marks, so the next
//! prune keeps only what ran in between.

use super::{
    PruneError,
    mark,
    remove_file,
    remove_unreachable_packages,
};
use crate::{
    StoreDir,
    StoreIndex,
    StoreIndexError,
    crate_slots::create_marker_file,
    decode_package_files_index,
};
use pnpm_fs::LockMode;
use std::{
    collections::HashSet,
    fs::{
        self,
        File,
        TryLockError,
    },
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// The marker file in a slot (`<store_dir>/links/<scope>/<name>/<version>/<hash>`)
/// that records a package of the slot ran since the last prune.
const SLOT_USED_FILE: &str = "used";

/// The file in a slot whose shared OS lock marks the slot in use.
const SLOT_IN_USE_FILE: &str = "in-use";

/// A slot that a package runs from, kept by every prune until the handle is
/// dropped.
#[derive(Debug)]
pub struct SlotInUse {
    /// `None` on a filesystem that cannot hold the lock, where the slot is
    /// kept by its [`SLOT_USED_FILE`] alone.
    _in_use: Option<File>,
}

/// Record that a package of the slot at `slot` ran since the last prune, and
/// keep the slot until the returned handle is dropped.
pub fn use_slot(slot: &Path) -> io::Result<SlotInUse> {
    create_marker_file(&slot.join(SLOT_USED_FILE))?;
    let in_use = pnpm_fs::open_secure_lock_file(&slot.join(SLOT_IN_USE_FILE))?;
    let in_use = pnpm_fs::lock_file(&in_use, LockMode::Shared).is_ok().then_some(in_use);
    Ok(SlotInUse { _in_use: in_use })
}

impl StoreDir {
    /// Remove every slot that is reachable neither from a slot used since
    /// the last prune or still in use (see [`use_slot`]) nor from a path in
    /// `running`. Then remove the private installs and the
    /// content-addressable files that nothing uses any more, and clear the
    /// marks. `running` holds paths inside slots that run now, such as this
    /// process's executable. Returns how many slots went.
    ///
    /// The store's `tmp/` is kept apart from the private installs: other
    /// processes hold locks in it while they resolve a package manager.
    pub fn prune_slots_unused_since_last_prune(
        &self,
        running: &[PathBuf],
    ) -> Result<usize, PruneError> {
        // Sweeping the files opens the store index, which would create a
        // store that no package manager was ever installed into.
        let root_exists = self
            .root()
            .try_exists()
            .map_err(|error| PruneError::ReadSweepDir { path: self.root().to_path_buf(), error })?;
        if !root_exists {
            return Ok(0);
        }
        let _store_lock = self.lock_for_prune().map_err(PruneError::StoreLock)?;
        let links_dir = self.links();
        let KeptSlots { used, in_use } = kept_slots(links_dir.clone())?;
        let roots: Vec<PathBuf> = used
            .iter()
            .chain(&in_use)
            .map(|slot| slot.join("node_modules"))
            .chain(running.iter().cloned())
            .collect();
        let reachable = mark::mark_reachable_slots::<mark::Host>(&links_dir, &[], &roots, &[])?;
        let removed = remove_unreachable_packages(&links_dir, &reachable)?;
        self.remove_orphaned_private_installs()
            .map_err(|error| PruneError::RemoveSlot { path: self.tmp(), error })?;
        let kept_files = self.files_of_packages_in(&reachable)?;
        crate::prune_cas::remove_unlinked_files(self, &kept_files).map_err(PruneError::PruneCas)?;
        for slot in &used {
            remove_file(&slot.join(SLOT_USED_FILE))?;
        }
        Ok(removed)
    }
}

impl StoreDir {
    /// The store files of the index rows of the packages that the `slots`
    /// (`<scope>/<name>/<version>/<hash>`) hold. A package imported by copy or
    /// clone holds no hard link to them.
    fn files_of_packages_in(
        &self,
        slots: &HashSet<PathBuf>,
    ) -> Result<HashSet<PathBuf>, PruneError> {
        let package_ids: HashSet<String> = slots
            .iter()
            .filter_map(|slot| package_id(slot))
            .collect();
        let mut files = HashSet::new();
        if package_ids.is_empty() || !StoreIndex::exists(self.root()) {
            return Ok(files);
        }
        let index_error = |error| PruneError::InUseFiles(io::Error::other(error));
        StoreIndex::open_readonly_in(self)
            .map_err(index_error)?
            .for_each_raw(|key, data| {
                let is_kept = key
                    .split_once('\t')
                    .is_some_and(|(_, package_id)| package_ids.contains(package_id));
                if is_kept {
                    let package = decode_package_files_index(&data)?;
                    files.extend(
                        package
                            .all_files()
                            .filter_map(|file| self.cas_file_path_by_mode(&file.digest, file.mode)),
                    );
                }
                Ok::<_, StoreIndexError>(())
            })
            .map_err(index_error)?;
        Ok(files)
    }
}

/// The `<name>@<version>` of the registry package in the slot at
/// `<scope>/<name>/<version>/<hash>`. An unscoped package sits under the `@`
/// scope.
fn package_id(slot: &Path) -> Option<String> {
    let mut components = slot
        .components()
        .map(|component| component.as_os_str().to_str());
    let (scope, name, version) = (components.next()??, components.next()??, components.next()??);
    Some(if scope == "@" {
        format!("{name}@{version}")
    } else {
        format!("{scope}/{name}@{version}")
    })
}

/// The slots that a prune keeps along with the slots they link.
struct KeptSlots {
    /// The slots with a [`SLOT_USED_FILE`].
    used: Vec<PathBuf>,
    /// The slots without one that a process holds in use.
    in_use: Vec<PathBuf>,
}

fn kept_slots(links_dir: PathBuf) -> Result<KeptSlots, PruneError> {
    let mut slots = vec![links_dir];
    // A slot is `<scope>/<name>/<version>/<hash>`.
    for _ in 0..4 {
        slots = subdirs(&slots)?;
    }
    let mut kept = KeptSlots { used: Vec::new(), in_use: Vec::new() };
    for slot in slots {
        if slot.join(SLOT_USED_FILE).is_file() {
            kept.used.push(slot);
        } else if is_in_use(&slot)? {
            kept.in_use.push(slot);
        }
    }
    Ok(kept)
}

// Fails on any entry it cannot read, where the sweep's listing skips it:
// a slot missed here would lose the protection of its marks.
fn subdirs(dirs: &[PathBuf]) -> Result<Vec<PathBuf>, PruneError> {
    let mut subdirs = Vec::new();
    for dir in dirs {
        let read_error = |error| PruneError::ReadSweepDir { path: dir.clone(), error };
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(read_error(error)),
        };
        for entry in entries {
            let entry = entry.map_err(read_error)?;
            if entry
                .file_type()
                .map_err(read_error)?
                .is_dir()
            {
                subdirs.push(entry.path());
            }
        }
    }
    Ok(subdirs)
}

/// Whether a process holds the lock on the [`SLOT_IN_USE_FILE`] of `slot`.
/// Where the filesystem cannot hold OS locks, no holder could take one
/// either, so the slot counts as unused.
fn is_in_use(slot: &Path) -> Result<bool, PruneError> {
    let path = slot.join(SLOT_IN_USE_FILE);
    // Write access, because NFS emulates `flock` with locks that need it.
    let in_use = match fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(PruneError::ReadSweepDir { path, error }),
    };
    Ok(matches!(
        pnpm_fs::try_lock_file(&in_use, LockMode::Exclusive),
        Err(TryLockError::WouldBlock),
    ))
}
