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
    StoreDir,
    WriteCasFileError,
    normalize_symlink_target,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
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

mod ingest;

/// Result of [`add_files_from_dir()`]. The map's key is the file's
/// path *relative to `pkg_root`*, with forward-slash separators, so the
/// resulting `FilesIndex` round-trips through pnpm without
/// renormalisation.
#[derive(Debug)]
pub struct AddedFiles {
    pub files: HashMap<String, CafsFileInfo>,
    /// Whether the walk followed a symlink it could not record as a
    /// [`crate::SYMLINK_MODE`] entry.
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
/// recorded as a [`crate::SYMLINK_MODE`] entry instead of being followed. Other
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
    let collected = collect_pending_entries(pkg_root, bundled)?;
    let files = ingest::ingest_pending(store_dir, &collected)?;
    Ok(AddedFiles { files, has_unrecorded_symlinks: collected.has_unrecorded_symlinks })
}

pub(super) struct CollectedEntries {
    pub(super) pending: Vec<PendingEntry>,
    pub(super) canonical_root: PathBuf,
    pub(super) root_dir: pnpm_fs::OpenDir,
    pub(super) has_unrecorded_symlinks: bool,
}

pub(super) fn collect_pending_entries(
    pkg_root: &Path,
    bundled: Option<BundledPackageDirs>,
) -> Result<CollectedEntries, AddFilesFromDirError> {
    let canonical_root = dunce::canonicalize(pkg_root)
        .map_err(|source| AddFilesFromDirError::CanonicalizeRoot {
            root: pkg_root.to_path_buf(),
            source,
        })?;
    let root_dir = pnpm_fs::OpenDir::open(&canonical_root)
        .map_err(|source| AddFilesFromDirError::ReadDir { dir: canonical_root.clone(), source })?;
    let mut ctx = WalkCtx {
        pending: Vec::new(),
        has_unrecorded_symlinks: false,
        canonical_root: canonical_root.clone(),
        visited: HashSet::from([canonical_root.clone()]),
        bundled,
    };
    walk(&mut ctx, &canonical_root, "", &canonical_root)?;
    // Sort by relative path so ingestion order and CAS population are
    // deterministic regardless of filesystem `read_dir` order.
    ctx.pending.sort_by(|left, right| left.relative_subpath.cmp(&right.relative_subpath));
    Ok(CollectedEntries {
        pending: ctx.pending,
        canonical_root,
        root_dir,
        has_unrecorded_symlinks: ctx.has_unrecorded_symlinks,
    })
}

pub(super) struct PendingEntry {
    pub(super) relative_subpath: String,
    pub(super) kind: PendingKind,
}

pub(super) enum PendingKind {
    File { relative_to_root: PathBuf },
    Symlink { target: String },
}

struct WalkCtx {
    pending: Vec<PendingEntry>,
    has_unrecorded_symlinks: bool,
    canonical_root: PathBuf,
    visited: HashSet<PathBuf>,
    bundled: Option<BundledPackageDirs>,
}

fn walk(
    ctx: &mut WalkCtx,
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

        match resolve_entry(
            ctx,
            &entry,
            current_real_path,
            (relative_dir, &relative_subpath),
            &name,
        )? {
            EntryAction::Skip => {}
            EntryAction::Directory(real_dir) => {
                walk_subdirectory(ctx, &real_dir, relative_dir, &name, &relative_subpath)?;
            }
            EntryAction::Pending(kind) => {
                ctx.pending.push(PendingEntry { relative_subpath, kind });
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

fn is_included_node_modules_entry(ctx: &WalkCtx, relative_dir: &str, path: &str) -> bool {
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

enum EntryAction {
    Skip,
    Directory(PathBuf),
    Pending(PendingKind),
}

fn resolve_entry(
    ctx: &mut WalkCtx,
    entry: &fs::DirEntry,
    current_real_path: &Path,
    (relative_dir, relative_subpath): (&str, &str),
    name: &str,
) -> Result<EntryAction, AddFilesFromDirError> {
    let absolute = entry.path();
    let file_type = entry
        .file_type()
        .map_err(|source| AddFilesFromDirError::Stat { path: absolute.clone(), source })?;

    if file_type.is_dir() {
        return Ok(EntryAction::Directory(current_real_path.join(entry.file_name())));
    }
    if !file_type.is_symlink() {
        let real_path = current_real_path.join(entry.file_name());
        return Ok(EntryAction::Pending(PendingKind::File {
            relative_to_root: relative_to_canonical_root(&ctx.canonical_root, &real_path),
        }));
    }

    if relative_dir.is_empty() && name == "node_modules" {
        return Ok(EntryAction::Skip);
    }
    if cfg!(any(unix, target_os = "wasi"))
        && let Some(target) = recordable_symlink_target(&absolute, relative_subpath)?
    {
        return Ok(EntryAction::Pending(PendingKind::Symlink { target }));
    }
    resolve_followed_symlink(ctx, &absolute)
}

/// Read and normalize a symlink target when it can be recorded as a
/// [`crate::SYMLINK_MODE`] entry.
pub(crate) fn recordable_symlink_target(
    absolute: &Path,
    relative_subpath: &str,
) -> Result<Option<String>, AddFilesFromDirError> {
    let target = fs::read_link(absolute)
        .map_err(|source| AddFilesFromDirError::ReadLink {
            path: absolute.to_path_buf(),
            source,
        })?;
    Ok(target.to_str().and_then(|target| normalize_symlink_target(relative_subpath, target)))
}

/// Canonicalize an unrecordable symlink, dropping entries that escape
/// `pkg_root`. Storing the path relative to `canonical_root` keeps later
/// parallel ingestion confined to the opened root handle without following
/// any symlink.
fn resolve_followed_symlink(
    ctx: &mut WalkCtx,
    absolute: &Path,
) -> Result<EntryAction, AddFilesFromDirError> {
    ctx.has_unrecorded_symlinks = true;
    let Ok(real) = dunce::canonicalize(absolute) else { return Ok(EntryAction::Skip) };
    if !real.starts_with(&ctx.canonical_root) {
        return Ok(EntryAction::Skip);
    }
    let meta = fs::metadata(&real)
        .map_err(|source| AddFilesFromDirError::Stat { path: real.clone(), source })?;
    if meta.is_dir() {
        return Ok(EntryAction::Directory(real));
    }
    Ok(EntryAction::Pending(PendingKind::File {
        relative_to_root: relative_to_canonical_root(&ctx.canonical_root, &real),
    }))
}

fn relative_to_canonical_root(canonical_root: &Path, real_path: &Path) -> PathBuf {
    real_path
        .strip_prefix(canonical_root)
        .expect("resolved walk path stays beneath canonical package root")
        .to_path_buf()
}

/// Recurse via the resolved directory so a symlinked sub-directory's
/// contents are walked from the canonical path, matching the TOCTOU
/// rationale for file reads. A directory already on the walk's path is a
/// symlink cycle and is skipped.
fn walk_subdirectory(
    ctx: &mut WalkCtx,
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

#[cfg(test)]
mod tests;
