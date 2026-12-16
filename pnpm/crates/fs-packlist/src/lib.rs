//! Decide which files inside a package directory end up in a published
//! tarball. Port of [`npm-packlist`](https://github.com/npm/npm-packlist).
//!
//! Both `pnpm pack` (computing a tarball's contents) and the
//! git / directory fetchers (deciding what to import into the CAS) need
//! this, so it lives in its own crate.
//!
//! File selection uses one per-directory ignore rule stack. Manifest `files`
//! rules replace root ignore files; required paths and standard package files
//! are appended at the root. Bundled dependencies use the same selection.
#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

pub use bundled::root_bundle_dep_names;
pub use pnpm_fs::{
    AdmittedSymlink,
    SymlinkTargetKind,
};

use derive_more::{
    Display,
    Error,
};
use ignore_walk::{
    Host,
    PackageRules,
    walk_files,
};
use pnpm_diagnostics::miette::{
    self,
    Diagnostic,
};
use pnpm_package_manifest::safe_read_project_manifest_from_dir;
use serde_json::Value;
use std::{
    collections::{
        BTreeMap,
        HashMap,
        HashSet,
        VecDeque,
        btree_map::Entry,
    },
    ffi::OsStr,
    fs,
    path::{
        Component,
        Path,
        PathBuf,
    },
};

#[cfg(test)]
mod tests;

/// Error type of [`packlist`]. Surfaces the subset of npm-packlist
/// failures the current scope can produce.
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum PacklistError {
    #[display("I/O error while computing packlist for {pkg_dir}: {source}")]
    #[diagnostic(code(ERR_PNPM_FS_PACKLIST_IO))]
    Io {
        pkg_dir: String,
        #[error(source)]
        source: std::io::Error,
    },
    /// Two paths that differ only in bytes that are not valid UTF-8 map to the
    /// same name in the package, as two files or as a file and a directory.
    #[display("{:?} and {:?} both have the name {name:?} in the package", files[0], files[1])]
    #[diagnostic(
        code(ERR_PNPM_FS_PACKLIST_NAME_COLLISION),
        help("Rename one of them to a different name that is valid UTF-8.")
    )]
    NameCollision { name: String, files: Box<[PathBuf; 2]> },
}

/// Version-control directory names that exclude every file under
/// them at any depth. Drops VCS state from a published package
/// regardless of where in the tree it happens to sit, the same as
/// npm-packlist. Exact-segment match: a path with a literal segment
/// named `.git` / `.svn` / `.hg` / `CVS` is filtered, but a regular
/// file like `lib/foo.hg-stub` (basename `foo.hg-stub`, not `.hg`) is
/// not.
const ALWAYS_EXCLUDED_DIR_SEGMENTS: &[&str] = &[".git", ".svn", ".hg", "CVS"];

/// The files and internal symlinks selected from a package directory.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SelectedPackageFiles {
    /// Every selected entry (regular files and admitted internal symlinks),
    /// keyed by its forward-slash package-relative path and mapped to its
    /// source path on disk.
    pub files: BTreeMap<String, PathBuf>,
    /// The subset of `files` that are admitted internal symlinks, keyed by the
    /// same forward-slash package-relative path.
    pub links: BTreeMap<String, AdmittedSymlink>,
}

/// Walk `pkg_dir` and return forward-slash relative paths for every
/// file the published tarball should contain. Paths are relative to
/// `pkg_dir`, with no leading `./`.
pub fn packlist(pkg_dir: &Path, manifest: &Value) -> Result<Vec<String>, PacklistError> {
    packlist_with_options(pkg_dir, manifest, PacklistOptions::default())
}

/// Read the manifest of `pkg_dir` (defaulting to `{}` if absent) and return
/// forward-slash relative paths for every selected file and internal symlink.
pub fn packlist_dir(pkg_dir: &Path) -> Result<Vec<String>, PacklistError> {
    Ok(select_dir_package_files(pkg_dir)?.files.into_keys().collect())
}

/// Read the manifest of `pkg_dir` (defaulting to `{}` if absent) and select the
/// package's files and admitted internal symlinks.
pub fn select_dir_package_files(pkg_dir: &Path) -> Result<SelectedPackageFiles, PacklistError> {
    let manifest = safe_read_project_manifest_from_dir(pkg_dir)
        .map_err(|err| io_error(pkg_dir, std::io::Error::other(err.to_string())))?
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    select_package_files(pkg_dir, &manifest, PacklistOptions::default())
}

#[derive(Debug, Default, Clone, Copy)]
pub struct PacklistOptions<'a> {
    pub workspace_dir: Option<&'a Path>,
    /// Project directory whose `node_modules` holds the bundled dependencies
    /// when `pkg_dir` is its `publishConfig.directory`, inside or outside it.
    pub bundled_dependencies_dir: Option<&'a Path>,
    /// Trusted roots outside `pkg_dir` that a package-local symlink chain
    /// may resolve into (such as the global virtual store during deploy).
    pub extra_symlink_roots: &'a [&'a Path],
}

/// Variant of [`packlist`] that lets callers pass workspace context.
/// Workspace packages without a package-level `.npmignore` and without a
/// manifest `files` allowlist honor ancestor `.npmignore` / `.gitignore`
/// files between the workspace root and the package, matching npm-packlist's
/// `prefix` / `workspaces` behavior. Callers without workspace context keep
/// the safer package-only walk.
///
/// Returns only the files that live at their packed path under `pkg_dir`.
/// A bundled dependency resolved through an isolated `node_modules` layout is
/// packed at a different path than it is read from; [`packlist_with_sources`]
/// returns those too.
pub fn packlist_with_options(
    pkg_dir: &Path,
    manifest: &Value,
    options: PacklistOptions<'_>,
) -> Result<Vec<String>, PacklistError> {
    Ok(packlist_with_sources(pkg_dir, manifest, options)?
        .into_iter()
        .filter(|(file, source)| {
            source.strip_prefix(pkg_dir).is_ok() && relative_forward_slash(pkg_dir, source) == *file
        })
        .map(|(file, _)| file)
        .collect())
}

/// Map each packed path to the file it is read from.
///
/// Bundled dependencies resolve from `pkg_dir` upward, and never above the
/// workspace root when `pkg_dir` is a workspace package, or above
/// [`PacklistOptions::bundled_dependencies_dir`] (default `pkg_dir`) otherwise.
pub fn packlist_with_sources(
    pkg_dir: &Path,
    manifest: &Value,
    options: PacklistOptions<'_>,
) -> Result<BTreeMap<String, PathBuf>, PacklistError> {
    Ok(select_package_files(pkg_dir, manifest, options)?.files)
}

/// Select the package's files and admitted internal symlinks under `pkg_dir`,
/// including any bundled dependencies.
pub fn select_package_files(
    pkg_dir: &Path,
    manifest: &Value,
    options: PacklistOptions<'_>,
) -> Result<SelectedPackageFiles, PacklistError> {
    let workspace_dir =
        options.workspace_dir.filter(|workspace_dir| pkg_dir.starts_with(workspace_dir));
    let extra_symlink_roots =
        pnpm_fs::CanonicalTargetRoots::canonicalize_paths(options.extra_symlink_roots);
    let mut selected = collect_own_files(
        pkg_dir,
        PackageRules { workspace_dir, manifest, include_alternate_manifests: true },
        &extra_symlink_roots,
    )?;
    let boundary = workspace_dir.or(options.bundled_dependencies_dir).unwrap_or(pkg_dir);
    collect_bundled_files(
        pkg_dir,
        options.bundled_dependencies_dir,
        manifest,
        boundary,
        &extra_symlink_roots,
        &mut selected,
    )?;
    Ok(selected)
}

/// Select one package's own files and admitted internal symlinks.
/// [`collect_bundled_files`] adds dependencies.
fn collect_own_files(
    pkg_dir: &Path,
    options: PackageRules<'_>,
    extra_symlink_roots: &[PathBuf],
) -> Result<SelectedPackageFiles, PacklistError> {
    let canonical_pkg_dir = fs::canonicalize(pkg_dir).ok();
    let roots = pnpm_fs::CanonicalTargetRoots {
        primary: canonical_pkg_dir.as_deref(),
        extra: extra_symlink_roots,
    };
    let mut out = SelectedPackageFiles::default();
    let mut collision = None;
    walk_files::<Host>(pkg_dir, options, &mut |path, rel, file_type| {
        if let Some(entry) = classify_entry(pkg_dir, &path, file_type, roots) {
            let new_collision = insert_entry(&mut out, rel.to_owned(), path, entry);
            collision = collision.take().or(new_collision);
        }
    })
    .map_err(|source| io_error(pkg_dir, source))?;
    match collision.or_else(|| find_file_directory_collision(&out.files)) {
        Some(error) => Err(error),
        None => Ok(out),
    }
}

/// Add a selected entry under `rel`. Returns the collision when `rel` already
/// holds another file.
fn insert_entry(
    out: &mut SelectedPackageFiles,
    rel: String,
    path: PathBuf,
    entry: PackableEntry,
) -> Option<PacklistError> {
    match out.files.entry(rel) {
        Entry::Vacant(slot) => {
            if let PackableEntry::Symlink(admitted) = entry {
                out.links.insert(slot.key().clone(), admitted);
            }
            slot.insert(path);
            None
        }
        Entry::Occupied(mut slot) => {
            let name = slot.key().clone();
            if let PackableEntry::Symlink(admitted) = entry {
                out.links.insert(name.clone(), admitted);
            }
            let first = slot.insert(path.clone());
            Some(PacklistError::NameCollision { name, files: Box::new([first, path]) })
        }
    }
}

/// A file whose packed name is also the packed name of a directory holding
/// other selected files. Only a name with a U+FFFD replacement can do this.
fn find_file_directory_collision(files: &BTreeMap<String, PathBuf>) -> Option<PacklistError> {
    files
        .iter()
        .filter(|(name, _)| name.contains('�'))
        .find_map(|(name, path)| {
            name.match_indices('/')
                .find_map(|(end, _)| {
                    let file = files.get(&name[..end])?;
                    let dir = path
                        .ancestors()
                        .nth(name[end..].matches('/').count())?;
                    Some(PacklistError::NameCollision {
                        name: name[..end].to_string(),
                        files: Box::new([file.clone(), dir.to_path_buf()]),
                    })
                })
        })
}

/// Whether `file_name` names a temporary lockfile staged by an atomic write.
#[must_use]
pub fn is_lockfile_staging_file(file_name: &str) -> bool {
    let Some(suffix) = file_name.strip_prefix(".pnpm-lock.yaml.") else { return false };
    let mut parts = suffix.split('.');
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(pid), Some(id), Some("tmp"), None)
            if !pid.is_empty()
                && pid.bytes().all(|byte| byte.is_ascii_digit())
                && !id.is_empty(),
    )
}

/// The `main`, `browser`, and `bin` paths that stay inside the package,
/// normalized to forward-slash relative paths. A non-string value, such as a
/// `browser` replacement map, is skipped. The package files always include
/// them.
#[must_use]
pub fn required_field_paths(manifest: &Value) -> Vec<String> {
    let bin_paths = match manifest.get("bin") {
        Some(Value::String(bin)) => vec![bin.as_str()],
        Some(Value::Object(map)) => map
            .values()
            .filter_map(Value::as_str)
            .collect(),
        _ => Vec::new(),
    };
    ["main", "browser"]
        .into_iter()
        .filter_map(|field| manifest.get(field).and_then(Value::as_str))
        .chain(bin_paths)
        .filter_map(normalize_contained_field_path)
        .collect()
}

/// The [`normalize_contained_field_path`]-ed `pnpm.config` path when it stays
/// inside the package.
fn pnpm_config_path(manifest: &Value) -> Option<String> {
    manifest
        .get("pnpm")
        .and_then(Value::as_object)
        .and_then(|pnpm| pnpm.get("config"))
        .and_then(Value::as_str)
        .and_then(normalize_contained_field_path)
}

fn normalize_contained_field_path(raw: &str) -> Option<String> {
    let normalized = normalize_field_path(raw);
    if !is_contained_field_path(&normalized) {
        return None;
    }
    Some(
        Path::new(&normalized)
            .components()
            .filter_map(|component| match component {
                Component::Normal(segment) => segment.to_str(),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/"),
    )
}

fn relative_forward_slash(root: &Path, full: &Path) -> String {
    let rel = full.strip_prefix(root).unwrap_or(full);
    let mut buf = PathBuf::from(rel)
        .into_os_string()
        .to_string_lossy()
        .into_owned();
    if std::path::MAIN_SEPARATOR != '/' {
        buf = buf.replace(std::path::MAIN_SEPARATOR, "/");
    }
    buf
}

/// Whether a normalized manifest path stays lexically inside the package:
/// non-empty, normal path components only, and no Windows separators.
fn is_contained_field_path(normalized: &str) -> bool {
    !normalized.is_empty()
        && !normalized.contains('\\')
        && Path::new(normalized)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn io_error(pkg_dir: &Path, source: std::io::Error) -> PacklistError {
    PacklistError::Io { pkg_dir: pkg_dir.display().to_string(), source }
}

mod bundled;
mod ignore_walk;
mod symlinks;
use bundled::collect_bundled_files;
use ignore_walk::files_field::normalize_field_path;
use symlinks::{
    PackableEntry,
    classify_entry,
};
