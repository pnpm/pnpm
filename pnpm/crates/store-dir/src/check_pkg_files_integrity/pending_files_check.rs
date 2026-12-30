use super::{
    FilesMap,
    VerifiedFileKey,
    VerifiedFilesCache,
    verify_file,
};
use crate::{
    CafsFileInfo,
    SideEffectsOverlay,
    StoreDir,
};
use pnpm_fs::FileMode;
use rayon::prelude::*;
use std::{
    borrow::Cow,
    collections::HashMap,
    path::Path,
};

/// The on-disk check of one store-index row's files, split off its
/// map building by [`defer_pkg_files_integrity`](super::defer_pkg_files_integrity).
#[derive(Debug)]
pub struct PendingFilesCheck {
    pub(super) files: HashMap<String, CafsFileInfo>,
    pub(super) algo: String,
}

impl PendingFilesCheck {
    /// Whether every file the row records is still on disk with its
    /// recorded content. A file already in `verified_files_cache` is
    /// trusted without a stat; one that passes here is added to it.
    ///
    /// Records the mode of each file that passes on its entry in every map
    /// of `maps` that names the same store file.
    ///
    /// Every file is checked, so a run reports all of a row's problems.
    /// A row with many files checks them in parallel: each check is a
    /// stat, and on a network filesystem the stats of one package would
    /// otherwise queue behind each other for seconds.
    #[must_use]
    pub fn verify(
        self,
        store_dir: &StoreDir,
        verified_files_cache: &VerifiedFilesCache,
        maps: &[&FilesMap],
    ) -> bool {
        let row = RowCheck { store_dir, verified_files_cache, maps, algo: &self.algo };
        let failed = if self.files.len() < PARALLEL_FILES_CHECK_MIN {
            self.files
                .into_iter()
                .map(|(filename, info)| row.passes(&filename, info))
                .filter(|passed| !passed)
                .count()
        } else {
            self.files
                .into_par_iter()
                .map(|(filename, info)| row.passes(&filename, info))
                .filter(|passed| !passed)
                .count()
        };
        failed == 0
    }
}

/// What the check of every file of one row shares.
struct RowCheck<'a> {
    store_dir: &'a StoreDir,
    verified_files_cache: &'a VerifiedFilesCache,
    maps: &'a [&'a FilesMap],
    algo: &'a str,
}

impl RowCheck<'_> {
    fn passes(&self, filename: &str, info: CafsFileInfo) -> bool {
        let Some(path) = self.path_of(filename, &info) else { return false };
        let Some(mode) = self.verified_mode(&path, filename, info) else { return false };
        if let Some(mode) = mode {
            record_mode(self.maps, filename, &path, mode);
        }
        true
    }

    /// The path the row's base map already holds for the file, or a computed
    /// one. `None` for a malformed digest, which already failed the row's maps.
    fn path_of(&self, filename: &str, info: &CafsFileInfo) -> Option<Cow<'_, Path>> {
        if let Some(file) = self.maps
            .first()
            .and_then(|base| base.get(filename))
        {
            return Some(Cow::Borrowed(&file.path));
        }
        self.store_dir.cas_file_path_by_mode(&info.digest, info.mode).map(Cow::Owned)
    }

    /// See [`verify_file`], which this runs once per store file.
    #[expect(
        clippy::option_option,
        reason = "outer `None` fails the verification, inner `None` is a file whose mode is unknown off Unix"
    )]
    fn verified_mode(
        &self,
        path: &Path,
        filename: &str,
        info: CafsFileInfo,
    ) -> Option<Option<FileMode>> {
        let executable = pnpm_fs::file_mode::is_executable(FileMode::from_mode(info.mode));
        let key = VerifiedFileKey { digest: info.digest, executable };
        if let Some(mode) = self.verified_files_cache.get(&key) {
            return Some(*mode);
        }
        let info = CafsFileInfo { digest: key.digest, ..info };
        let mode = verify_file(path, filename, &info, self.algo)?;
        self.verified_files_cache.insert(VerifiedFileKey { digest: info.digest, executable }, mode);
        Some(mode)
    }
}

/// `base` and the files of every overlay in `overlays`: the maps a row's
/// [`PendingFilesCheck::verify`] records modes on.
#[must_use]
pub fn files_maps<'a>(
    base: &'a FilesMap,
    overlays: Option<&'a HashMap<String, SideEffectsOverlay>>,
) -> Vec<&'a FilesMap> {
    std::iter::once(base)
        .chain(
            overlays
                .into_iter()
                .flat_map(HashMap::values)
                .map(|overlay| &*overlay.files),
        )
        .collect()
}

/// An overlay's entry under `filename` can be a build output at another
/// store path, so an entry takes the mode only when its path matches.
fn record_mode(maps: &[&FilesMap], filename: &str, path: &Path, mode: pnpm_fs::FileMode) {
    for files in maps {
        if let Some(file) = files.get(filename)
            && file.path == path
        {
            file.record_mode(mode);
        }
    }
}

/// From how many files a row's check runs them in parallel.
const PARALLEL_FILES_CHECK_MIN: usize = 32;
