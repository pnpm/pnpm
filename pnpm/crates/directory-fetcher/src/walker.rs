//! Walk a local package directory and produce the relative-path →
//! absolute-source-path map (`files_map`).
//!
//! Two modes:
//!
//! - [`walk_all_files_with_extra_roots`]: recursive walk, exclude `node_modules`, drop
//!   broken symlinks, optionally resolve symlinks via a real-path stat.
//! - [`walk_package_files_with_extra_roots`]: delegate to
//!   [`pnpm_fs_packlist::select_package_files`] for the npm-packlist
//!   filtered set.

use crate::error::DirectoryFetcherError;
use pnpm_package_manifest::safe_read_project_manifest_from_dir;
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    fs::{
        self,
        Metadata,
    },
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// Output of [`walk_all_files_with_extra_roots`] /
/// [`walk_package_files_with_extra_roots`]: the
/// relative-path → absolute-source-path map a downstream CAS-write
/// pass reads from. Forward-slash separators on every host (matches
/// the rest of pacquet's CAS plumbing).
pub(crate) type FilesMap = HashMap<String, PathBuf>;

/// What [`walk_all_files_with_extra_roots`] lists for a symlink it meets.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Symlinks {
    /// The link's real path, and the contents of a linked directory.
    Resolve,
    /// The link's own path, and the contents of a linked directory. A
    /// confined walk lists the real path instead, so the source it
    /// approved is the one read.
    Keep,
    /// The link's own path, as one entry even when it links a directory,
    /// for a caller that recreates the link.
    Preserve,
}

#[derive(Clone, Copy)]
struct ConfinedRoots<'a> {
    primary: &'a Path,
    extra: &'a [PathBuf],
}

impl ConfinedRoots<'_> {
    fn contains(&self, path: &Path) -> bool {
        path.starts_with(self.primary)
            || self.extra
                .iter()
                .any(|root| path.starts_with(root))
    }
}

/// Recursive walk of `dir`, skipping `node_modules` at any depth and
/// dropping entries whose `stat` (or `realpath` under [`Symlinks::Resolve`])
/// fails with `ENOENT`.
pub(crate) fn walk_all_files_with_extra_roots(
    dir: &Path,
    symlinks: Symlinks,
    allow_path_escape: bool,
    extra_symlink_roots: &[&Path],
) -> Result<FilesMap, DirectoryFetcherError> {
    let mut out = FilesMap::new();
    let mut ancestors = HashSet::new();
    let primary_root = if allow_path_escape { None } else { Some(canonicalize_path(dir)?) };
    let extra = pnpm_fs::CanonicalTargetRoots::canonicalize_paths(extra_symlink_roots);
    let confined = primary_root
        .as_deref()
        .map(|primary| ConfinedRoots { primary, extra: &extra });
    // Descending the resolved root rather than `dir` keeps the tree
    // being read the one the containment check approved: retargeting a
    // linked `dir` mid-walk would otherwise feed entries that are
    // ordinary files, and so never checked against the root at all.
    let root = primary_root.as_deref().unwrap_or(dir);
    walk_all_inner(root, "", symlinks, confined, &mut ancestors, &mut out)?;
    Ok(out)
}

/// [`walk_all_files_with_extra_roots`] of `dir`, a directory inside `root`, confining links to
/// `root`.
pub(crate) fn walk_all_files_within(
    dir: &Path,
    root: &Path,
    symlinks: Symlinks,
) -> Result<FilesMap, DirectoryFetcherError> {
    let confined_root = canonicalize_path(root)?;
    let start = canonicalize_path(dir)?;
    if !start.starts_with(&confined_root) {
        return Err(DirectoryFetcherError::PathOutsideDirectory {
            path: dir.to_path_buf(),
            directory: confined_root,
        });
    }
    let mut out = FilesMap::new();
    let mut ancestors = HashSet::new();
    let confined = Some(ConfinedRoots { primary: &confined_root, extra: &[] });
    walk_all_inner(&start, "", symlinks, confined, &mut ancestors, &mut out)?;
    Ok(out)
}

fn is_linked_entry(metadata: &Metadata) -> bool {
    pnpm_fs::is_symlink_metadata(metadata)
}

fn walk_all_inner(
    dir: &Path,
    rel_prefix: &str,
    symlinks: Symlinks,
    confined_root: Option<ConfinedRoots<'_>>,
    ancestors: &mut HashSet<PathBuf>,
    out: &mut FilesMap,
) -> Result<(), DirectoryFetcherError> {
    // Symlink-cycle guard: a link to an ancestor (`foo -> .`) would
    // otherwise recurse until the path grows past OS limits. Only the
    // directories on the current recursion path count, so a sibling link
    // to a directory walked earlier still lists its contents under its
    // own path. Keyed off `fs::canonicalize` so a link and its target
    // share one entry; when canonicalisation fails (permission denied,
    // for example) the raw path still catches identity loops.
    let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if ancestors.contains(&canonical) {
        tracing::warn!(
            target: "pnpm::directory_fetcher",
            dir = %dir.display(),
            "symlink cycle: directory links to one of its ancestors; skipping",
        );
        return Ok(());
    }
    ancestors.insert(canonical.clone());
    let walked = walk_dir_entries(dir, rel_prefix, symlinks, confined_root, ancestors, out);
    ancestors.remove(&canonical);
    walked
}

fn walk_dir_entries(
    dir: &Path,
    rel_prefix: &str,
    symlinks: Symlinks,
    confined_root: Option<ConfinedRoots<'_>>,
    ancestors: &mut HashSet<PathBuf>,
    out: &mut FilesMap,
) -> Result<(), DirectoryFetcherError> {
    let entries = fs::read_dir(dir)
        .map_err(|source| DirectoryFetcherError::Io { dir: dir.display().to_string(), source })?;
    for entry in entries {
        let entry = entry.map_err(|source| DirectoryFetcherError::Io {
            dir: dir.display().to_string(),
            source,
        })?;
        let Some(rel) = walked_relative_path(&entry, rel_prefix) else {
            continue;
        };
        let Some(resolved) = resolve_entry(&entry.path(), symlinks, confined_root)? else {
            continue;
        };
        if resolved.metadata.is_dir() {
            walk_all_inner(&resolved.path, &rel, symlinks, confined_root, ancestors, out)?;
        } else {
            out.insert(rel, resolved.path);
        }
    }
    Ok(())
}

/// The forward-slash path an entry gets in the files map, or `None` for one
/// the walk passes over.
///
/// A non-UTF-8 name cannot round-trip through that map, and `node_modules` is
/// never part of a fetched directory.
fn walked_relative_path(entry: &fs::DirEntry, rel_prefix: &str) -> Option<String> {
    let file_name = entry.file_name();
    let file_name = file_name.to_str()?;
    if file_name == "node_modules"
        || (rel_prefix.is_empty() && pnpm_fs_packlist::is_lockfile_staging_file(file_name))
    {
        return None;
    }
    if rel_prefix.is_empty() {
        return Some(file_name.to_string());
    }
    Some(format!("{rel_prefix}/{file_name}"))
}

struct ResolvedEntry {
    /// The path to use as the source for hardlinking / CAS-write.
    /// Under [`Symlinks::Resolve`], this is the realpath; otherwise it's
    /// the lstat'd path the caller handed in.
    path: PathBuf,
    metadata: Metadata,
}

/// Stat a single entry.
fn resolve_entry(
    path: &Path,
    symlinks: Symlinks,
    confined_root: Option<ConfinedRoots<'_>>,
) -> Result<Option<ResolvedEntry>, DirectoryFetcherError> {
    if let Some(root) = confined_root {
        return resolve_confined_entry(path, root, symlinks);
    }
    match symlinks {
        Symlinks::Resolve => return resolve_followed_entry(path),
        Symlinks::Preserve => return lstat_entry(path),
        Symlinks::Keep => {}
    }
    // Use `fs::metadata` (Rust's `stat`, not `lstat`): it follows symlinks
    // for the *type* decision but reports a broken symlink's ENOENT, which
    // the caller treats as "skip".
    match fs::metadata(path) {
        Ok(metadata) => Ok(Some(ResolvedEntry { path: path.to_path_buf(), metadata })),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(skip_broken_symlink(path)),
        Err(source) => Err(DirectoryFetcherError::Io { dir: path.display().to_string(), source }),
    }
}

/// Resolve an entry that must stay inside `root`. A link pointing out of the
/// directory is an error, not a skip.
fn resolve_confined_entry(
    path: &Path,
    confined: ConfinedRoots<'_>,
    symlinks: Symlinks,
) -> Result<Option<ResolvedEntry>, DirectoryFetcherError> {
    let root = confined.primary;
    let Some(lstat) = stat_or_skip(path, |path| fs::symlink_metadata(path))? else {
        return Ok(None);
    };
    if !is_linked_entry(&lstat) {
        return Ok(Some(ResolvedEntry { path: path.to_path_buf(), metadata: lstat }));
    }
    let Some(real) = stat_or_skip(path, |path| fs::canonicalize(path))? else {
        return Ok(None);
    };
    if !confined.contains(&real) {
        return Err(DirectoryFetcherError::PathOutsideDirectory {
            path: path.to_path_buf(),
            directory: root.to_path_buf(),
        });
    }
    if symlinks == Symlinks::Preserve {
        let roots = pnpm_fs::CanonicalTargetRoots { primary: Some(root), extra: confined.extra };
        let admitted = pnpm_fs::admit_internal_symlink_with_roots(root, path, roots)
            .map_err(|source| DirectoryFetcherError::Io {
                dir: path.display().to_string(),
                source,
            })?;
        if admitted.is_err() {
            return Err(DirectoryFetcherError::PathOutsideDirectory {
                path: path.to_path_buf(),
                directory: root.to_path_buf(),
            });
        }
        return Ok(Some(ResolvedEntry { path: path.to_path_buf(), metadata: lstat }));
    }
    let Some(metadata) = stat_or_skip(&real, |path| fs::metadata(path))? else {
        return Ok(None);
    };
    Ok(Some(ResolvedEntry { path: real, metadata }))
}

/// An entry as it is, without following a link.
fn lstat_entry(path: &Path) -> Result<Option<ResolvedEntry>, DirectoryFetcherError> {
    let metadata = stat_or_skip(path, |path| fs::symlink_metadata(path))?;
    Ok(metadata.map(|metadata| ResolvedEntry { path: path.to_path_buf(), metadata }))
}

/// Resolve an entry through its link target, skipping a broken symlink.
fn resolve_followed_entry(path: &Path) -> Result<Option<ResolvedEntry>, DirectoryFetcherError> {
    let Some(lstat) = stat_or_skip(path, |path| fs::symlink_metadata(path))? else {
        return Ok(None);
    };
    if !is_linked_entry(&lstat) {
        return Ok(Some(ResolvedEntry { path: path.to_path_buf(), metadata: lstat }));
    }
    let real = match fs::canonicalize(path) {
        Ok(real) => real,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(skip_broken_symlink(path)),
        Err(source) => {
            return Err(DirectoryFetcherError::Io { dir: path.display().to_string(), source });
        }
    };
    match fs::metadata(&real) {
        Ok(metadata) => Ok(Some(ResolvedEntry { path: real, metadata })),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(skip_broken_symlink(path)),
        Err(source) => Err(DirectoryFetcherError::Io { dir: real.display().to_string(), source }),
    }
}

/// Run one stat-like call, reading a vanished path as "skip this entry".
fn stat_or_skip<Stat, Value>(
    path: &Path,
    stat: Stat,
) -> Result<Option<Value>, DirectoryFetcherError>
where
    Stat: FnOnce(&Path) -> io::Result<Value>,
{
    match stat(path) {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(DirectoryFetcherError::Io { dir: path.display().to_string(), source }),
    }
}

/// Note a symlink whose target is gone, which the walk passes over.
fn skip_broken_symlink<Entry>(path: &Path) -> Option<Entry> {
    tracing::debug!(
        target: "pnpm::directory_fetcher",
        broken_symlink = %path.display(),
        "skipping broken symlink",
    );
    None
}

pub(crate) fn resolve_paths_in_directory(
    directory: &Path,
    files_map: &mut FilesMap,
    symlinks: Symlinks,
    extra_symlink_roots: &[&Path],
) -> Result<(), DirectoryFetcherError> {
    let root = canonicalize_path(directory)?;
    let extra = pnpm_fs::CanonicalTargetRoots::canonicalize_paths(extra_symlink_roots);
    let roots = pnpm_fs::CanonicalTargetRoots { primary: Some(&root), extra: &extra };
    let mut resolved_map = FilesMap::with_capacity(files_map.len());
    for (rel, original) in files_map.drain() {
        if let Some(resolved) = resolve_entry_in_directory(&root, original, symlinks, roots)? {
            resolved_map.insert(rel, resolved);
        }
    }
    *files_map = resolved_map;
    Ok(())
}

fn resolve_entry_in_directory(
    root: &Path,
    original: PathBuf,
    symlinks: Symlinks,
    roots: pnpm_fs::CanonicalTargetRoots<'_>,
) -> Result<Option<PathBuf>, DirectoryFetcherError> {
    if symlinks == Symlinks::Preserve && pnpm_fs::is_symlink(&original) {
        let admitted = pnpm_fs::admit_internal_symlink_with_roots(root, &original, roots)
            .map_err(|source| DirectoryFetcherError::Io {
                dir: original.display().to_string(),
                source,
            })?;
        return match admitted {
            Ok(_) => Ok(Some(original)),
            Err(_) => Err(DirectoryFetcherError::PathOutsideDirectory {
                path: original,
                directory: root.to_path_buf(),
            }),
        };
    }
    let Some(resolved) = stat_or_skip(&original, |path| fs::canonicalize(path))? else {
        return Ok(None);
    };
    if !resolved.starts_with(root) {
        return Err(DirectoryFetcherError::PathOutsideDirectory {
            path: original,
            directory: root.to_path_buf(),
        });
    }
    let Some(metadata) = stat_or_skip(&resolved, |path| fs::metadata(path))? else {
        return Ok(None);
    };
    Ok(metadata.is_file().then_some(resolved))
}

fn canonicalize_path(path: &Path) -> Result<PathBuf, DirectoryFetcherError> {
    fs::canonicalize(path)
        .map_err(|source| DirectoryFetcherError::Io { dir: path.display().to_string(), source })
}

/// The entries of the package files of `dir` with `manifest` that
/// `manifest` names in [`pnpm_fs_packlist::required_field_paths`] and
/// `is_selected` rejects.
pub(crate) fn missing_entry_files(
    dir: &Path,
    manifest: &serde_json::Value,
    extra_symlink_roots: &[&Path],
    is_selected: impl Fn(&str) -> bool,
) -> Result<FilesMap, DirectoryFetcherError> {
    let missing = pnpm_fs_packlist::required_field_paths(manifest)
        .into_iter()
        .filter(|relative| !is_selected(relative))
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return Ok(FilesMap::new());
    }
    let mut selected = pnpm_fs_packlist::select_package_files(
        dir,
        manifest,
        pnpm_fs_packlist::PacklistOptions { extra_symlink_roots, ..Default::default() },
    )
    .map_err(DirectoryFetcherError::Packlist)?;
    Ok(missing
        .into_iter()
        .filter_map(|relative| selected.files.remove_entry(&relative))
        .collect())
}

/// Read the manifest for packlist filtering and run
/// [`pnpm_fs_packlist::select_package_files`].
pub(crate) fn walk_package_files_with_extra_roots(
    dir: &Path,
    extra_symlink_roots: &[&Path],
) -> Result<FilesMap, DirectoryFetcherError> {
    // packlist requires *some* manifest; pass the JSON just read from
    // disk. When the manifest is missing the
    // packlist filter still works against an empty object (no `files`
    // field, no `bundleDependencies`), which collapses to "include
    // every walked file except always-excluded cruft".
    let manifest = safe_read_project_manifest_from_dir(dir)
        .map_err(DirectoryFetcherError::ReadManifest)?
        .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
    let selected = pnpm_fs_packlist::select_package_files(
        dir,
        &manifest,
        pnpm_fs_packlist::PacklistOptions { extra_symlink_roots, ..Default::default() },
    )
    .map_err(DirectoryFetcherError::Packlist)?;
    Ok(selected.files.into_iter().collect())
}

#[cfg(test)]
mod tests;
