use super::{
    AddFilesFromDirError,
    PendingEntry,
    PendingFileSource,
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

/// Files larger than this stream into CAS via [`StoreDir::write_cas_file_from_reader`]
/// so worker memory stays bounded when a build produces large artifacts.
pub(super) const STREAM_FILE_THRESHOLD: u64 = 4 * 1024 * 1024;

pub(super) fn ingest_pending(
    store_dir: &StoreDir,
    pending: &[PendingEntry],
) -> Result<HashMap<String, CafsFileInfo>, AddFilesFromDirError> {
    if pending.len() < PARALLEL_INGEST_THRESHOLD {
        ingest_serial(store_dir, pending)
    } else {
        ingest_parallel(store_dir, pending)
    }
}

pub(super) fn ingest_serial(
    store_dir: &StoreDir,
    pending: &[PendingEntry],
) -> Result<HashMap<String, CafsFileInfo>, AddFilesFromDirError> {
    let entries = pending
        .iter()
        .map(|entry| ingest_entry(store_dir, entry))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(collect_entries(entries))
}

pub(super) fn ingest_parallel(
    store_dir: &StoreDir,
    pending: &[PendingEntry],
) -> Result<HashMap<String, CafsFileInfo>, AddFilesFromDirError> {
    let entries = pending
        .par_iter()
        .map(|entry| ingest_entry(store_dir, entry))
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
    entry: &PendingEntry,
) -> Result<Option<(String, CafsFileInfo)>, AddFilesFromDirError> {
    match &entry.kind {
        PendingKind::Symlink { target } => {
            let written = store_dir
                .write_cas_file(target.as_bytes(), false)
                .map_err(AddFilesFromDirError::WriteCas)?;
            Ok(Some((entry.relative_subpath.clone(), written.index_entry(SYMLINK_MODE, None))))
        }
        PendingKind::File { read_path, source } => {
            ingest_file(store_dir, read_path, source, entry.relative_subpath.clone())
        }
    }
}

fn ingest_file(
    store_dir: &StoreDir,
    read_path: &Path,
    source: &PendingFileSource,
    relative_subpath: String,
) -> Result<Option<(String, CafsFileInfo)>, AddFilesFromDirError> {
    let Some((mut file, mode, len)) = open_file_and_metadata(read_path, source)? else {
        return Ok(None);
    };
    let written = if len > STREAM_FILE_THRESHOLD {
        store_dir
            .write_cas_file_from_reader(&mut file, is_executable(mode), None)
            .map_err(|err| map_stream_cas_error(err, read_path))?
    } else {
        let buffer = read_buffered_file(&mut file, read_path, len)?;
        store_dir
            .write_cas_file(&buffer, is_executable(mode))
            .map_err(AddFilesFromDirError::WriteCas)?
    };
    Ok(Some((relative_subpath, written.index_entry(mode.mode(), None))))
}

fn open_file_and_metadata(
    read_path: &Path,
    source: &PendingFileSource,
) -> Result<Option<(fs::File, FileMode, u64)>, AddFilesFromDirError> {
    match source {
        PendingFileSource::RegularFile => {
            let file = open_for_read(read_path)?;
            let meta = file
                .metadata()
                .map_err(|source| AddFilesFromDirError::Stat {
                    path: read_path.to_path_buf(),
                    source,
                })?;
            metadata_if_regular(read_path, &meta)
                .map(|details| details.map(|(mode, len)| (file, mode, len)))
        }
        PendingFileSource::Unchecked => {
            let meta = fs::metadata(read_path)
                .map_err(|source| AddFilesFromDirError::Stat {
                    path: read_path.to_path_buf(),
                    source,
                })?;
            let Some((mode, len)) = metadata_if_regular(read_path, &meta)? else {
                return Ok(None);
            };
            Ok(Some((open_for_read(read_path)?, mode, len)))
        }
        PendingFileSource::Resolved(meta) => {
            let Some((mode, len)) = metadata_if_regular(read_path, meta)? else {
                return Ok(None);
            };
            Ok(Some((open_for_read(read_path)?, mode, len)))
        }
    }
}

fn metadata_if_regular(
    read_path: &Path,
    meta: &fs::Metadata,
) -> Result<Option<(FileMode, u64)>, AddFilesFromDirError> {
    if !meta.is_file() {
        return Ok(None);
    }
    Ok(Some((ingested_file_mode(meta, read_path)?, meta.len())))
}

fn open_for_read(path: &Path) -> Result<fs::File, AddFilesFromDirError> {
    fs::File::open(path)
        .map_err(|source| AddFilesFromDirError::ReadFile { path: path.to_path_buf(), source })
}

#[expect(
    clippy::verbose_file_reads,
    reason = "file is already opened to fstat its handle and stream oversized artifacts without re-opening"
)]
fn read_buffered_file(
    file: &mut fs::File,
    read_path: &Path,
    expected_len: u64,
) -> Result<Vec<u8>, AddFilesFromDirError> {
    let capacity = usize::try_from(expected_len).unwrap_or(0).saturating_add(1);
    let mut buffer = Vec::new();
    let _ = buffer.try_reserve_exact(capacity);
    file.read_to_end(&mut buffer)
        .map_err(|source| AddFilesFromDirError::ReadFile {
            path: read_path.to_path_buf(),
            source,
        })?;
    Ok(buffer)
}

fn map_stream_cas_error(error: WriteCasFileFromReaderError, path: &Path) -> AddFilesFromDirError {
    match error {
        WriteCasFileFromReaderError::Read(source) => {
            AddFilesFromDirError::ReadFile { path: path.to_path_buf(), source }
        }
        WriteCasFileFromReaderError::Write(error) => AddFilesFromDirError::WriteCas(error),
    }
}

/// The permission bits to record for the file at `read_path`.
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
    read_path: &Path,
) -> Result<FileMode, AddFilesFromDirError> {
    #[cfg(not(target_os = "wasi"))]
    return {
        let _ = read_path;
        Ok(file_mode_of(meta))
    };
    #[cfg(target_os = "wasi")]
    {
        let _ = meta;
        let permissions = pnpm_fs::copy_permissions(read_path)
            .map_err(|source| AddFilesFromDirError::Stat {
                path: read_path.to_path_buf(),
                source,
            })?;
        Ok(FileMode::from_mode(permissions.mode() & 0o777))
    }
}
