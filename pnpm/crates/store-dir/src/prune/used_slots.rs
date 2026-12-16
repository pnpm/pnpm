//! Prune a store whose global-virtual-store slots no project registers, such
//! as pnpm's store of package manager versions.
//!
//! Whatever runs a package from such a store marks the package's slot with
//! [`mark_slot_used`]. [`StoreDir::prune_slots_unused_since_last_prune`]
//! keeps the marked slots and the slots they link, removes the rest, and
//! clears the marks, so the next prune keeps only what ran in between.

use super::{
    PruneError,
    list_subdirs,
    mark,
    remove_file,
    remove_unreachable_packages,
};
use crate::{
    StoreDir,
    crate_slots::create_marker_file,
};
use std::{
    collections::HashSet,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// The marker file in a slot (`<store_dir>/links/<scope>/<name>/<version>/<hash>`)
/// that records a package of the slot ran since the last prune.
const SLOT_USED_FILE: &str = "used";

/// Record that a package of the slot at `slot` ran since the last prune.
pub fn mark_slot_used(slot: &Path) -> io::Result<()> {
    create_marker_file(&slot.join(SLOT_USED_FILE))
}

impl StoreDir {
    /// Remove every slot that neither a slot marked by [`mark_slot_used`] nor
    /// a path in `running` links, then the content-addressable files and the
    /// private installs that nothing uses any more, and clear the marks.
    /// `running` holds paths inside slots that run now, such as this
    /// process's executable. Returns how many slots went.
    ///
    /// The store's `tmp/` is kept apart from the private installs: other
    /// processes hold locks in it while they resolve a package manager.
    pub fn prune_slots_unused_since_last_prune(
        &self,
        running: &[PathBuf],
    ) -> Result<usize, PruneError> {
        let _store_lock = self.lock_for_prune().map_err(PruneError::StoreLock)?;
        let links_dir = self.links();
        let used_slots = used_slots(links_dir.clone())?;
        let roots: Vec<PathBuf> = used_slots
            .iter()
            .map(|slot| slot.join("node_modules"))
            .chain(running.iter().cloned())
            .collect();
        let reachable = mark::mark_reachable_slots::<mark::Host>(&links_dir, &[], &roots, &[])?;
        let removed = remove_unreachable_packages(&links_dir, &reachable)?;
        crate::prune_cas::remove_unlinked_files(self, &HashSet::new())
            .map_err(PruneError::PruneCas)?;
        self.remove_orphaned_private_installs()
            .map_err(|error| PruneError::RemoveSlot { path: self.tmp(), error })?;
        for slot in &used_slots {
            remove_file(&slot.join(SLOT_USED_FILE))?;
        }
        Ok(removed)
    }
}

/// The slots under `links_dir` that hold a [`SLOT_USED_FILE`].
fn used_slots(links_dir: PathBuf) -> Result<Vec<PathBuf>, PruneError> {
    let mut dirs = vec![links_dir];
    // A slot is `<scope>/<name>/<version>/<hash>`.
    for _ in 0..4 {
        dirs = subdirs(&dirs)?;
    }
    Ok(dirs
        .into_iter()
        .filter(|slot| slot.join(SLOT_USED_FILE).is_file())
        .collect())
}

fn subdirs(dirs: &[PathBuf]) -> Result<Vec<PathBuf>, PruneError> {
    let mut subdirs = Vec::new();
    for dir in dirs {
        subdirs.extend(
            list_subdirs(dir)?
                .into_iter()
                .map(|name| dir.join(name)),
        );
    }
    Ok(subdirs)
}
