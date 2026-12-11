//! Re-CAFS an already-extracted package directory: walks the tree,
//! writes each file into the content-addressed store, and returns
//! the resulting `path → file metadata` map.
//!
//! Used by the side-effects-cache WRITE path: after a postinstall
//! script modifies the package directory, this function rehashes
//! the directory so [`upload`](crate::upload()) can diff it against
//! the pristine `PackageFilesIndex.files` row and seed the cache.

use crate::{
    CafsFileInfo,
    SYMLINK_MODE,
    StoreDir,
    WriteCasFileError,
    normalize_symlink_target,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
#[cfg(not(target_os = "wasi"))]
use pnpm_fs::file_mode::file_mode_of;
use pnpm_fs::{
    FileMode,
    file_mode::is_executable,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// Result of [`add_files_from_dir()`]. The map's key is the file's
/// path *relative to `pkg_root`*, with forward-slash separators, so the
/// resulting `FilesIndex` round-trips through pnpm without
/// renormalisation.
#[derive(Debug)]
pub struct AddedFiles {
    pub files: HashMap<String, CafsFileInfo>,
    /// Whether the walk followed a symlink it could not record as a
    /// [`SYMLINK_MODE`] entry.
    pub has_unrecorded_symlinks: bool,
}

/// Error type of [`add_files_from_dir()`].
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum AddFilesFromDirError {
    #[display("Failed to canonicalize package root {}: {source}", root.display())]
    CanonicalizeRoot {
        root: PathBuf,
        #[error(source)]
        source: io::Error,
    },
    #[display("Failed to read directory {}: {source}", dir.display())]
    ReadDir {
        dir: PathBuf,
        #[error(source)]
        source: io::Error,
    },
    #[display("Failed to stat {}: {source}", path.display())]
    Stat {
        path: PathBuf,
        #[error(source)]
        source: io::Error,
    },
    #[display("Failed to read symlink {}: {source}", path.display())]
    ReadLink {
        path: PathBuf,
        #[error(source)]
        source: io::Error,
    },
    #[display("Failed to read file {}: {source}", path.display())]
    ReadFile {
        path: PathBuf,
        #[error(source)]
        source: io::Error,
    },
    #[diagnostic(transparent)]
    WriteCas(#[error(source)] WriteCasFileError),
}

/// Walk `pkg_root` and write every regular file into `store_dir`'s
/// CAFS, producing an `AddedFiles { files }` map.
///
/// On Unix a symlink whose target [`normalize_symlink_target`] accepts is
/// recorded as a [`SYMLINK_MODE`] entry instead of being followed. Other
/// symlinks are followed when they stay inside the package.
///
/// Cycle-safe: `WalkCtx.visited` is a *recursion-stack* set;
/// each canonical directory path is inserted when we descend
/// into it and removed when we return. A symlink pointing back
/// at an ancestor of the current branch finds the ancestor's
/// canonical path in `visited` and bails. The same directory can
/// still be visited twice if reached through two distinct paths
/// (e.g. a shared subgraph), because only the path-to-root is
/// guarded.
pub fn add_files_from_dir(
    store_dir: &StoreDir,
    pkg_root: &Path,
) -> Result<AddedFiles, AddFilesFromDirError> {
    add_files_from_dir_with_bundled(store_dir, pkg_root, None)
}

/// [`add_files_from_dir()`], also walking the directories of `bundled`
/// under the top-level `node_modules`.
pub(crate) fn add_files_from_dir_with_bundled(
    store_dir: &StoreDir,
    pkg_root: &Path,
    bundled: Option<BundledPackageDirs>,
) -> Result<AddedFiles, AddFilesFromDirError> {
    let canonical_root = dunce::canonicalize(pkg_root)
        .map_err(|source| AddFilesFromDirError::CanonicalizeRoot {
            root: pkg_root.to_path_buf(),
            source,
        })?;
    let mut ctx = WalkCtx {
        files: HashMap::new(),
        has_unrecorded_symlinks: false,
        canonical_root: canonical_root.clone(),
        visited: HashSet::from([canonical_root.clone()]),
        store_dir,
        bundled,
    };
    walk(&mut ctx, pkg_root, "", &canonical_root)?;
    Ok(AddedFiles { files: ctx.files, has_unrecorded_symlinks: ctx.has_unrecorded_symlinks })
}

struct WalkCtx<'a> {
    files: HashMap<String, CafsFileInfo>,
    has_unrecorded_symlinks: bool,
    canonical_root: PathBuf,
    visited: HashSet<PathBuf>,
    store_dir: &'a StoreDir,
    bundled: Option<BundledPackageDirs>,
}

fn walk(
    ctx: &mut WalkCtx<'_>,
    dir: &Path,
    relative_dir: &str,
    current_real_path: &Path,
) -> Result<(), AddFilesFromDirError> {
    let entries = fs::read_dir(dir)
        .map_err(|source| AddFilesFromDirError::ReadDir { dir: dir.to_path_buf(), source })?;
    for entry in entries {
        let entry = entry.map_err(|source| AddFilesFromDirError::ReadDir {
            dir: dir.to_path_buf(),
            source,
        })?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let relative_subpath = if relative_dir.is_empty() {
            name.to_string()
        } else {
            format!("{relative_dir}/{name}")
        };

        if !is_included_node_modules_entry(ctx, relative_dir, &relative_subpath) {
            continue;
        }

        let Some(target) = resolve_entry(
            ctx,
            &entry,
            current_real_path,
            (relative_dir, &relative_subpath),
            &name,
        )?
        else {
            continue;
        };
        match target {
            EntryTarget::Directory(real_dir) => {
                walk_subdirectory(ctx, &real_dir, relative_dir, &name, &relative_subpath)?;
            }
            EntryTarget::File { read_path, meta } => {
                ingest_file(ctx, &read_path, meta.as_ref(), relative_subpath)?;
            }
        }
    }
    Ok(())
}

/// The directories under a package's top-level `node_modules` that hold its
/// bundled dependencies, with the scope directories and `node_modules` itself
/// that lead to them.
pub(crate) struct BundledPackageDirs(HashSet<String>);

impl BundledPackageDirs {
    /// The bundled packages that `files` (package-relative paths) have files
    /// in, or `None` when there are none.
    pub(crate) fn from_files<'a>(files: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let mut dirs = HashSet::new();
        for file in files
            .into_iter()
            .filter(|file| file.starts_with("node_modules/"))
        {
            let mut dir = Some(bundled_package_dir(file).unwrap_or(file));
            while let Some(path) = dir
                && dirs.insert(path.to_string())
            {
                dir = path.rsplit_once('/').map(|(parent, _)| parent);
            }
        }
        (!dirs.is_empty()).then_some(BundledPackageDirs(dirs))
    }

    fn contains(&self, path: &str) -> bool {
        self.0.contains(bundled_package_dir(path).unwrap_or(path))
    }
}

/// The `node_modules/<name>` or `node_modules/@scope/<name>` prefix of
/// `path`, or `None` when `path` does not reach that deep.
fn bundled_package_dir(path: &str) -> Option<&str> {
    let name = path.strip_prefix("node_modules/")?;
    let segments = if name.starts_with('@') { 2 } else { 1 };
    let end = name
        .match_indices('/')
        .nth(segments - 1)
        .map(|(index, _)| index)
        .unwrap_or(name.len());
    let package_dir = &path[..("node_modules/".len() + end)];
    (package_dir.matches('/').count() == segments).then_some(package_dir)
}

fn is_included_node_modules_entry(ctx: &WalkCtx<'_>, relative_dir: &str, path: &str) -> bool {
    if relative_dir != "node_modules"
        && !relative_dir.starts_with("node_modules/")
        && path != "node_modules"
    {
        return true;
    }
    ctx.bundled
        .as_ref()
        .is_some_and(|bundled| bundled.contains(path))
}

/// What an entry resolves to, or `None` when it points outside the package
/// root and is skipped.
enum EntryTarget {
    Directory(PathBuf),
    /// Path to read the payload from, and the target's metadata when
    /// resolving the entry already stat'ed it.
    ///
    /// For a symlink this is the *resolved* target path. Reading from the
    /// resolved path closes a TOCTOU where the symlink could be retargeted
    /// between the containment check and the read, otherwise letting us
    /// ingest data from outside `pkg_root`.
    File {
        read_path: PathBuf,
        meta: Option<fs::Metadata>,
    },
}

fn resolve_entry(
    ctx: &mut WalkCtx<'_>,
    entry: &fs::DirEntry,
    current_real_path: &Path,
    (relative_dir, relative_subpath): (&str, &str),
    name: &str,
) -> Result<Option<EntryTarget>, AddFilesFromDirError> {
    let absolute = entry.path();
    let file_type = entry
        .file_type()
        .map_err(|source| AddFilesFromDirError::Stat { path: absolute.clone(), source })?;

    if file_type.is_dir() {
        return Ok(Some(EntryTarget::Directory(current_real_path.join(name))));
    }
    if !file_type.is_symlink() {
        return Ok(Some(EntryTarget::File { read_path: absolute, meta: None }));
    }

    if relative_dir.is_empty() && name == "node_modules" {
        return Ok(None);
    }
    if cfg!(any(unix, target_os = "wasi")) && record_symlink(ctx, &absolute, relative_subpath)? {
        return Ok(None);
    }
    ctx.has_unrecorded_symlinks = true;
    let Ok(real) = dunce::canonicalize(&absolute) else { return Ok(None) };
    if !real.starts_with(&ctx.canonical_root) {
        return Ok(None);
    }
    let meta = fs::metadata(&real)
        .map_err(|source| AddFilesFromDirError::Stat { path: real.clone(), source })?;
    if meta.is_dir() {
        return Ok(Some(EntryTarget::Directory(real)));
    }
    Ok(Some(EntryTarget::File { read_path: real, meta: Some(meta) }))
}

/// Record the symlink at `absolute` as a [`SYMLINK_MODE`] entry, reporting
/// whether its target could be recorded.
fn record_symlink(
    ctx: &mut WalkCtx<'_>,
    absolute: &Path,
    relative_subpath: &str,
) -> Result<bool, AddFilesFromDirError> {
    let target = fs::read_link(absolute)
        .map_err(|source| AddFilesFromDirError::ReadLink {
            path: absolute.to_path_buf(),
            source,
        })?;
    let Some(target) =
        target.to_str().and_then(|target| normalize_symlink_target(relative_subpath, target))
    else {
        return Ok(false);
    };
    let written = ctx.store_dir
        .write_cas_file(target.as_bytes(), false)
        .map_err(AddFilesFromDirError::WriteCas)?;
    ctx.files.insert(relative_subpath.to_string(), written.index_entry(SYMLINK_MODE, None));
    Ok(true)
}

/// Recurse via the resolved directory so a symlinked sub-directory's
/// contents are walked from the canonical path, matching the TOCTOU
/// rationale for file reads. A directory already on the walk's path is a
/// symlink cycle and is skipped.
fn walk_subdirectory(
    ctx: &mut WalkCtx<'_>,
    real_dir: &Path,
    relative_dir: &str,
    name: &str,
    relative_subpath: &str,
) -> Result<(), AddFilesFromDirError> {
    if ctx.visited.contains(real_dir)
        || (relative_dir.is_empty() && name == "node_modules" && ctx.bundled.is_none())
    {
        return Ok(());
    }
    ctx.visited.insert(real_dir.to_path_buf());
    walk(ctx, real_dir, relative_subpath, real_dir)?;
    ctx.visited.remove(real_dir);
    Ok(())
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

fn ingest_file(
    ctx: &mut WalkCtx<'_>,
    read_path: &Path,
    meta: Option<&fs::Metadata>,
    relative_subpath: String,
) -> Result<(), AddFilesFromDirError> {
    let stat;
    let meta = if let Some(meta) = meta {
        meta
    } else {
        stat = fs::metadata(read_path)
            .map_err(|source| AddFilesFromDirError::Stat {
                path: read_path.to_path_buf(),
                source,
            })?;
        &stat
    };
    if !meta.is_file() {
        return Ok(());
    }
    let buffer = fs::read(read_path)
        .map_err(|source| AddFilesFromDirError::ReadFile {
            path: read_path.to_path_buf(),
            source,
        })?;
    let mode = ingested_file_mode(meta, read_path)?;
    let written = ctx.store_dir
        .write_cas_file(&buffer, is_executable(mode))
        .map_err(AddFilesFromDirError::WriteCas)?;
    ctx.files.insert(relative_subpath, written.index_entry(mode.mode(), None));
    Ok(())
}

#[cfg(test)]
mod tests;
