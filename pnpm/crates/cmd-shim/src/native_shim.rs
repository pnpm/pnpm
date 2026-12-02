//! The files of a native shim.
//!
//! A native shim is the pnpm executable published under a bin's own name,
//! `<bin dir>/<name>` (`<name>.exe` on Windows), with the target it stands
//! for recorded in the sidecar `<bin dir>/.pnpm-shim-v1-<name>-target`.
//! Launched under that name, pnpm reads the sidecar and runs the target.
//! There is no shell between the caller and the target.
//!
//! The sidecar holds one of:
//!
//! - the raw target path (UTF-16 on Windows);
//! - `pkg:<package>` for a shim with nothing installed behind it;
//! - `exe:<path>` for an executable that is run as it is;
//! - `link:<path>` for the executable the shim is a hard link of;
//! - `rustup:<rustup directory>`, a NUL, and the target path for a target
//!   that runs with rustup.

pub use target::ShimTarget;

use std::{
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

mod target;

const TARGET_FILE_PREFIX: &str = ".pnpm-shim-v1-";
const TARGET_FILE_SUFFIX: &str = "-target";

/// Where the shim `name` has its executable.
#[must_use]
pub fn native_shim_executable_path(bin_dir: &Path, name: &str) -> PathBuf {
    bin_dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

/// Where the shim `name` records its target.
#[must_use]
pub fn native_shim_target_path(bin_dir: &Path, name: &str) -> PathBuf {
    bin_dir.join(native_shim_target_file_name(name))
}

/// The name of the file the shim `name` records its target in.
#[must_use]
pub fn native_shim_target_file_name(name: &str) -> String {
    format!("{TARGET_FILE_PREFIX}{name}{TARGET_FILE_SUFFIX}")
}

/// The shim whose target the file named `file_name` records, `None` for any
/// other file.
#[must_use]
pub fn native_shim_name(file_name: &str) -> Option<&str> {
    file_name.strip_prefix(TARGET_FILE_PREFIX)?.strip_suffix(TARGET_FILE_SUFFIX)
}

/// Record `target` as what the shim `name` runs.
pub fn write_native_shim_target(bin_dir: &Path, name: &str, target: &ShimTarget) -> io::Result<()> {
    pnpm_fs::write_atomic(&native_shim_target_path(bin_dir, name), &target.encode())
}

/// The recorded target of the shim `name`, `None` when none is recorded.
pub fn read_native_shim_target(bin_dir: &Path, name: &str) -> io::Result<Option<ShimTarget>> {
    let target_file = native_shim_target_path(bin_dir, name);
    let bytes = match fs::read(&target_file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    ShimTarget::decode(&bytes)
        .map(Some)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} does not hold a shim target", target_file.display()),
            )
        })
}
