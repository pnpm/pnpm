use super::PatchCommitError;
use crate::state::State;
use pnpm_crypto_hash::create_short_hash;
use pnpm_fs::{
    is_subdir,
    lexical_normalize,
};
use pnpm_package_manager::PkgFilesForDiff;
use std::{
    fs,
    io,
    path::{
        Component,
        Path,
        PathBuf,
    },
};

pub(super) struct PatchFileWriteContext {
    pub(super) patches_dir: PathBuf,
    pub(super) real_patches_dir: PathBuf,
}

impl PatchFileWriteContext {
    pub(super) fn new(
        lockfile_dir: &Path,
        patches_dir_setting: &str,
    ) -> Result<Self, PatchCommitError> {
        let project_root = lexical_normalize(lockfile_dir);
        let real_project_root =
            dunce::canonicalize(&project_root).unwrap_or_else(|_| project_root.clone());
        let patches_dir = join_setting_path(project_root.clone(), patches_dir_setting);
        if !is_subdir(&project_root, &patches_dir) {
            return Err(PatchCommitError::PatchesDirOutsideProject {
                patches_dir: patches_dir_setting.to_string(),
            });
        }
        let real_patches_dir = dunce::canonicalize(&patches_dir)
            .map_err(|source| PatchCommitError::ReadPatchFileMetadata {
                path: patches_dir.clone(),
                source,
            })?;
        if !is_subdir(&real_project_root, &real_patches_dir) {
            return Err(PatchCommitError::PatchesDirOutsideProject {
                patches_dir: patches_dir_setting.to_string(),
            });
        }
        Ok(Self { patches_dir, real_patches_dir })
    }

    pub(super) fn patch_file_path(&self, patch_file: &str) -> Result<PathBuf, PatchCommitError> {
        let target_path = resolve_patch_path(&self.patches_dir, Path::new(patch_file));
        if target_path == self.patches_dir || !is_subdir(&self.patches_dir, &target_path) {
            return Err(PatchCommitError::PatchFileOutsidePatchesDir {
                patch_file: patch_file.to_string(),
            });
        }

        let parent_dir = target_path.parent().map_or_else(PathBuf::new, Path::to_path_buf);
        let real_parent_dir = dunce::canonicalize(&parent_dir)
            .map_err(|source| PatchCommitError::ReadPatchFileMetadata {
                path: parent_dir.clone(),
                source,
            })?;
        if !is_subdir(&self.real_patches_dir, &real_parent_dir) {
            return Err(PatchCommitError::PatchFileOutsidePatchesDir {
                patch_file: patch_file.to_string(),
            });
        }

        if lstat_if_exists(&target_path)?
            .as_ref()
            .is_some_and(|stats| {
                stats.file_type().is_symlink()
                    && dunce::canonicalize(&target_path)
                        .ok()
                        .is_none_or(|real_target| !is_subdir(&self.real_patches_dir, &real_target))
            })
        {
            return Err(PatchCommitError::PatchFileOutsidePatchesDir {
                patch_file: patch_file.to_string(),
            });
        }

        Ok(target_path)
    }
}

pub(super) fn reject_config_dep_patch_dest(
    workspace_dir: &Path,
    root_project_dir: &Path,
    patch_file_path: &Path,
) -> Result<(), PatchCommitError> {
    let mut config_dirs = vec![workspace_dir.join("node_modules").join(".pnpm-config")];
    if root_project_dir != workspace_dir {
        config_dirs.push(root_project_dir.join("node_modules").join(".pnpm-config"));
    }
    let norm_dest = lexical_normalize(patch_file_path);
    let lexical_inside = config_dirs
        .iter()
        .any(|dir| norm_dest.starts_with(lexical_normalize(dir)));
    let mut forbidden_roots = Vec::new();
    for dir in &config_dirs {
        if let Ok(canon) = fs::canonicalize(dir) {
            forbidden_roots.push(canon);
        }
        collect_config_dep_package_roots(dir, &mut forbidden_roots);
    }
    let canon_inside = patch_file_path
        .parent()
        .map(fs::canonicalize)
        .and_then(Result::ok)
        .is_some_and(|canon| {
            forbidden_roots
                .iter()
                .any(|root| canon.starts_with(root))
        });
    if lexical_inside || canon_inside {
        return Err(PatchCommitError::WritePatch {
            path: patch_file_path.to_path_buf(),
            source: io::Error::new(
                io::ErrorKind::PermissionDenied,
                "cannot write patch inside node_modules/.pnpm-config; use a local patchesDir",
            ),
        });
    }
    Ok(())
}

fn collect_config_dep_package_roots(dir: &Path, roots: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(canon) = fs::canonicalize(&path) {
            roots.push(canon);
        }
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with('@'))
            && path.is_dir()
        {
            collect_scoped_package_roots(&path, roots);
        }
    }
}

fn collect_scoped_package_roots(scope_dir: &Path, roots: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(scope_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if let Ok(canon) = fs::canonicalize(entry.path()) {
            roots.push(canon);
        }
    }
}

pub(super) fn read_regular_file_if_exists(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "patch path is not a regular file",
        ));
    }
    fs::read(path).map(Some)
}

fn join_setting_path(base: PathBuf, setting: &str) -> PathBuf {
    let mut joined = base;
    for component in Path::new(setting).components() {
        match component {
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
            Component::ParentDir => joined.push(".."),
            Component::Normal(part) => joined.push(part),
        }
    }
    lexical_normalize(&joined)
}

fn resolve_patch_path(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() { lexical_normalize(path) } else { lexical_normalize(&base.join(path)) }
}

fn lstat_if_exists(path: &Path) -> Result<Option<fs::Metadata>, PatchCommitError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => {
            Err(PatchCommitError::ReadPatchFileMetadata { path: path.to_path_buf(), source })
        }
    }
}

pub(super) fn clean_source_dir(state: &State, patch_dir: &Path) -> PathBuf {
    let hash = create_short_hash(&patch_dir.to_string_lossy());
    state.config.store_dir
        .tmp()
        .join("patch-commit")
        .join(hash)
}

pub(super) fn cleanup_after_diff(
    clean_dir: &Path,
    filtered: &PkgFilesForDiff,
) -> Result<(), PatchCommitError> {
    remove_dir_if_exists(clean_dir)
        .map_err(|source| PatchCommitError::CleanupTempDir {
            path: clean_dir.to_path_buf(),
            source,
        })?;
    if let PkgFilesForDiff::Temporary(path) = filtered {
        remove_dir_if_exists(path)
            .map_err(|source| PatchCommitError::CleanupTempDir { path: path.clone(), source })?;
    }
    Ok(())
}

pub(super) fn remove_dir_if_exists(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "temporary directory must not be a symbolic link",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// The patches directory setting as a `/`-separated path relative to the
/// project, or `None` when a `..` segment climbs out of the project.
pub(super) fn normalize_patches_dir_name(input: &str) -> Option<String> {
    let mut parts = Vec::new();
    for component in Path::new(input).components() {
        match component {
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    Some(if parts.is_empty() { ".".to_string() } else { parts.join("/") })
}

pub(super) fn path_from_forward_slash(path: &str) -> PathBuf {
    path.split('/').collect()
}
