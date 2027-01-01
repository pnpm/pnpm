//! Read a directory tree into an [`InodeMap`].

use super::{
    FileId,
    InodeMap,
    PatchError,
    Value,
};
use pnpm_directory_fetcher::CopyFiles;
use pnpm_fs::{
    SymlinkPlacement,
    SymlinkPlacementContext,
    SymlinkTargets,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    fs,
    hash::{
        DefaultHasher,
        Hash,
        Hasher,
    },
    io,
    path::{
        Path,
        PathBuf,
    },
    time::SystemTime,
};

pub(super) fn load_inode_map(dir: &Path, files: CopyFiles) -> Result<InodeMap, PatchError> {
    let files_map = files
        .fetcher(dir.to_path_buf())
        .list_files()
        .map_err(|error| PatchError::ReadDir { dir: dir.to_path_buf(), error })?;
    let listed = pnpm_fs::selected_paths_and_ancestors(files_map.keys().map(String::as_str));
    let mut inode_map = InodeMap::from([(".".to_string(), Value::Dir)]);
    for (relative_path, path) in &files_map {
        let Some(metadata) = stat_skipping_missing(path, |path| fs::symlink_metadata(path))? else {
            continue;
        };
        let value = if pnpm_fs::is_symlink_metadata(&metadata) {
            link_value(dir, path, &listed)?
        } else {
            value_of(path, &metadata)?
        };
        if let Some(value) = value {
            add_inode_and_ancestors(&mut inode_map, relative_path, value);
        }
    }
    Ok(inode_map)
}

/// Every path in the injected copy at `target_dir`. The map of a copy that does
/// not exist is empty, without even the root's `.`, so a diff against it
/// creates the root.
pub(super) fn load_target_inode_map(target_dir: &Path) -> Result<InodeMap, PatchError> {
    if stat_skipping_missing(target_dir, |path| fs::symlink_metadata(path))?.is_none() {
        return Ok(InodeMap::new());
    }
    load_inode_map(target_dir, CopyFiles::AllFiles)
}

/// What the install writes for the link at `path`, as the importer decides
/// it: the link itself when it points at a listed path, the file it points
/// at when that file is not listed, and nothing for an unlisted directory.
fn link_value(
    dir: &Path,
    path: &Path,
    listed: &HashSet<&str>,
) -> Result<Option<Value>, PatchError> {
    let ctx = SymlinkPlacementContext {
        dest_root: dir,
        selected_paths: listed,
        policy: SymlinkTargets::Imported,
    };
    let decision = pnpm_fs::resolve_symlink_placement(path, path, ctx)
        .map_err(|error| PatchError::Stat { path: path.to_path_buf(), error })?;
    match decision {
        Ok(SymlinkPlacement::Preserve { target_in_package, .. }) => {
            let mut hasher = DefaultHasher::new();
            target_in_package.hash(&mut hasher);
            Ok(Some(Value::Symlink(hasher.finish())))
        }
        Ok(SymlinkPlacement::ImportFile) => {
            match stat_skipping_missing(path, |path| fs::metadata(path))? {
                Some(metadata) if metadata.is_file() => {
                    Ok(Some(Value::File(file_id(path, &metadata)?)))
                }
                _ => Ok(None),
            }
        }
        Ok(SymlinkPlacement::Omit) | Err(_) => Ok(None),
    }
}

/// Expand a relative-path → real-path map into an [`InodeMap`] that
/// also names every ancestor directory.
///
/// An inode that is neither a file nor a directory (a FIFO, a socket,
/// a device) cannot be hardlinked into the injected copy, so it is
/// left out of the map.
pub fn extend_files_map(files_map: &HashMap<String, PathBuf>) -> Result<InodeMap, PatchError> {
    let mut result = InodeMap::from([(".".to_string(), Value::Dir)]);
    for (relative_path, real_path) in files_map {
        let Some(metadata) = stat_skipping_missing(real_path, |path| fs::metadata(path))? else {
            continue;
        };
        if let Some(value) = value_of(real_path, &metadata)? {
            add_inode_and_ancestors(&mut result, relative_path, value);
        }
    }
    Ok(result)
}

/// A file or a directory. Anything else is left out, see
/// [`extend_files_map`].
fn value_of(path: &Path, metadata: &fs::Metadata) -> Result<Option<Value>, PatchError> {
    if metadata.is_file() {
        Ok(Some(Value::File(file_id(path, metadata)?)))
    } else if metadata.is_dir() {
        Ok(Some(Value::Dir))
    } else {
        Ok(None)
    }
}

/// A path the walker listed can be gone by the time it is stat'd, a
/// build script that deletes as it goes, or a symlink that broke.
fn stat_skipping_missing(
    path: &Path,
    stat: fn(&Path) -> io::Result<fs::Metadata>,
) -> Result<Option<fs::Metadata>, PatchError> {
    match stat(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result
            .map(Some)
            .map_err(|error| PatchError::Stat { path: path.to_path_buf(), error }),
    }
}

fn add_inode_and_ancestors(result: &mut InodeMap, relative_path: &str, value: Value) {
    let mut path = relative_path;
    let mut value = value;
    while !path.is_empty() && path != "." && !result.contains_key(path) {
        result.insert(path.to_string(), value);
        path = path.rsplit_once('/').map_or("", |(parent, _)| parent);
        value = Value::Dir;
    }
}

/// Read a file's [`FileId`].
///
/// Windows has no stable way to read the file index from
/// [`fs::Metadata`]. `MetadataExt::file_index` is still unstable, so
/// it comes from a handle instead, the same call libuv makes to fill
/// Node's `Stats.ino`.
#[cfg_attr(
    not(windows),
    expect(
        clippy::unnecessary_wraps,
        reason = "only Windows reads the file index through a call that can fail"
    )
)]
pub(super) fn file_id(path: &Path, metadata: &fs::Metadata) -> Result<FileId, PatchError> {
    let len = metadata.len();
    let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let _ = path;
        Ok(FileId { device: metadata.dev(), inode: metadata.ino(), len, modified })
    }
    #[cfg(windows)]
    {
        let (device, inode) = windows_file_index(path)
            .map_err(|error| PatchError::Stat { path: path.to_path_buf(), error })?;
        Ok(FileId { device, inode, len, modified })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Ok(FileId { device: 0, inode: 0, len, modified })
    }
}

#[cfg(windows)]
fn windows_file_index(path: &Path) -> io::Result<(u64, u64)> {
    let info = pnpm_ffi_fs::file_information(path)?;
    Ok((u64::from(info.volume_serial), info.index))
}
