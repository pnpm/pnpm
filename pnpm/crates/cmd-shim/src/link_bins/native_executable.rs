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
//! `.exe` as one pnpm wrote. A link that cannot be made leaves the bin to
//! its shims. A copy of the pnpm executable in every bin directory would
//! cost more than the `.exe` is worth.

use super::{
    LinkBinsError,
    Path,
    shim_writer::{
        remove_stale_bin,
        with_extension_appended,
    },
};
use crate::{
    ShimTarget,
    hard_link_executable,
    native_shim_target_path,
    write_native_shim_target,
};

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

/// Whether `path` is named as a Windows executable.
pub(super) fn is_exe(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

/// Bring the `.exe` of `bin` up to date, or remove the one an earlier
/// install wrote when it cannot be.
pub(super) fn link_native_executable(bin: &NativeExecutable<'_>) -> Result<(), LinkBinsError> {
    let Some((bin_dir, name)) = bin_dir_and_name(bin.shim_path) else {
        return Ok(());
    };
    let runs_through_pnpm = !is_only_file_of_package(bin.package_dir, bin.target_path);
    let source = if runs_through_pnpm { bin.native_shim_source } else { bin.target_path };
    let target = ShimTarget::Executable(bin.recorded_target.to_path_buf());
    let target_file = native_shim_target_path(bin_dir, name);
    let target_is_recorded =
        std::fs::read(&target_file).is_ok_and(|recorded| recorded == target.encode());
    // The target lands first, so that a native shim is never started
    // without it.
    if !target_is_recorded {
        write_native_shim_target(bin_dir, name, &target)
            .map_err(|error| LinkBinsError::WriteShim { path: target_file, error })?;
    }
    let executable = with_extension_appended(bin.shim_path, "exe");
    if hard_link_executable(source, &executable).is_ok() {
        return Ok(());
    }
    // A link of an earlier pnpm that is running cannot be replaced, and
    // still runs the target it has recorded.
    if runs_through_pnpm && target_is_recorded && executable.exists() {
        return Ok(());
    }
    remove_native_executable(bin.shim_path)
}

/// Remove the `.exe` pnpm wrote for the bin at `shim_path`. One with no
/// target recorded beside it is not pnpm's and stays.
pub(super) fn remove_native_executable(shim_path: &Path) -> Result<(), LinkBinsError> {
    let Some((bin_dir, name)) = bin_dir_and_name(shim_path) else {
        return Ok(());
    };
    let target_file = native_shim_target_path(bin_dir, name);
    if !target_file.exists() {
        return Ok(());
    }
    remove_stale_bin(&with_extension_appended(shim_path, "exe"))?;
    remove_stale_bin(&target_file)
}

fn bin_dir_and_name(shim_path: &Path) -> Option<(&Path, &str)> {
    Some((shim_path.parent()?, shim_path.file_name()?.to_str()?))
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
