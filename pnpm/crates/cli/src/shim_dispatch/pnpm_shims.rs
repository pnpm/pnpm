//! pnpm's own commands in the global bin directory.
//!
//! `pnpm`, `pn`, `pnpx`, and `pnx` are native shims of the installed pnpm,
//! the way `node` is a native shim of a globally installed Node.js. A
//! launch through one hands the command line to the installed pnpm, whose
//! pre-command check then switches to the pnpm the project pins. The
//! project's own settings decide that switch, so `globalShims` has no
//! entry for pnpm.

use super::{
    ShimInvocation,
    ShimTarget,
    native_shim::{
        install_native_shim_from,
        remove_native_shim,
    },
    run_program::run_in_place,
};
use std::{
    ffi::OsString,
    fs,
    io::{
        self,
        Read as _,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// The names pnpm's own shims are published under.
pub(crate) const PNPM_SHIM_NAMES: [&str; 4] = ["pnpm", "pn", "pnpx", "pnx"];

/// Publish every name in [`PNPM_SHIM_NAMES`] as a shim of the pnpm
/// executable `engine`, replacing whatever held those slots.
pub(crate) fn link_pnpm_shims(bin_dir: &Path, engine: &Path) -> io::Result<()> {
    let target = ShimTarget::Installed(engine.to_path_buf());
    for name in PNPM_SHIM_NAMES {
        install_native_shim_from(engine, bin_dir, name, &target)?;
    }
    Ok(())
}

/// The native pnpm executable at the root of `package_dir`, the way
/// `pnpm setup` installs it. `None` for a package whose `pnpm` is a script.
pub(crate) fn native_pnpm_executable(package_dir: &Path) -> Option<PathBuf> {
    let executable = package_dir.join(if cfg!(windows) { "pnpm.exe" } else { "pnpm" });
    let mut magic = [0; 4];
    fs::File::open(&executable)
        .ok()?
        .read_exact(&mut magic)
        .ok()?;
    is_native_executable(magic).then_some(executable)
}

/// Whether a file starting with `magic` is an ELF, PE, or Mach-O executable.
fn is_native_executable(magic: [u8; 4]) -> bool {
    const MACH_O: [[u8; 4]; 5] = [
        [0xfe, 0xed, 0xfa, 0xce],
        [0xfe, 0xed, 0xfa, 0xcf],
        [0xce, 0xfa, 0xed, 0xfe],
        [0xcf, 0xfa, 0xed, 0xfe],
        [0xca, 0xfe, 0xba, 0xbe],
    ];
    magic == *b"\x7fELF" || magic.starts_with(b"MZ") || MACH_O.contains(&magic)
}

/// Remove pnpm's own shims, for an installed pnpm that cannot serve them.
pub(crate) fn remove_pnpm_shims(bin_dir: &Path) -> io::Result<()> {
    for name in PNPM_SHIM_NAMES {
        remove_native_shim(bin_dir, name)?;
    }
    Ok(())
}

/// The pnpm executable behind the shim `name`, when it is one of pnpm's
/// own. The target has to be a pnpm executable, so a global package that
/// provides a `pn` command keeps its ordinary dispatch.
pub(super) fn pnpm_shim_engine<'target>(
    name: &str,
    target: &'target ShimTarget,
) -> Option<&'target Path> {
    let ShimTarget::Installed(engine) = target else {
        return None;
    };
    let is_pnpm = engine
        .file_stem()
        .is_some_and(|stem| stem.eq_ignore_ascii_case("pnpm"));
    (is_pnpm && PNPM_SHIM_NAMES.contains(&name)).then_some(engine.as_path())
}

/// Hand the command line to the installed pnpm, as `pnpm dlx` for the
/// `pnpx` and `pnx` aliases.
pub(super) fn run_pnpm_shim(shim: &ShimInvocation<'_>, engine: &Path, args: &[OsString]) -> i32 {
    let mut forwarded = Vec::with_capacity(args.len() + 1);
    if pnpm_executor::is_pnpx_alias(shim.name) {
        forwarded.push(OsString::from("dlx"));
    }
    forwarded.extend_from_slice(args);
    run_in_place(engine, &[], &forwarded, Vec::new())
}
