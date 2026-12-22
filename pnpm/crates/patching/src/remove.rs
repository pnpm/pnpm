use derive_more::{
    Display,
    Error,
};
use indexmap::IndexMap;
use miette::Diagnostic;
use pnpm_fs::{
    is_subdir,
    lexical_normalize,
};
use std::{
    collections::HashSet,
    fs,
    io,
    path::{
        Component,
        Path,
        PathBuf,
    },
};

/// A patch file that cannot be deleted together with its `patchedDependencies` entry.
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum PatchFileRemovalError {
    #[display("The configured patches directory is outside the project: {patches_dir}")]
    #[diagnostic(code(ERR_PNPM_PATCHES_DIR_OUTSIDE_PROJECT))]
    PatchesDirOutsideProject { patches_dir: String },

    #[display("Patch file \"{patch_file}\" is outside the configured patches directory")]
    #[diagnostic(code(ERR_PNPM_PATCH_FILE_OUTSIDE_PATCHES_DIR))]
    PatchFileOutsidePatchesDir { patch_file: String },

    #[display("Patch file \"{patch_file}\" is a directory")]
    #[diagnostic(code(ERR_PNPM_PATCH_FILE_IS_DIRECTORY))]
    PatchFileIsDirectory { patch_file: String },

    #[display("Failed to remove patch file {}: {source}", path.display())]
    #[diagnostic(code(ERR_PNPM_PATCH_REMOVE_UNLINK_PATCH_FILE))]
    RemovePatchFile {
        path: PathBuf,
        #[error(source)]
        source: io::Error,
    },

    #[display("Failed to read patch directory {}: {source}", path.display())]
    #[diagnostic(code(ERR_PNPM_PATCH_REMOVE_READ_PATCH_DIR))]
    ReadPatchDir {
        path: PathBuf,
        #[error(source)]
        source: io::Error,
    },

    #[display("Failed to remove empty patch directory {}: {source}", path.display())]
    #[diagnostic(code(ERR_PNPM_PATCH_REMOVE_REMOVE_PATCH_DIR))]
    RemovePatchDir {
        path: PathBuf,
        #[error(source)]
        source: io::Error,
    },
}

/// The patch files to delete once entries leave `patchedDependencies`.
///
/// A patch file is deleted only inside `patchesDir`, and only when no
/// remaining entry names it.
#[derive(Debug)]
pub struct PatchFileRemoval {
    targets: Vec<PatchRemovalTarget>,
    /// Every way a patch file that stays is named. See [`kept_file_names`].
    remaining: HashSet<PathBuf>,
}

impl PatchFileRemoval {
    /// Check the patch files of the `removed` keys of `patched_dependencies`
    /// without deleting any. Paths are relative to `project_root`.
    pub fn plan(
        project_root: &Path,
        patches_dir_setting: &str,
        patched_dependencies: &IndexMap<String, String>,
        removed: &[String],
    ) -> Result<Self, PatchFileRemovalError> {
        let ctx = PatchRemovalContext::new(project_root, patches_dir_setting)?;
        let targets = removed
            .iter()
            .filter_map(|patch| patched_dependencies.get(patch))
            .map(|patch_file| PatchRemovalTarget::new(patch_file, &ctx))
            .collect::<Result<Vec<_>, _>>()?;
        let remaining = remaining_patch_files(patched_dependencies, removed, &ctx.project_root);
        Ok(Self { targets, remaining })
    }

    /// Keep `patch_files` too. Use it for files that something other than
    /// the `patched_dependencies` given to [`Self::plan`] still names.
    #[must_use]
    pub fn keeping(mut self, patch_files: impl IntoIterator<Item = PathBuf>) -> Self {
        self.remaining.extend(
            patch_files.into_iter().flat_map(|patch_file| kept_file_names(&patch_file)),
        );
        self
    }

    /// Delete the patch files, then the directories that leaves empty.
    pub fn run(&self) -> Result<(), PatchFileRemovalError> {
        unlink_removed_patches(&self.targets, &self.remaining)?;
        remove_empty_patch_dirs(&self.targets)
    }
}

#[derive(Debug)]
struct PatchRemovalContext {
    project_root: PathBuf,
    patches_dir: PathBuf,
    real_patches_dir: Option<PathBuf>,
}

impl PatchRemovalContext {
    fn new(lockfile_dir: &Path, patches_dir_setting: &str) -> Result<Self, PatchFileRemovalError> {
        let project_root = lexical_normalize(lockfile_dir);
        let real_project_root =
            dunce::canonicalize(&project_root).unwrap_or_else(|_| project_root.clone());
        let patches_dir = join_setting_path(project_root.clone(), patches_dir_setting);
        if !is_subdir(&project_root, &patches_dir) {
            return Err(PatchFileRemovalError::PatchesDirOutsideProject {
                patches_dir: patches_dir_setting.to_string(),
            });
        }
        let real_patches_dir = realpath_if_exists(&patches_dir);
        if real_patches_dir
            .as_ref()
            .is_some_and(|real| !is_subdir(&real_project_root, real))
        {
            return Err(PatchFileRemovalError::PatchesDirOutsideProject {
                patches_dir: patches_dir_setting.to_string(),
            });
        }
        Ok(Self { project_root, patches_dir, real_patches_dir })
    }
}

#[derive(Debug)]
struct PatchRemovalTarget {
    parent_dir: PathBuf,
    target_path: PathBuf,
    target_exists: bool,
}

impl PatchRemovalTarget {
    fn new(patch_file: &str, ctx: &PatchRemovalContext) -> Result<Self, PatchFileRemovalError> {
        let target_path = resolve_path(&ctx.project_root, Path::new(patch_file));
        if target_path == ctx.patches_dir || !is_subdir(&ctx.patches_dir, &target_path) {
            return Err(PatchFileRemovalError::PatchFileOutsidePatchesDir {
                patch_file: patch_file.to_string(),
            });
        }

        let parent_dir = target_path.parent().map_or_else(PathBuf::new, Path::to_path_buf);
        let target_stats = lstat_if_exists(&target_path)?;
        let real_parent_dir = realpath_if_exists(&parent_dir);
        let real_patches_dir =
            ctx.real_patches_dir.clone().or_else(|| realpath_if_exists(&ctx.patches_dir));
        if let (Some(real_parent_dir), Some(real_patches_dir)) = (real_parent_dir, real_patches_dir)
            && !is_subdir(&real_patches_dir, &real_parent_dir)
        {
            return Err(PatchFileRemovalError::PatchFileOutsidePatchesDir {
                patch_file: patch_file.to_string(),
            });
        }
        if target_stats.as_ref().is_some_and(fs::Metadata::is_dir) {
            return Err(PatchFileRemovalError::PatchFileIsDirectory {
                patch_file: patch_file.to_string(),
            });
        }

        Ok(Self { parent_dir, target_path, target_exists: target_stats.is_some() })
    }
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

fn resolve_path(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() { lexical_normalize(path) } else { lexical_normalize(&base.join(path)) }
}

fn lstat_if_exists(path: &Path) -> Result<Option<fs::Metadata>, PatchFileRemovalError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(PatchFileRemovalError::ReadPatchDir {
            path: path.parent().map_or_else(PathBuf::new, Path::to_path_buf),
            source,
        }),
    }
}

fn realpath_if_exists(path: &Path) -> Option<PathBuf> {
    dunce::canonicalize(path).ok()
}

fn unlink_patch_if_exists(target: &PatchRemovalTarget) -> Result<(), PatchFileRemovalError> {
    if !target.target_exists {
        return Ok(());
    }
    match fs::remove_file(&target.target_path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => {
            Err(PatchFileRemovalError::RemovePatchFile { path: target.target_path.clone(), source })
        }
    }
}

fn remove_empty_patch_dirs(targets: &[PatchRemovalTarget]) -> Result<(), PatchFileRemovalError> {
    remove_empty_patch_dirs_with_fs(targets, &RealPatchRemoveFs)
}

fn remove_empty_patch_dirs_with_fs(
    targets: &[PatchRemovalTarget],
    fs_ops: &impl PatchRemoveFs,
) -> Result<(), PatchFileRemovalError> {
    for target in targets {
        // `remove_dir` refuses a symlink to a directory.
        if target.parent_dir.is_symlink() {
            continue;
        }
        match fs_ops.is_dir_empty(&target.parent_dir) {
            Ok(true) => {
                if let Err(source) = fs_ops.remove_dir(&target.parent_dir) {
                    return Err(PatchFileRemovalError::RemovePatchDir {
                        path: target.parent_dir.clone(),
                        source,
                    });
                }
            }
            Ok(false) => {}
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(PatchFileRemovalError::ReadPatchDir {
                    path: target.parent_dir.clone(),
                    source,
                });
            }
        }
    }
    Ok(())
}

trait PatchRemoveFs {
    fn is_dir_empty(&self, path: &Path) -> io::Result<bool>;
    fn remove_dir(&self, path: &Path) -> io::Result<()>;
}

struct RealPatchRemoveFs;

impl PatchRemoveFs for RealPatchRemoveFs {
    fn is_dir_empty(&self, path: &Path) -> io::Result<bool> {
        fs::read_dir(path).map(|mut entries| entries.next()).map(|next| next.is_none())
    }

    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        fs::remove_dir(path)
    }
}

fn unlink_removed_patches(
    targets: &[PatchRemovalTarget],
    remaining: &HashSet<PathBuf>,
) -> Result<(), PatchFileRemovalError> {
    for target in targets {
        let is_kept = remaining.contains(&target.target_path)
            || real_location(&target.target_path).is_some_and(|real| remaining.contains(&real));
        if !is_kept {
            unlink_patch_if_exists(target)?;
        }
    }
    Ok(())
}

/// `path` with the symlinks in its directory resolved. The file itself is
/// not followed: this is the directory entry that an unlink removes.
fn real_location(path: &Path) -> Option<PathBuf> {
    let real_parent = realpath_if_exists(path.parent()?)?;
    Some(real_parent.join(path.file_name()?))
}

/// The paths under which deleting a file would break `patch_file`: the path
/// normalized, and the [`real_location`] of every directory entry on the way
/// to the file, which is one entry per symlink followed plus the file.
///
/// The symlinks are resolved on the path as given. Normalizing it first
/// would drop a `..` that follows a symlinked directory, which the file
/// system resolves from the symlink's target.
fn kept_file_names(patch_file: &Path) -> Vec<PathBuf> {
    /// Linux gives up on a path after this many symlinks.
    const MAX_SYMLINKS: usize = 40;
    let mut names = vec![lexical_normalize(patch_file)];
    let mut entry = real_location(patch_file);
    // One entry per symlink, and the file the last of them points to.
    for _ in 0..=MAX_SYMLINKS {
        let Some(location) = entry else { break };
        entry = fs::read_link(&location)
            .ok()
            .and_then(|link_target| real_location(&location.with_file_name(link_target)));
        names.push(location);
    }
    names
}

/// The patch files of the entries that stay. They are not deletion targets,
/// so nothing confines them to `patchesDir`.
fn remaining_patch_files(
    patched_dependencies: &IndexMap<String, String>,
    removed: &[String],
    project_root: &Path,
) -> HashSet<PathBuf> {
    let removed_patches: HashSet<&String> = removed.iter().collect();
    patched_dependencies
        .iter()
        .filter(|(patch, _)| !removed_patches.contains(patch))
        .flat_map(|(_, patch_file)| kept_file_names(&project_root.join(patch_file)))
        .collect()
}

#[cfg(test)]
mod tests;
