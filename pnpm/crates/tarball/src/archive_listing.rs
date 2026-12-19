//! The files of a downloaded archive, under the paths extraction stores them
//! at, without storing them.

use std::io::{
    Cursor,
    Read,
};

use pnpm_fs::file_mode;
use pnpm_lockfile::BinaryArchive;

use crate::{
    TarLimits,
    TarballError,
    extract::{
        TarBudget,
        clean_archive_entry_path,
        drain_after_archive,
    },
    zip_archive::{
        read_tar_zst,
        xz_decoder,
        zip_entry_path,
    },
};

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
    let entries = match archive {
        // Read each compressed stream to its end, as extraction does, so that
        // a stream extraction rejects is not locked.
        BinaryArchive::Tarball => {
            let mut tar = flate2::read::MultiGzDecoder::new(buffer);
            let files = list_tar_files(&mut tar)?;
            drain_after_archive(&mut tar, TarLimits::default().max_non_payload)?;
            files
        }
        BinaryArchive::TarXz => {
            let mut tar = xz_decoder(buffer);
            let files = list_tar_files(&mut tar)?;
            drain_after_archive(&mut tar, TarLimits::default().max_non_payload)?;
            files
        }
        BinaryArchive::TarZst => read_tar_zst((buffer, url), |tar| {
            let files = list_tar_files(&mut *tar)?;
            drain_after_archive(tar, TarLimits::default().max_non_payload)?;
            Ok(files)
        })?,
        BinaryArchive::Zip => list_zip_files(buffer, url)?,
        BinaryArchive::File | BinaryArchive::Gz => Vec::new(),
    };
    Ok(stored_files(entries))
}

/// One entry of an archive that extraction stores under its path.
struct Entry {
    file: ArchiveFile,
    /// A zip symbolic link, which extraction leaves out or stores as a copy
    /// of its target.
    is_link: bool,
}

/// The files as extraction leaves them: the last entry of a path that an
/// archive repeats wins, and a path whose last entry is a link holds no
/// program.
fn stored_files(mut entries: Vec<Entry>) -> Vec<ArchiveFile> {
    let mut seen = std::collections::HashSet::new();
    entries.reverse();
    entries.retain(|entry| seen.insert(entry.file.path.clone()));
    entries.reverse();
    entries
        .into_iter()
        .filter(|entry| !entry.is_link)
        .map(|entry| entry.file)
        .collect()
}

/// The regular files of a tar stream, read under the limits extraction
/// uses.
fn list_tar_files(reader: impl Read) -> Result<Vec<Entry>, TarballError> {
    let budget = TarBudget::new(TarLimits::default());
    walk_tar_entries(budget.reader(reader), &budget).map_err(|error| budget.explain(error))
}

fn walk_tar_entries(reader: impl Read, budget: &TarBudget) -> Result<Vec<Entry>, TarballError> {
    let mut archive = tar::Archive::new(reader);
    archive.set_max_metadata_size(Some(crate::MAX_TARBALL_METADATA_BYTES));
    archive.set_read_like_node_tar(true);
    let mut files = Vec::new();
    for entry in archive.entries().map_err(TarballError::ReadTarballEntries)? {
        let entry = entry.map_err(TarballError::ReadTarballEntries)?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        budget.announce_file(entry.size())?;
        let mode = entry
            .header()
            .mode()
            .map_err(TarballError::ReadTarballEntries)?;
        let raw_path = entry.path().map_err(TarballError::ReadTarballEntries)?;
        let file = ArchiveFile {
            path: clean_archive_entry_path(&raw_path.to_string_lossy())?,
            executable: file_mode::is_executable(pnpm_fs::FileMode::from_mode(mode)),
        };
        files.push(Entry { file, is_link: false });
    }
    Ok(files)
}

fn list_zip_files(buffer: &[u8], url: &str) -> Result<Vec<Entry>, TarballError> {
    let unreadable = |source| TarballError::ReadZipArchive { url: url.to_string(), source };
    let mut archive = zip::ZipArchive::new(Cursor::new(buffer)).map_err(unreadable)?;
    let mut files = Vec::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(unreadable)?;
        let Some(path) = zip_entry_path(&entry, url, None, None)? else {
            continue;
        };
        let mode = entry.unix_mode().unwrap_or(0o644);
        let executable = file_mode::is_executable(pnpm_fs::FileMode::from_mode(mode));
        let is_link = mode & 0o170_000 == 0o120_000;
        files.push(Entry { file: ArchiveFile { path, executable }, is_link });
    }
    Ok(files)
}

#[cfg(test)]
mod tests;
