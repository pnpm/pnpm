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
//! Either one has a record beside it, which is what marks the `.exe` as one
//! pnpm wrote, and tells the two apart: a link of pnpm has the target of a
//! native shim, a link of the target has a file of its own. The target may
//! be a pnpm executable, which would take a native shim's target beside it
//! for its own. A link that cannot be made leaves the bin to its shims. A copy of the pnpm executable in every
//! bin directory would cost more than the `.exe` is worth.
//!
//! An `.exe` that is in use can be neither replaced nor removed. Failing the
//! install over it would make a running tool, such as a build cache server,
//! block every install, so it is reported and left for the next install.

use super::{
    LinkBinsError,
    LinkBinsOptions,
    PackageBinSource,
    executable::is_node_bin_name,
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
    bin_resolver::Command,
    capabilities::DirCreation,
    hard_link_executable,
    native_shim_name,
    native_shim_target_file_name,
    write_native_shim_target,
};
use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
};

const LINK_RECORD_PREFIX: &str = ".pnpm-exe-link-v1-";

/// The names of the files that record the `.exe` of the bin `name`: the
/// target of a native shim, and the record of a link of the target.
pub(crate) fn record_file_names(name: &str) -> [String; 2] {
    [native_shim_target_file_name(name), format!("{LINK_RECORD_PREFIX}{name}")]
}

/// The bin whose `.exe` the file named `file_name` records, `None` for any
/// other file.
pub(crate) fn recorded_bin(file_name: &str) -> Option<&str> {
    native_shim_name(file_name).or_else(|| file_name.strip_prefix(LINK_RECORD_PREFIX))
}

/// Whether pnpm wrote the `.exe` of the bin `name` in `bins_dir`.
pub(crate) fn has_record(bins_dir: &Path, name: &str) -> bool {
    record_file_names(name)
        .iter()
        .any(|record| bins_dir.join(record).exists())
}

/// Whether `name` in `bins_dir` is a direct Windows executable link
/// (recorded with `.pnpm-exe-link-v1-`), rather than a pnpm-backed shim.
pub fn is_direct_windows_executable_link(bins_dir: &Path, name: &str) -> std::io::Result<bool> {
    bins_dir
        .join(format!("{LINK_RECORD_PREFIX}{name}"))
        .try_exists()
}

/// Remove the record that the `.exe` of the bin `name` is a link of its
/// target, for a caller that published pnpm in its place.
pub fn remove_direct_windows_executable_record(bins_dir: &Path, name: &str) -> std::io::Result<()> {
    remove_if_exists(&bins_dir.join(format!("{LINK_RECORD_PREFIX}{name}")))
}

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
        // A command named like the `.exe` of another owns that file from
        // here on.
        if let Some(bin) = name.strip_suffix(".exe")
            && recorded.contains(bin)
        {
            remove_records(&paths.bins_dir, bin)?;
        }
        if commands.contains(&format!("{name}.exe")) {
            continue;
        }
        let bin = LinkedBin { command, pkg, was_recorded: recorded.contains(&name) };
        bin.sync_native_executable(paths, options, native_shim_source)?;
    }
    Ok(())
}

/// One bin of a linking pass.
struct LinkedBin<'a> {
    command: &'a Command,
    pkg: &'a PackageBinSource,
    /// Whether the bin directory has a record of an `.exe` for the bin.
    was_recorded: bool,
}

impl LinkedBin<'_> {
    fn sync_native_executable(
        &self,
        paths: &LinkingPaths<'_>,
        options: &LinkBinsOptions,
        native_shim_source: &Path,
    ) -> Result<(), LinkBinsError> {
        let LinkedBin { command, pkg, was_recorded } = *self;
        let shim_path = paths.bins_dir.join(&command.name);
        // The node runtime has its own link.
        if is_node_bin_name(&shim_path) {
            return Ok(());
        }
        let target_path = paths.target(&command.path, options.relocatable_root.as_deref())?;
        if is_exe(&target_path) {
            return link_native_executable(&NativeExecutable {
                shim_path: &shim_path,
                target_path: &target_probe_path(pkg, &command.path),
                recorded_target: &windows_target(&target_path, &shim_path, options),
                package_dir: pkg.resolved_location.as_deref().unwrap_or(&pkg.location),
                native_shim_source,
            });
        }
        if was_recorded { remove_native_executable(&shim_path) } else { Ok(()) }
    }
}

/// The lowercased names of the bins whose `.exe` the bin directory has a
/// record of. A directory this run created has none.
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
                .and_then(recorded_bin)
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

/// Bring the `.exe` of `bin` up to date. An `.exe` with no record beside it
/// is not pnpm's and stays as it is.
pub(super) fn link_native_executable(bin: &NativeExecutable<'_>) -> Result<(), LinkBinsError> {
    let Some(files) = NativeExecutableFiles::of(bin.shim_path) else {
        return Ok(());
    };
    let was_native_shim = files.target_file.exists();
    if !was_native_shim && !files.link_record.exists() && files.executable_is_present() {
        return Ok(());
    }
    if is_only_file_of_package(bin.package_dir, bin.target_path) {
        return files.link_target(bin);
    }
    files.link_pnpm(bin, was_native_shim)
}

/// Remove the `.exe` pnpm wrote for the bin at `shim_path`. One with no
/// record beside it is not pnpm's and stays.
pub(super) fn remove_native_executable(shim_path: &Path) -> Result<(), LinkBinsError> {
    let Some(files) = NativeExecutableFiles::of(shim_path) else {
        return Ok(());
    };
    if !has_record(files.bin_dir, files.name) {
        return Ok(());
    }
    if remove_unless_in_use(&files.executable) {
        remove_records(files.bin_dir, files.name)?;
    }
    Ok(())
}

/// Remove what records the `.exe` of the bin `name`, leaving the `.exe`.
pub(crate) fn remove_records(bins_dir: &Path, name: &str) -> Result<(), LinkBinsError> {
    record_file_names(name)
        .iter()
        .try_for_each(|record| remove_stale_bin(&bins_dir.join(record)))
}

/// The `.exe` of a bin and the files that record it.
struct NativeExecutableFiles<'a> {
    bin_dir: &'a Path,
    name: &'a str,
    executable: PathBuf,
    /// The target of a native shim, beside a link of pnpm.
    target_file: PathBuf,
    /// Beside a link of the target. Only its presence says anything.
    link_record: PathBuf,
}

impl<'a> NativeExecutableFiles<'a> {
    fn of(shim_path: &'a Path) -> Option<Self> {
        let bin_dir = shim_path.parent()?;
        let name = shim_path.file_name()?.to_str()?;
        let [target_file, link_record] = record_file_names(name).map(|record| bin_dir.join(record));
        Some(NativeExecutableFiles {
            bin_dir,
            name,
            executable: with_extension_appended(shim_path, "exe"),
            target_file,
            link_record,
        })
    }

    fn executable_is_present(&self) -> bool {
        self.executable.symlink_metadata().is_ok()
    }

    /// Make the `.exe` a link of pnpm that runs the target of `bin`.
    /// `was_native_shim` says whether it was one before.
    fn link_pnpm(
        &self,
        bin: &NativeExecutable<'_>,
        was_native_shim: bool,
    ) -> Result<(), LinkBinsError> {
        // The target lands first, so that a native shim is never started
        // without it.
        self.record_target(bin)?;
        if hard_link_executable(bin.native_shim_source, &self.executable).is_ok() {
            return remove_stale_bin(&self.link_record);
        }
        // A link of an earlier pnpm runs whatever target is recorded.
        if was_native_shim && self.executable_is_present() {
            return Ok(());
        }
        if remove_unless_in_use(&self.executable) {
            return remove_records(self.bin_dir, self.name);
        }
        // The `.exe` is still a link of a target, which no native shim's
        // target may stand beside.
        remove_stale_bin(&self.target_file)
    }

    /// Record the target of `bin` as the one a link of pnpm runs.
    fn record_target(&self, bin: &NativeExecutable<'_>) -> Result<(), LinkBinsError> {
        let target = ShimTarget::Executable(bin.recorded_target.to_path_buf());
        let previous = std::fs::read(&self.target_file).ok();
        if previous.as_deref() == Some(target.encode().as_slice()) {
            return Ok(());
        }
        write_native_shim_target(self.bin_dir, self.name, &target)
            .map_err(|error| LinkBinsError::WriteShim { path: self.target_file.clone(), error })
    }

    /// Make the `.exe` a link of the target of `bin`.
    fn link_target(&self, bin: &NativeExecutable<'_>) -> Result<(), LinkBinsError> {
        let had_record = self.link_record.exists();
        if !had_record {
            pnpm_fs::write_atomic(&self.link_record, b"")
                .map_err(|error| LinkBinsError::WriteShim {
                    path: self.link_record.clone(),
                    error,
                })?;
        }
        if hard_link_executable(bin.target_path, &self.executable).is_ok() {
            return remove_stale_bin(&self.target_file);
        }
        if remove_unless_in_use(&self.executable) {
            return remove_records(self.bin_dir, self.name);
        }
        // The `.exe` is what it was before, and so is what records it.
        if !had_record {
            remove_stale_bin(&self.link_record)?;
        }
        // A link of pnpm that stays runs the target of this install.
        if self.target_file.exists() { self.record_target(bin) } else { Ok(()) }
    }
}

/// Whether `executable` is gone. One that cannot be removed is reported and
/// left for the next install, as the module documentation explains.
pub(super) fn remove_unless_in_use(executable: &Path) -> bool {
    let Err(error) = remove_if_exists(executable) else {
        return true;
    };
    let executable = executable.display();
    tracing::warn!(
        "Could not update {executable}, which may be in use: {error}. Run the install again once it has exited.",
    );
    false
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
