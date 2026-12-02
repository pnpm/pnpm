//! The files of a downloaded archive, under the paths extraction stores them
//! at, without storing them.

use std::io::{
    Cursor,
    Read,
};

use pnpm_fs::file_mode;
use pnpm_lockfile::BinaryArchive;

use crate::{
    BoundedReader,
    TarLimits,
    TarballError,
    extract::clean_archive_entry_path,
    zip_archive::zip_entry_path,
};

/// Ceiling on the memory one xz block may ask the decoder for, as for
/// extraction.
const MAX_XZ_DECODER_KIB: u32 = 256 * 1024;

/// One regular file of an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveFile {
    /// The path the file is stored at in the package: a tar archive's path
    /// loses its top-level directory, a zip archive's path is kept.
    pub path: String,
    /// Whether the archive marks the file executable. A zip archive made on
    /// Windows marks no file.
    pub executable: bool,
}

/// The regular files of `buffer`, an archive of the format `archive`
/// downloaded from `url`. A download that is not an archive has no files.
pub fn list_archive_files(
    buffer: &[u8],
    archive: BinaryArchive,
    url: &str,
) -> Result<Vec<ArchiveFile>, TarballError> {
    let max_decoded = TarLimits::default().max_decoded();
    match archive {
        BinaryArchive::Tarball => {
            let decoder = flate2::read::GzDecoder::new(buffer);
            list_tar_files(BoundedReader::new(decoder, max_decoded))
        }
        BinaryArchive::TarXz => {
            let decoder = lzma_rust2::XzReader::new_mem_limit(buffer, true, MAX_XZ_DECODER_KIB);
            list_tar_files(BoundedReader::new(decoder, max_decoded))
        }
        BinaryArchive::Zip => list_zip_files(buffer, url),
        BinaryArchive::File | BinaryArchive::Gz => Ok(Vec::new()),
    }
    .map(last_of_each_path)
}

/// Extraction stores the last entry of a path that an archive repeats.
fn last_of_each_path(mut files: Vec<ArchiveFile>) -> Vec<ArchiveFile> {
    let mut seen = std::collections::HashSet::new();
    files.reverse();
    files.retain(|file| seen.insert(file.path.clone()));
    files.reverse();
    files
}

fn list_tar_files(reader: impl Read) -> Result<Vec<ArchiveFile>, TarballError> {
    let mut archive = tar::Archive::new(reader);
    archive.set_max_metadata_size(Some(crate::MAX_TARBALL_METADATA_BYTES));
    archive.set_read_like_node_tar(true);
    let entries = archive.entries().map_err(TarballError::ReadTarballEntries)?;
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(TarballError::ReadTarballEntries)?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let mode = entry
            .header()
            .mode()
            .map_err(TarballError::ReadTarballEntries)?;
        let raw_path = entry.path().map_err(TarballError::ReadTarballEntries)?;
        files.push(ArchiveFile {
            path: clean_archive_entry_path(&raw_path.to_string_lossy())?,
            executable: file_mode::is_executable(pnpm_fs::FileMode::from_mode(mode)),
        });
    }
    Ok(files)
}

fn list_zip_files(buffer: &[u8], url: &str) -> Result<Vec<ArchiveFile>, TarballError> {
    let unreadable = |source| TarballError::ReadZipArchive { url: url.to_string(), source };
    let mut archive = zip::ZipArchive::new(Cursor::new(buffer)).map_err(unreadable)?;
    let mut files = Vec::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(unreadable)?;
        let Some(path) = zip_entry_path(&entry, url, None, None)? else {
            continue;
        };
        let mode = entry.unix_mode().unwrap_or(0o644);
        // Extraction stores a link's target as file content.
        if mode & 0o170_000 == 0o120_000 {
            continue;
        }
        let executable = file_mode::is_executable(pnpm_fs::FileMode::from_mode(mode));
        files.push(ArchiveFile { path, executable });
    }
    Ok(files)
}

#[cfg(test)]
mod tests;
