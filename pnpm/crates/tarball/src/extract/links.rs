//! The symbolic and hard links of an archive, stored as copies of what they
//! point to.
//!
//! The store holds regular files only, so a link reaches it as another row
//! for the blob of its target. A copy needs no link on disk, so no entry can
//! make pnpm write outside the package.

use super::{
    ArchiveLimit,
    HashMap,
    IgnoreEntryFilter,
    Read,
    TarballError,
    clean_archive_entry_path,
};
use pnpm_relative_path::{
    has_windows_drive_prefix,
    normalize_package_relative_path,
};
use pnpm_store_dir::CafsFileInfo;
use std::collections::BTreeSet;

/// What pnpm does with the symbolic and hard links of an archive.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveLinks {
    /// Leave them out, as npm does with the links of a package.
    #[default]
    Skip,
    /// Store each link to a file or a directory of the archive as a copy of
    /// it. A link that leaves the archive, names nothing in it, or loops is
    /// left out.
    Copy,
}

impl ArchiveLinks {
    /// Whether a walk under this setting keeps a tar entry of `entry_type`.
    pub(crate) fn keeps(self, entry_type: tar::EntryType) -> bool {
        entry_type.is_file()
            || (self == Self::Copy && (entry_type.is_symlink() || entry_type.is_hard_link()))
    }

    /// [`Self::keeps`] for an entry as the tar reader yields it. An `Err`
    /// is kept, so the walk reports a malformed archive rather than
    /// skipping it.
    pub(crate) fn keeps_read<Source: Read>(
        self,
        entry: &std::io::Result<tar::Entry<'_, Source>>,
    ) -> bool {
        entry
            .as_ref()
            .map_or(true, |entry| self.keeps(entry.header().entry_type()))
    }
}

/// The most bytes a zip entry that is a symbolic link may name its target
/// in. `PATH_MAX` is 4096 on Linux.
const MAX_ZIP_LINK_TARGET_BYTES: u64 = 4096;

/// `st_mode` file-type bits of a symbolic link.
const SYMLINK_FILE_TYPE: u32 = 0o120_000;
const FILE_TYPE_MASK: u32 = 0o170_000;

/// The links of one archive walk, each with its target as a path of the
/// archive, or `None` when the target is outside it.
pub(crate) struct LinkEntries {
    links: Option<Vec<(String, Option<String>)>>,
    max_payload: u64,
}

impl LinkEntries {
    /// Entries that record links when `links` is [`ArchiveLinks::Copy`].
    pub(crate) fn new(links: ArchiveLinks, max_payload: u64) -> Self {
        let links = match links {
            ArchiveLinks::Skip => None,
            ArchiveLinks::Copy => Some(Vec::new()),
        };
        Self { links, max_payload }
    }

    /// Record `entry` when it is a link this walk keeps. `false` for any
    /// other entry.
    pub(crate) fn record_tar_entry<Source: Read>(
        &mut self,
        entry: &tar::Entry<'_, Source>,
        ignore_file_pattern: Option<&IgnoreEntryFilter>,
    ) -> Result<bool, TarballError> {
        let entry_type = entry.header().entry_type();
        let Some(links) = &mut self.links else { return Ok(false) };
        if !entry_type.is_symlink() && !entry_type.is_hard_link() {
            return Ok(false);
        }
        let path = {
            let entry_path = entry.path().map_err(TarballError::ReadTarballEntries)?;
            clean_archive_entry_path(&entry_path.to_string_lossy())?
        };
        if ignore_file_pattern.is_some_and(|filter| filter(&path)) {
            return Ok(true);
        }
        let Some(target) = entry.link_name().map_err(TarballError::ReadTarballEntries)? else {
            return Ok(true);
        };
        let target = target.to_string_lossy();
        let target = if entry_type.is_hard_link() {
            clean_archive_entry_path(&target).ok()
        } else {
            symbolic_target(&path, &target)
        };
        links.push((path, target));
        Ok(true)
    }

    /// Record the zip entry at `path` when it is a symbolic link this walk
    /// keeps. `false` for any other entry.
    pub(crate) fn record_zip_entry(
        &mut self,
        entry: &mut impl Read,
        unix_mode: Option<u32>,
        path: String,
    ) -> Result<bool, std::io::Error> {
        let Some(links) = &mut self.links else { return Ok(false) };
        if unix_mode.is_none_or(|mode| mode & FILE_TYPE_MASK != SYMLINK_FILE_TYPE) {
            return Ok(false);
        }
        let mut target = Vec::new();
        entry
            .take(MAX_ZIP_LINK_TARGET_BYTES + 1)
            .read_to_end(&mut target)?;
        let target = (target.len() as u64 <= MAX_ZIP_LINK_TARGET_BYTES)
            .then(|| symbolic_target(&path, &String::from_utf8_lossy(&target)))
            .flatten();
        links.push((path, target));
        Ok(true)
    }

    /// Add a row to `cas_paths` and `files` for every file each link
    /// reaches, under the link's path, as a file system that follows links
    /// would list it.
    ///
    /// A link inside a directory that a link reaches is followed too,
    /// unless it leads back to a directory being listed. The copies may add
    /// at most as many rows as the archive has entries, and the rows may
    /// total at most the archive's payload limit.
    pub(crate) fn copy_into(
        self,
        cas_paths: &mut pnpm_fs::CasPaths,
        files: &mut HashMap<String, CafsFileInfo>,
    ) -> Result<(), TarballError> {
        let Some(links) = self.links.filter(|links| !links.is_empty()) else { return Ok(()) };
        let mut copies = LinkCopies {
            budget: CopyBudget {
                rows_left: files.len() + links.len(),
                payload: files
                    .values()
                    .map(|file| file.size)
                    .sum(),
                max_payload: self.max_payload,
            },
            entries: files
                .keys()
                .chain(links.iter().map(|(path, _)| path))
                .cloned()
                .collect(),
            sources: (cas_paths.clone(), files.clone()),
            links: links.into_iter().collect(),
            listing: Vec::new(),
        };
        let paths: BTreeSet<String> = copies.links.keys().cloned().collect();
        for path in paths {
            copies.copy(path.clone(), &path, (cas_paths, files))?;
        }
        Ok(())
    }
}

/// The most links one path may lead through, as `MAXSYMLINKS` is on Linux.
const MAX_LINK_HOPS: usize = 40;

/// The state of [`LinkEntries::copy_into`].
struct LinkCopies {
    budget: CopyBudget,
    /// Every path of a file or a link in the archive.
    entries: BTreeSet<String>,
    /// The files the walk wrote, which the copies read from.
    sources: (pnpm_fs::CasPaths, HashMap<String, CafsFileInfo>),
    links: HashMap<String, Option<String>>,
    /// The directories being listed, outermost first.
    listing: Vec<String>,
}

impl LinkCopies {
    /// Add the rows the link at `link` gives under `copy`.
    fn copy(
        &mut self,
        copy: String,
        link: &str,
        (cas_paths, files): (&mut pnpm_fs::CasPaths, &mut HashMap<String, CafsFileInfo>),
    ) -> Result<(), TarballError> {
        let Some(target) = self.real_path(link.to_string()) else {
            tracing::debug!(%link, "leaving out a link that leaves the archive, names nothing in it, or loops");
            return Ok(());
        };
        if let Some(info) = self.sources.1.get(&target) {
            self.budget.take(info)?;
            cas_paths.insert(copy.clone(), self.sources.0[&target].clone());
            files.insert(copy, info.clone());
            return Ok(());
        }
        if self.listing.iter().any(|directory| is_within(directory, &target)) {
            return Ok(());
        }
        let prefix = format!("{target}/");
        let inside: Vec<String> = self.entries
            .range(prefix.clone()..)
            .take_while(|entry| entry.starts_with(&prefix))
            .cloned()
            .collect();
        self.listing.push(target);
        for entry in inside {
            let copy = format!("{copy}/{}", &entry[prefix.len()..]);
            if let Some(info) = self.sources.1.get(&entry) {
                self.budget.take(info)?;
                cas_paths.insert(copy.clone(), self.sources.0[&entry].clone());
                files.insert(copy, info.clone());
            } else {
                self.copy(copy, &entry, (cas_paths, files))?;
            }
        }
        self.listing.pop();
        Ok(())
    }

    /// `path` with every link on it followed, or `None` when a link on it
    /// leaves the archive or the links loop.
    fn real_path(&self, mut path: String) -> Option<String> {
        for _ in 0..MAX_LINK_HOPS {
            let Some((end, target)) = self.first_link(&path) else { return Some(path) };
            path = format!("{}{}", target.as_deref()?, &path[end..]);
        }
        None
    }

    /// The end of the shortest leading part of `path` that is a link, with
    /// the link's target.
    fn first_link(&self, path: &str) -> Option<(usize, &Option<String>)> {
        path.match_indices('/')
            .map(|(end, _)| end)
            .chain([path.len()])
            .find_map(|end| Some((end, self.links.get(&path[..end])?)))
    }
}

/// What the copies of an archive's links may still add.
struct CopyBudget {
    rows_left: usize,
    payload: u64,
    max_payload: u64,
}

impl CopyBudget {
    fn take(&mut self, file: &CafsFileInfo) -> Result<(), TarballError> {
        self.rows_left = self.rows_left
            .checked_sub(1)
            .ok_or(TarballError::ArchiveLimit(ArchiveLimit::LinkCopies))?;
        self.payload = self.payload.saturating_add(file.size);
        if self.payload > self.max_payload {
            return Err(TarballError::ArchiveLimit(ArchiveLimit::Payload(self.max_payload)));
        }
        Ok(())
    }
}

/// The archive path a symbolic link at `link_path` names with `target`, or
/// `None` when the target is absolute, climbs out of the archive, or is the
/// archive root.
fn symbolic_target(link_path: &str, target: &str) -> Option<String> {
    if target.starts_with('/') || has_windows_drive_prefix(target) {
        return None;
    }
    let joined = match link_path.rsplit_once('/') {
        Some((directory, _)) => format!("{directory}/{target}"),
        None => target.to_string(),
    };
    normalize_package_relative_path(&joined).filter(|path| !path.is_empty())
}

/// Whether `path` is `directory` or lies inside it.
fn is_within(path: &str, directory: &str) -> bool {
    path.strip_prefix(directory)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

#[cfg(test)]
mod tests;
