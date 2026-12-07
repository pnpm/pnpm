//! Bin targets that only run on an Apple Silicon Mac through Rosetta.
//!
//! A tool registry may lock a package's Intel macOS build for arm64 macOS
//! when the tool publishes no arm64 build. Rosetta is not installed by
//! default, and without it such a target cannot start: `sh` reports the
//! failed `exec` by reading the executable as a script.

use super::{
    FsReadHead,
    LinkBinsError,
    Path,
    io,
};
use crate::read_head_filled;
use std::sync::OnceLock;

/// The file Rosetta installs, which tells whether it is installed.
const ROSETTA_RUNTIME: &str = "/Library/Apple/usr/libexec/oah/libRosettaRuntime";

const MH_MAGIC_64_LE: [u8; 4] = [0xcf, 0xfa, 0xed, 0xfe];
const CPU_TYPE_X86_64_LE: [u8; 4] = [0x07, 0x00, 0x00, 0x01];

/// Whether this host is an Apple Silicon Mac without Rosetta.
pub(super) fn host_lacks_rosetta() -> bool {
    static LACKS: OnceLock<bool> = OnceLock::new();
    *LACKS.get_or_init(|| {
        cfg!(all(target_os = "macos", target_arch = "aarch64"))
            && !Path::new(ROSETTA_RUNTIME).exists()
    })
}

/// Fail with [`LinkBinsError::RosettaRequired`] when `target` is an Intel
/// macOS executable. A missing target passes, as it does for the shebang
/// probe.
pub(super) fn reject_intel_mac_executable<Sys: FsReadHead>(
    target: &Path,
) -> Result<(), LinkBinsError> {
    let mut head = [0u8; 8];
    let read = match read_head_filled::<Sys>(target, &mut head) {
        Ok(read) => read,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(LinkBinsError::ProbeShimSource { path: target.to_path_buf(), error });
        }
    };
    if is_intel_mac_executable(&head[..read]) {
        return Err(LinkBinsError::RosettaRequired { path: target.to_path_buf() });
    }
    Ok(())
}

/// Whether `head` starts a single-architecture 64-bit Mach-O file for
/// x86-64. A universal file is not one, since it may hold an arm64 slice.
fn is_intel_mac_executable(head: &[u8]) -> bool {
    head.get(..4) == Some(&MH_MAGIC_64_LE) && head.get(4..8) == Some(&CPU_TYPE_X86_64_LE)
}

#[cfg(test)]
mod tests;
