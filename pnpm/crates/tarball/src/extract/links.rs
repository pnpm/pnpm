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
use copies::LinkCopies;
use pnpm_relative_path::has_windows_drive_prefix;
use pnpm_store_dir::CafsFileInfo;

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
    /// A hard link's target, the name of an earlier member of the archive,
    /// as [`member_name`] spells it.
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
    /// The path each member is stored under, by its [`member_name`], for
    /// the hard links that name it.
    members: HashMap<String, String>,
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
        Self { links, members: HashMap::new(), max_payload, ignore_file_pattern }
    }

    /// Forget the link at `path`, which a later regular file replaces.
    pub(crate) fn replace_with_file(&mut self, path: &str) {
        if let Some(links) = &mut self.links {
            links.remove(path);
        }
    }

    /// [`Self::replace_with_file`] for the regular file `entry`, stored at
    /// `path`, which a later hard link may name.
    pub(crate) fn record_tar_file<Source: Read>(
        &mut self,
        entry: &tar::Entry<'_, Source>,
        path: &str,
    ) -> Result<(), TarballError> {
        if self.links.is_none() {
            return Ok(());
        }
        self.replace_with_file(path);
        self.record_member(entry, path)
    }

    fn record_member<Source: Read>(
        &mut self,
        entry: &tar::Entry<'_, Source>,
        path: &str,
    ) -> Result<(), TarballError> {
        let name = entry.path().map_err(TarballError::ReadTarballEntries)?;
        if let Some(name) = member_name(&name.to_string_lossy()) {
            self.members.insert(name, path.to_string());
        }
        Ok(())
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
        self.record_member(entry, &path)?;
        self.links
            .as_mut()
            .expect("checked above")
            .insert(path, target);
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
            .take(MAX_LINK_TARGET_BYTES as u64 + 1)
            .read_to_end(&mut target)?;
        links.insert(path, symbolic_target(&String::from_utf8_lossy(&target)));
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
    /// may take a number of steps proportional to the archive's entries.
    pub(crate) fn copy_into(
        self,
        cas_paths: &mut pnpm_fs::CasPaths,
        files: &mut HashMap<String, CafsFileInfo>,
    ) -> Result<(), TarballError> {
        let Some(links) = self.links.filter(|links| !links.is_empty()) else { return Ok(()) };
        let links = links
            .into_iter()
            .map(|(path, target)| (path, stored_target(target, &self.members)))
            .collect();
        let rows = LinkCopies::new(&links, files, self.max_payload).collect()?;
        for (copy, source) in rows {
            if self.ignore_file_pattern.is_some_and(|filter| filter(&copy)) {
                continue;
            }
            let (file, info) = (cas_paths[&source].clone(), files[&source].clone());
            cas_paths.insert(copy.clone(), file);
            files.insert(copy, info);
        }
        Ok(())
    }
}

/// The target of a hard link named `target`, an earlier member of the
/// archive. An absolute target is outside it.
fn hard_target(target: &str) -> LinkTarget {
    let name = (!target.starts_with('/') && target.len() <= MAX_LINK_TARGET_BYTES)
        .then(|| member_name(target))
        .flatten();
    name.map_or(LinkTarget::Outside, LinkTarget::Hard)
}

/// The name of an archive member as hard links name it: its segments
/// without empty and `.` ones. `None` for a name with a `..` segment.
fn member_name(raw: &str) -> Option<String> {
    let segments: Vec<&str> = raw
        .split('/')
        .filter(|segment| !matches!(*segment, "" | "."))
        .collect();
    (!segments.contains(&"..") && !segments.is_empty()).then(|| segments.join("/"))
}

/// `target` with a hard link's member name replaced by the path that
/// member is stored at.
fn stored_target(target: LinkTarget, members: &HashMap<String, String>) -> LinkTarget {
    match target {
        LinkTarget::Hard(name) => members
            .get(&name)
            .cloned()
            .map_or(LinkTarget::Outside, LinkTarget::Hard),
        other => other,
    }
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
