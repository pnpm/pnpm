use super::{
    AddFilesFromDirError,
    CollectedEntries,
    PendingEntry,
    PendingKind,
};
use crate::{
    CafsFileInfo,
    SYMLINK_MODE,
    StoreDir,
    WriteCasFileFromReaderError,
};
#[cfg(not(target_os = "wasi"))]
use pnpm_fs::file_mode::file_mode_of;
use pnpm_fs::{
    FileMode,
    OpenDir,
    file_mode::is_executable,
};
use rayon::prelude::*;
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::Path,
};

/// From how many collected entries ingestion fans out across rayon workers.
/// Matches `pnpm-tarball` extraction and [`crate::PendingFilesCheck`] so
/// small packages avoid rayon dispatch overhead.
pub(super) const PARALLEL_INGEST_THRESHOLD: usize = 32;

/// Files larger than this stream into CAS via [`StoreDir::write_cas_file_from_file`]
/// so worker memory stays bounded when a build produces large artifacts.
pub(super) const STREAM_FILE_THRESHOLD: u64 = 4 * 1024 * 1024;

pub(super) fn ingest_pending(
    store_dir: &StoreDir,
    collected: &CollectedEntries,
) -> Result<HashMap<String, CafsFileInfo>, AddFilesFromDirError> {
    if collected.pending.len() < PARALLEL_INGEST_THRESHOLD {
        ingest_serial(store_dir, collected)
    } else {
        ingest_parallel(store_dir, collected)
    }
}

pub(super) fn ingest_serial(
    store_dir: &StoreDir,
    collected: &CollectedEntries,
) -> Result<HashMap<String, CafsFileInfo>, AddFilesFromDirError> {
    let entries = collected.pending
        .iter()
        .map(|entry| ingest_entry(store_dir, collected, entry))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(collect_entries(entries))
}

pub(super) fn ingest_parallel(
    store_dir: &StoreDir,
    collected: &CollectedEntries,
) -> Result<HashMap<String, CafsFileInfo>, AddFilesFromDirError> {
    let entries = collected.pending
        .par_iter()
        .map(|entry| ingest_entry(store_dir, collected, entry))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(collect_entries(entries))
}

fn collect_entries(entries: Vec<Option<(String, CafsFileInfo)>>) -> HashMap<String, CafsFileInfo> {
    let mut files = HashMap::with_capacity(entries.len());
    for entry in entries.into_iter().flatten() {
        files.insert(entry.0, entry.1);
    }
    files
}

fn ingest_entry(
    store_dir: &StoreDir,
    collected: &CollectedEntries,
    entry: &PendingEntry,
) -> Result<Option<(String, CafsFileInfo)>, AddFilesFromDirError> {
    match &entry.kind {
        PendingKind::Symlink { target } => {
            let written = store_dir
                .write_cas_file(target.as_bytes(), false)
                .map_err(AddFilesFromDirError::WriteCas)?;
            Ok(Some((entry.relative_subpath.clone(), written.index_entry(SYMLINK_MODE, None))))
        }
        PendingKind::File { relative_to_root } => ingest_file(
            store_dir,
            (&collected.root_dir, &collected.canonical_root),
            relative_to_root,
            entry.relative_subpath.clone(),
        ),
    }
}

fn ingest_file(
    store_dir: &StoreDir,
    (root_dir, canonical_root): (&OpenDir, &Path),
    relative_to_root: &Path,
    relative_subpath: String,
) -> Result<Option<(String, CafsFileInfo)>, AddFilesFromDirError> {
    let Some(mut file) = root_dir
        .open_descendant_file(relative_to_root)
        .map_err(|source| AddFilesFromDirError::ReadFile {
            path: canonical_root.join(relative_to_root),
            source,
        })?
    else {
        return Ok(None);
    };
    let meta = file
        .metadata()
        .map_err(|source| AddFilesFromDirError::Stat {
            path: canonical_root.join(relative_to_root),
            source,
        })?;
    let mode = ingested_file_mode(&meta, &file, canonical_root, relative_to_root)?;
    let len = meta.len();
    let written = if len > STREAM_FILE_THRESHOLD {
        store_dir
            .write_cas_file_from_file(&mut file, is_executable(mode))
            .map_err(|err| map_stream_cas_error(err, canonical_root, relative_to_root))?
    } else {
        let buffer = read_buffered_file(&mut file, canonical_root, relative_to_root, len)?;
        store_dir
            .write_cas_file(&buffer, is_executable(mode))
            .map_err(AddFilesFromDirError::WriteCas)?
    };
    Ok(Some((relative_subpath, written.index_entry(mode.mode(), None))))
}

#[expect(
    clippy::verbose_file_reads,
    reason = "file is already opened via confined non-blocking open to fstat and stream oversized artifacts without re-opening"
)]
fn read_buffered_file(
    file: &mut fs::File,
    canonical_root: &Path,
    relative_to_root: &Path,
    expected_len: u64,
) -> Result<Vec<u8>, AddFilesFromDirError> {
    let capacity = usize::try_from(expected_len).unwrap_or(0).saturating_add(1);
    let mut buffer = Vec::new();
    let _ = buffer.try_reserve_exact(capacity);
    file.read_to_end(&mut buffer)
        .map_err(|source| AddFilesFromDirError::ReadFile {
            path: canonical_root.join(relative_to_root),
            source,
        })?;
    Ok(buffer)
}

fn map_stream_cas_error(
    error: WriteCasFileFromReaderError,
    canonical_root: &Path,
    relative_to_root: &Path,
) -> AddFilesFromDirError {
    match error {
        WriteCasFileFromReaderError::Read(source) => {
            AddFilesFromDirError::ReadFile { path: canonical_root.join(relative_to_root), source }
        }
        WriteCasFileFromReaderError::Write(error) => AddFilesFromDirError::WriteCas(error),
    }
}

/// The permission bits to record for `relative_to_root` under `canonical_root`.
///
/// WASI reports a file's mode through the host rather than through its
/// metadata, so the two platforms read it from different places.
#[cfg_attr(
    not(target_os = "wasi"),
    expect(
        clippy::unnecessary_wraps,
        reason = "only WASI reads the mode through the host, which can fail"
    )
)]
fn ingested_file_mode(
    meta: &fs::Metadata,
    file: &fs::File,
    canonical_root: &Path,
    relative_to_root: &Path,
) -> Result<FileMode, AddFilesFromDirError> {
    #[cfg(not(target_os = "wasi"))]
    return {
        let _ = (file, canonical_root, relative_to_root);
        Ok(file_mode_of(meta))
    };
    #[cfg(target_os = "wasi")]
    {
        let _ = meta;
        let permissions = pnpm_fs::read_file_permissions(file)
            .map_err(|source| AddFilesFromDirError::Stat {
                path: canonical_root.join(relative_to_root),
                source,
            })?;
        Ok(FileMode::from_mode(permissions.mode() & 0o777))
    }
}
