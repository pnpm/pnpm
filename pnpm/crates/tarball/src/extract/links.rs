//! The symbolic and hard links of an archive, stored as copies of what they
//! point to.
//!
//! The store holds regular files only, so a link reaches it as another row
//! for the blob of its target. A copy needs no link on disk, so no entry can
//! make pnpm write outside the package.

use super::{
    super::{
        IgnoreEntryFilter,
        TarballError,
    },
    ArchiveLimit,
    clean_archive_entry_path,
};
use copies::LinkCopies;
use pnpm_relative_path::has_windows_drive_prefix;
use pnpm_store_dir::CafsFileInfo;
use std::{
    collections::HashMap,
    io::Read,
};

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

/// The most bytes a link may name its target in. `PATH_MAX` is 4096 on
/// Linux.
const MAX_LINK_TARGET_BYTES: usize = 4096;

/// `st_mode` file-type bits of a symbolic link.
const SYMLINK_FILE_TYPE: u32 = 0o120_000;
const FILE_TYPE_MASK: u32 = 0o170_000;

/// Where a link of the archive points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LinkTarget {
    /// A symbolic link's target, relative to the link's directory.
    Symbolic(String),
    /// A hard link's target, the path an earlier member is stored at.
    Hard(String),
    /// A target that cannot be inside the archive.
    Outside,
}

impl LinkTarget {
    pub(crate) fn segment_count(&self) -> usize {
        match self {
            Self::Symbolic(target) | Self::Hard(target) => target.split('/').count(),
            Self::Outside => 0,
        }
    }
}

/// The links of one archive walk by path. A later entry at a path replaces
/// an earlier one, as it does when tar extracts the archive.
pub(crate) struct LinkEntries<'a> {
    links: Option<HashMap<String, LinkTarget>>,
    /// The hard links that name each path. A hard link shares the bytes its
    /// target had when tar met it, so a later entry at that path leaves the
    /// link out.
    hard_links_to: HashMap<String, Vec<String>>,
    max_payload: u64,
    ignore_file_pattern: Option<&'a IgnoreEntryFilter>,
}

impl<'a> LinkEntries<'a> {
    /// Entries that record links when `links` is [`ArchiveLinks::Copy`],
    /// leaving out a link or a copy whose path `ignore_file_pattern`
    /// matches.
    pub(crate) fn new(
        links: ArchiveLinks,
        max_payload: u64,
        ignore_file_pattern: Option<&'a IgnoreEntryFilter>,
    ) -> Self {
        let links = match links {
            ArchiveLinks::Skip => None,
            ArchiveLinks::Copy => Some(HashMap::new()),
        };
        Self { links, hard_links_to: HashMap::new(), max_payload, ignore_file_pattern }
    }

    /// Forget the link at `path`, which a later regular file replaces.
    pub(crate) fn replace_with_file(&mut self, path: &str) {
        let Some(links) = &mut self.links else { return };
        links.remove(path);
        self.detach_hard_links_to(path);
    }

    /// Leave out the hard links to `path`, whose entry a later one replaces.
    fn detach_hard_links_to(&mut self, path: &str) {
        let (Some(links), Some(hard_links)) = (&mut self.links, self.hard_links_to.remove(path))
        else {
            return;
        };
        for hard_link in hard_links {
            if links.get(&hard_link) == Some(&LinkTarget::Hard(path.to_string())) {
                links.insert(hard_link, LinkTarget::Outside);
            }
        }
    }

    /// Record `entry` when it is a link this walk keeps. `false` for any
    /// other entry.
    pub(crate) fn record_tar_entry<Source: Read>(
        &mut self,
        entry: &tar::Entry<'_, Source>,
    ) -> Result<bool, TarballError> {
        let entry_type = entry.header().entry_type();
        if self.links.is_none() || (!entry_type.is_symlink() && !entry_type.is_hard_link()) {
            return Ok(false);
        }
        let path = {
            let entry_path = entry.path().map_err(TarballError::ReadTarballEntries)?;
            clean_archive_entry_path(&entry_path.to_string_lossy())?
        };
        if self.ignore_file_pattern.is_some_and(|filter| filter(&path)) {
            return Ok(true);
        }
        let target = entry
            .link_name()
            .map_err(TarballError::ReadTarballEntries)?
            .map_or(LinkTarget::Outside, |target| {
                let target = target.to_string_lossy();
                if entry_type.is_hard_link() {
                    hard_target(&target)
                } else {
                    symbolic_target(&target)
                }
            });
        self.insert(path, target);
        Ok(true)
    }

    fn insert(&mut self, path: String, target: LinkTarget) {
        self.detach_hard_links_to(&path);
        if let LinkTarget::Hard(target) = &target {
            self.hard_links_to
                .entry(target.clone())
                .or_default()
                .push(path.clone());
        }
        self.links
            .as_mut()
            .expect("only called while links are recorded")
            .insert(path, target);
    }

    /// Whether the zip entry at `path` is a symbolic link. The walk records
    /// it when it keeps links and leaves it out otherwise.
    pub(crate) fn record_zip_entry(
        &mut self,
        entry: &mut impl Read,
        unix_mode: Option<u32>,
        path: String,
    ) -> Result<bool, std::io::Error> {
        if unix_mode.is_none_or(|mode| mode & FILE_TYPE_MASK != SYMLINK_FILE_TYPE) {
            return Ok(false);
        }
        if self.links.is_none() {
            return Ok(true);
        }
        let mut target = Vec::new();
        entry
            .take(MAX_LINK_TARGET_BYTES as u64 + 1)
            .read_to_end(&mut target)?;
        self.insert(path, symbolic_target(&String::from_utf8_lossy(&target)));
        Ok(true)
    }

    /// Add a row to `cas_paths` and `files` for every file each link
    /// reaches, under the link's path, as a file system that follows links
    /// would list it.
    ///
    /// The links of a directory that a link reaches are followed too,
    /// unless they lead back to a directory being listed. The copies may
    /// add at most as many rows as the archive has entries, and the rows
    /// may total at most the archive's payload limit. Following the links
    /// takes steps in proportion to the archive's entries.
    pub(crate) fn copy_into(
        self,
        cas_paths: &mut pnpm_fs::CasPaths,
        files: &mut HashMap<String, CafsFileInfo>,
    ) -> Result<(), TarballError> {
        let Some(links) = self.links.filter(|links| !links.is_empty()) else { return Ok(()) };
        let rows =
            LinkCopies::new(&links, files, self.max_payload).collect(self.ignore_file_pattern)?;
        // A link replaces the file an earlier entry left at its path, even
        // when it reaches nothing.
        for path in links.keys() {
            cas_paths.remove(path);
            files.remove(path);
        }
        for (copy, source) in rows {
            let (file, info) = (cas_paths[&source].clone(), files[&source].clone());
            cas_paths.insert(copy.clone(), file);
            files.insert(copy, info);
        }
        Ok(())
    }
}

/// The target of a hard link named `target`, an earlier member of the
/// archive, cleaned as that member's path was. An absolute target is
/// outside the archive.
fn hard_target(target: &str) -> LinkTarget {
    if target.starts_with('/') || target.len() > MAX_LINK_TARGET_BYTES {
        return LinkTarget::Outside;
    }
    clean_archive_entry_path(target).map_or(LinkTarget::Outside, LinkTarget::Hard)
}

/// The target of a symbolic link that names `target`. An absolute target,
/// one that names a drive, one with a `\` separator, and one longer than
/// `PATH_MAX` cannot be inside the archive.
fn symbolic_target(target: &str) -> LinkTarget {
    let outside = target.is_empty()
        || target.len() > MAX_LINK_TARGET_BYTES
        || target.starts_with('/')
        || target.contains('\\')
        || has_windows_drive_prefix(target);
    if outside { LinkTarget::Outside } else { LinkTarget::Symbolic(target.to_string()) }
}

mod copies;

#[cfg(test)]
mod tests;
