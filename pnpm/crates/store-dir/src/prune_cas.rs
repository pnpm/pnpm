use crate::{
    CafsFileInfo,
    PackageFilesIndex,
    StoreDir,
    StoreIndex,
    StoreIndexError,
    decode_package_files_index,
    private_install::PRIVATE_INSTALLS_DIR,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_fs::{
    FileMode,
    file_mode::is_executable,
};
use rayon::prelude::*;
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs,
    io::{
        self,
        ErrorKind,
    },
    path::{
        Path,
        PathBuf,
    },
};

#[derive(Debug, Display, Error, Diagnostic)]
pub enum PruneCasError {
    #[display("Failed to read content-addressable store directory at {path:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_STORE_DIR_PRUNE_READ_CAS_DIR))]
    ReadDir {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to inspect content-addressable store file at {path:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_STORE_DIR_PRUNE_INSPECT_CAS_FILE))]
    InspectFile {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to remove unreferenced content-addressable store file at {path:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_STORE_DIR_PRUNE_REMOVE_CAS_FILE))]
    RemoveFile {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to remove the temporary store directory at {path:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_STORE_DIR_PRUNE_REMOVE_TMP))]
    RemoveTmp {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to update the package store index: {_0}")]
    #[diagnostic(code(ERR_PNPM_STORE_DIR_PRUNE_STORE_INDEX))]
    StoreIndex(#[error(source)] StoreIndexError),
}

impl From<StoreIndexError> for PruneCasError {
    fn from(error: StoreIndexError) -> Self {
        Self::StoreIndex(error)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct PruneCasStats {
    pub files: usize,
    pub bytes: u64,
    pub packages: usize,
    pub undecodable_packages: usize,
}

pub(crate) fn prune_cas_with_references(
    store_dir: &StoreDir,
    referenced: &HashSet<PathBuf>,
) -> Result<PruneCasStats, PruneCasError> {
    remove_tmp(store_dir)?;
    remove_unlinked_files(store_dir, referenced)
}

/// Remove the content-addressable files that have no hard links outside
/// the store and are not `referenced`, with the index rows that need them.
pub(crate) fn remove_unlinked_files(
    store_dir: &StoreDir,
    referenced: &HashSet<PathBuf>,
) -> Result<PruneCasStats, PruneCasError> {
    let mut removed_files = RemovedFiles::default();
    let mut stats = PruneCasStats::default();
    let mut shard_error = None;
    for shard in prune_shards(&read_entries(store_dir.files_dir())?, referenced) {
        removed_files.merge(shard.removed_files);
        stats.files += shard.stats.files;
        stats.bytes += shard.stats.bytes;
        shard_error = shard_error.or_else(|| shard.result.err());
    }

    // A later prune cannot tell which rows lost these files, so the index is
    // updated even when a shard failed.
    let index_result = prune_index(store_dir, &removed_files, &mut stats);
    if let Some(error) = shard_error {
        if let Err(index_error) = index_result {
            tracing::debug!(target: "pnpm::store", ?index_error, "failed to update the index after a failed prune");
        }
        return Err(error);
    }
    index_result.map(|()| stats)
}

fn prune_index(
    store_dir: &StoreDir,
    removed_files: &RemovedFiles,
    stats: &mut PruneCasStats,
) -> Result<(), PruneCasError> {
    let mut index = StoreIndex::open_in(store_dir).map_err(PruneCasError::StoreIndex)?;
    let mut rows_to_delete = Vec::new();
    let mut rows_to_rewrite = Vec::new();
    index.for_each_raw(|key, data| {
        // A row another pnpm version wrote in a shape this one can't read
        // stays: without its file list there is no telling whether it
        // references a removed file.
        let mut package = match decode_package_files_index(&data) {
            Ok(package) => package,
            Err(error) => {
                tracing::debug!(target: "pnpm::store", ?key, ?error, "keeping an undecodable package_index row");
                stats.undecodable_packages += 1;
                return Ok(());
            }
        };
        // A row missing any of its own files cannot be imported, and a row
        // of an archive that is not an npm package has no `package.json`.
        if package.files.values().any(|file| removed_files.contains(file)) {
            rows_to_delete.push(key);
        } else if remove_broken_side_effects(&mut package, removed_files) {
            rows_to_rewrite.push((key, package));
        }
        Ok::<_, PruneCasError>(())
    })?;
    stats.packages = rows_to_delete.len();
    index.delete_many(&rows_to_delete).map_err(PruneCasError::StoreIndex)?;
    index.set_many(rows_to_rewrite).map_err(PruneCasError::StoreIndex)?;
    Ok(())
}

/// Removes each cached build that adds a removed file, keeping the
/// package's other builds. Returns whether it removed any.
fn remove_broken_side_effects(
    package: &mut PackageFilesIndex,
    removed_files: &RemovedFiles,
) -> bool {
    let Some(side_effects) = package.side_effects.as_mut() else {
        return false;
    };
    let before = side_effects.len();
    side_effects.retain(|_, diff| {
        !diff.added
            .iter()
            .flat_map(|added| added.values())
            .any(|file| removed_files.contains(file))
    });
    let removed_any = side_effects.len() != before;
    if side_effects.is_empty() {
        package.side_effects = None;
    }
    removed_any
}

/// How many shards are pruned at once.
// Removing 41k files on a 10-core Mac took 2.1 s on 1 thread, 1.3 s on 4
// and 1.4 s on 8, and in a Linux container 0.45 s, 0.12 s and 0.15 s.
const PRUNE_THREADS: usize = 4;

/// Prune every shard, on this thread alone when no pool can be started.
fn prune_shards(shards: &[fs::DirEntry], referenced: &HashSet<PathBuf>) -> Vec<PrunedShard> {
    let prune = |shard| PrunedShard::prune(shard, referenced);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(PRUNE_THREADS)
        .thread_name(|index| format!("pnpm-prune-{index}"))
        .build();
    match pool {
        Ok(pool) => pool.install(|| shards.par_iter().map(prune).collect()),
        Err(error) => {
            tracing::debug!(target: "pnpm::store", ?error, "pruning the store on one thread");
            shards.iter().map(prune).collect()
        }
    }
}

/// What was removed from a shard, including before `result` failed.
struct PrunedShard {
    removed_files: RemovedFiles,
    stats: PruneCasStats,
    result: Result<(), PruneCasError>,
}

impl PrunedShard {
    fn prune(shard: &fs::DirEntry, referenced: &HashSet<PathBuf>) -> Self {
        let mut removed_files = RemovedFiles::default();
        let mut stats = PruneCasStats::default();
        let result = prune_shard(shard, &mut removed_files, &mut stats, referenced);
        Self { removed_files, stats, result }
    }
}

fn prune_shard(
    shard: &fs::DirEntry,
    removed_files: &mut RemovedFiles,
    stats: &mut PruneCasStats,
    referenced: &HashSet<PathBuf>,
) -> Result<(), PruneCasError> {
    let shard_dir = shard.path();
    if !shard
        .file_type()
        .map_err(|error| PruneCasError::ReadDir { path: shard_dir.clone(), error })?
        .is_dir()
    {
        return Ok(());
    }
    let shard_name = shard.file_name();
    for entry in read_entries(&shard_dir)? {
        let path = entry.path();
        if referenced.contains(&path) {
            continue;
        }
        let Some(bytes) = remove_unlinked_file(&path)? else { continue };
        stats.files += 1;
        stats.bytes += bytes;
        removed_files.insert(&shard_name, &entry.file_name());
    }
    Ok(())
}

/// The digests of the removed files, by whether the file was the
/// executable copy: a digest can be stored as both.
#[derive(Default)]
struct RemovedFiles {
    regular: HashSet<String>,
    executable: HashSet<String>,
}

impl RemovedFiles {
    fn insert(&mut self, shard_name: &OsStr, file_name: &OsStr) {
        let shard = shard_name.to_string_lossy();
        let file = file_name.to_string_lossy();
        match file.strip_suffix("-exec") {
            Some(rest) => self.executable.insert(format!("{shard}{rest}")),
            None => self.regular.insert(format!("{shard}{file}")),
        };
    }

    fn merge(&mut self, other: Self) {
        self.regular.extend(other.regular);
        self.executable.extend(other.executable);
    }

    fn contains(&self, file: &CafsFileInfo) -> bool {
        let digests = if is_executable(FileMode::from_mode(file.mode)) {
            &self.executable
        } else {
            &self.regular
        };
        digests.contains(&file.digest)
    }
}

fn remove_unlinked_file(path: &Path) -> Result<Option<u64>, PruneCasError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(PruneCasError::InspectFile { path: path.to_path_buf(), error }),
    };
    if !metadata.is_file() || hard_link_count(path, &metadata)? != 1 {
        return Ok(None);
    }
    match fs::remove_file(path) {
        Ok(()) => Ok(Some(metadata.len())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(PruneCasError::RemoveFile { path: path.to_path_buf(), error }),
    }
}

fn read_entries(path: &Path) -> Result<Vec<fs::DirEntry>, PruneCasError> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(PruneCasError::ReadDir { path: path.to_path_buf(), error }),
    };
    entries
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| PruneCasError::ReadDir { path: path.to_path_buf(), error })
}

/// Remove the store's temporary files: everything under `tmp/` except
/// the private installs a process still holds. A link in place of `tmp/`
/// is unlinked, never followed.
fn remove_tmp(store_dir: &StoreDir) -> Result<(), PruneCasError> {
    let tmp = store_dir.tmp();
    let entries = match tmp_entries(&tmp) {
        Ok(Some(entries)) => entries,
        Ok(None) => return Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(PruneCasError::RemoveTmp { path: tmp, error }),
    };
    for entry in entries {
        let entry = entry.map_err(|error| PruneCasError::RemoveTmp { path: tmp.clone(), error })?;
        let path = entry.path();
        let is_dir = entry
            .file_type()
            .map_err(|error| PruneCasError::RemoveTmp { path: path.clone(), error })?
            .is_dir();
        // Only a real directory can hold private installs; a file or link
        // by that name is litter like any other entry.
        let result = if is_dir && entry.file_name() == PRIVATE_INSTALLS_DIR {
            store_dir
                .remove_orphaned_private_installs()
                .map(|_| ())
        } else {
            pnpm_fs::remove_dirent(&path)
        };
        result.map_err(|error| PruneCasError::RemoveTmp { path, error })?;
    }
    match fs::remove_dir(&tmp) {
        Ok(()) => Ok(()),
        Err(error)
            if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::DirectoryNotEmpty) =>
        {
            Ok(())
        }
        Err(error) => Err(PruneCasError::RemoveTmp { path: tmp, error }),
    }
}

/// The entries of `tmp`, or `None` once a link found in its place has
/// been unlinked: the sweep removes what it finds, so it never follows
/// one.
fn tmp_entries(tmp: &Path) -> io::Result<Option<fs::ReadDir>> {
    if fs::symlink_metadata(tmp)?.file_type().is_symlink() {
        pnpm_fs::remove_dirent(tmp).map(|()| None)
    } else {
        fs::read_dir(tmp).map(Some)
    }
}

#[cfg(unix)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the Windows and WASI twins ask the OS, which can fail"
)]
fn hard_link_count(_path: &Path, metadata: &fs::Metadata) -> Result<u64, PruneCasError> {
    use std::os::unix::fs::MetadataExt as _;
    Ok(metadata.nlink())
}

#[cfg(windows)]
fn hard_link_count(path: &Path, _metadata: &fs::Metadata) -> Result<u64, PruneCasError> {
    pnpm_ffi_fs::file_information(path)
        .map(|info| u64::from(info.hard_links))
        .map_err(|error| PruneCasError::InspectFile { path: path.to_path_buf(), error })
}

#[cfg(not(any(unix, windows, target_os = "wasi")))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the Windows and WASI twins ask the OS, which can fail"
)]
fn hard_link_count(_path: &Path, _metadata: &fs::Metadata) -> Result<u64, PruneCasError> {
    Ok(2)
}

#[cfg(test)]
mod tests;

#[cfg(target_os = "wasi")]
fn hard_link_count(path: &Path, _metadata: &fs::Metadata) -> Result<u64, PruneCasError> {
    pnpm_fs::open_file_without_following(path)
        .and_then(|file| pnpm_fs::file_link_count(&file))
        .map_err(|error| PruneCasError::InspectFile { path: path.to_path_buf(), error })
}
