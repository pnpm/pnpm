//! The `<name>.exe` a Windows bin gets beside its shims when its target is
//! an executable.
//!
//! Cargo, rustc, and every other caller of `CreateProcess` start a command
//! by its `.exe` and cannot start a `.cmd`. The `.exe` is a hard link of:
//!
//! - the target, when it is the only file of its package, so it needs
//!   nothing beside it;
//! - the pnpm executable otherwise, as a [native shim](crate::native_shim).
//!   A target run from its own directory finds the libraries and the files
//!   it ships with, which a link of it in the bin directory would not.
//!
//! Either one has its target recorded beside it, which is what marks the
//! `.exe` as one pnpm wrote, and tells the two apart. A link that cannot be
//! made leaves the bin to its shims. A copy of the pnpm executable in every
//! bin directory would cost more than the `.exe` is worth.
//!
//! An `.exe` that is in use can be neither replaced nor removed. Failing the
//! install over it would make a running tool, such as a build cache server,
//! block every install, so it is reported and left for the next install.

use super::{
    Command,
    DirCreation,
    HashSet,
    LinkBinsError,
    LinkBinsOptions,
    PackageBinSource,
    Path,
    PathBuf,
    is_node_bin_name,
    linking_paths::{
        LinkingPaths,
        target_probe_path,
    },
    shim_writer::{
        remove_if_exists,
        remove_stale_bin,
        windows_target,
        with_extension_appended,
    },
};
use crate::{
    ShimTarget,
    hard_link_executable,
    native_shim_name,
    native_shim_target_path,
    write_native_shim_target,
};

/// Bring the `.exe` of every bin in `linked` up to date: one for each
/// target that is an executable, none for any other.
pub(super) fn sync_native_executables(
    linked: &[(Command, &PackageBinSource)],
    paths: &LinkingPaths<'_>,
    options: &LinkBinsOptions,
    native_shim_source: &Path,
) -> Result<(), LinkBinsError> {
    let commands: HashSet<String> = linked
        .iter()
        .map(|(command, _)| command.name.to_lowercase())
        .collect();
    let recorded = recorded_native_executables(paths);
    for (command, pkg) in linked {
        let name = command.name.to_lowercase();
        let shim_path = paths.bins_dir.join(&command.name);
        // The node runtime has its own link, and a command named like the
        // `.exe` owns that file.
        if is_node_bin_name(&shim_path) || commands.contains(&format!("{name}.exe")) {
            continue;
        }
        let target_path = paths.target(&command.path, options.relocatable_root.as_deref())?;
        if !is_exe(&target_path) {
            if recorded.contains(&name) {
                remove_native_executable(&shim_path)?;
            }
            continue;
        }
        link_native_executable(&NativeExecutable {
            shim_path: &shim_path,
            target_path: &target_probe_path(pkg, &command.path),
            recorded_target: &windows_target(&target_path, &shim_path, options),
            package_dir: pkg.resolved_location.as_deref().unwrap_or(&pkg.location),
            native_shim_source,
        })?;
    }
    Ok(())
}

/// The lowercased names of the bins that have a target recorded in the bin
/// directory. A directory this run created has none.
fn recorded_native_executables(paths: &LinkingPaths<'_>) -> HashSet<String> {
    if paths.bin_dir == DirCreation::Created {
        return HashSet::new();
    }
    std::fs::read_dir(&paths.bins_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(native_shim_name)
                .map(str::to_lowercase)
        })
        .collect()
}

/// One bin whose target is an executable.
pub(super) struct NativeExecutable<'a> {
    /// The bin in the bin directory, without an extension.
    pub(super) shim_path: &'a Path,
    pub(super) target_path: &'a Path,
    /// [`target_path`](Self::target_path) as the shims of the bin name it.
    pub(super) recorded_target: &'a Path,
    /// The directory of the package the target belongs to.
    pub(super) package_dir: &'a Path,
    /// The pnpm executable.
    pub(super) native_shim_source: &'a Path,
}

pub(super) fn is_exe(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

/// Bring the `.exe` of `bin` up to date. An `.exe` with no target recorded
/// beside it is not pnpm's and stays as it is.
pub(super) fn link_native_executable(bin: &NativeExecutable<'_>) -> Result<(), LinkBinsError> {
    let Some(files) = NativeExecutableFiles::of(bin.shim_path) else {
        return Ok(());
    };
    let previous = std::fs::read(&files.target_file).ok();
    if previous.is_none() && files.executable.symlink_metadata().is_ok() {
        return Ok(());
    }
    let runs_through_pnpm = !is_only_file_of_package(bin.package_dir, bin.target_path);
    let recorded_target = bin.recorded_target.to_path_buf();
    let (source, target) = if runs_through_pnpm {
        (bin.native_shim_source, ShimTarget::Executable(recorded_target))
    } else {
        (bin.target_path, ShimTarget::Linked(recorded_target))
    };
    // The target lands first, so that a native shim is never started
    // without it.
    if previous.as_deref() != Some(target.encode().as_slice()) {
        write_native_shim_target(files.bin_dir, files.name, &target)
            .map_err(|error| LinkBinsError::WriteShim { path: files.target_file.clone(), error })?;
    }
    if hard_link_executable(source, &files.executable).is_ok() {
        return Ok(());
    }
    // A link of an earlier pnpm runs whatever target is recorded.
    let was_native_shim = previous
        .as_deref()
        .and_then(ShimTarget::decode)
        .is_some_and(|previous| matches!(previous, ShimTarget::Executable(_)));
    if runs_through_pnpm && was_native_shim && files.executable.exists() {
        return Ok(());
    }
    files.remove(previous.as_deref())
}

/// Remove the `.exe` pnpm wrote for the bin at `shim_path`. One with no
/// target recorded beside it is not pnpm's and stays.
pub(super) fn remove_native_executable(shim_path: &Path) -> Result<(), LinkBinsError> {
    let Some(files) = NativeExecutableFiles::of(shim_path) else {
        return Ok(());
    };
    match std::fs::read(&files.target_file) {
        Ok(recorded) => files.remove(Some(&recorded)),
        Err(_) => Ok(()),
    }
}

/// The `.exe` of a bin and the file its target is recorded in.
struct NativeExecutableFiles<'a> {
    bin_dir: &'a Path,
    name: &'a str,
    executable: PathBuf,
    target_file: PathBuf,
}

impl<'a> NativeExecutableFiles<'a> {
    fn of(shim_path: &'a Path) -> Option<Self> {
        let bin_dir = shim_path.parent()?;
        let name = shim_path.file_name()?.to_str()?;
        Some(NativeExecutableFiles {
            bin_dir,
            name,
            executable: with_extension_appended(shim_path, "exe"),
            target_file: native_shim_target_path(bin_dir, name),
        })
    }

    /// Remove both files. An `.exe` that cannot be removed keeps `previous`
    /// as its record, which is what it is, so the next install tries again.
    fn remove(&self, previous: Option<&[u8]>) -> Result<(), LinkBinsError> {
        let Err(error) = remove_if_exists(&self.executable) else {
            return remove_stale_bin(&self.target_file);
        };
        let executable = self.executable.display();
        tracing::warn!(
            "Could not update {executable}, which may be in use: {error}. Run the install again once it has exited.",
        );
        match previous {
            Some(previous) => pnpm_fs::write_atomic(&self.target_file, previous)
                .map_err(|error| LinkBinsError::WriteShim {
                    path: self.target_file.clone(),
                    error,
                }),
            None => Ok(()),
        }
    }
}

/// Whether `package_dir` holds no file but `executable`. The `package.json`
/// and the `node_modules` directory at its root are pnpm's own and do not
/// count. A directory that cannot be read holds an unknown number of files.
fn is_only_file_of_package(package_dir: &Path, executable: &Path) -> bool {
    walkdir::WalkDir::new(package_dir)
        .min_depth(1)
        .into_iter()
        .filter_entry(|entry| !(entry.depth() == 1 && entry.file_name() == "node_modules"))
        .all(|entry| {
            entry.is_ok_and(|entry| {
                entry.file_type().is_dir()
                    || entry.path() == executable
                    || (entry.depth() == 1 && entry.file_name() == "package.json")
            })
        })
}
