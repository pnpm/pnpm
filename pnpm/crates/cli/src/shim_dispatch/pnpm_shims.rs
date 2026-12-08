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
use pnpm_cmd_shim::{
    CmdShimBatch,
    ScriptRuntime,
    end_replaced_cmd_shim_batch,
    generate_cmd_shim,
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
///
/// On Windows each shim also gets a `.cmd` sibling, for programs that start
/// `pnpm.cmd` by name. Command lookup prefers the `.exe`.
pub(crate) fn link_pnpm_shims(bin_dir: &Path, engine: &Path) -> io::Result<()> {
    let target = ShimTarget::Installed(engine.to_path_buf());
    for name in PNPM_SHIM_NAMES {
        let cmd_shim = cfg!(windows).then(|| cmd_shim(bin_dir, name, engine));
        install_native_shim_from(engine, bin_dir, name, &target)?;
        if let Some((path, body)) = cmd_shim {
            pnpm_fs::write_atomic(&path, body.as_bytes())?;
        }
    }
    Ok(())
}

/// The `.cmd` sibling of the shim `name`: its path, and a body that ends its
/// batch before it starts `engine`.
///
/// It is laid out over the `.cmd` at that path, which is read before the
/// native shim replaces it. cmd.exe may still be running that file, as when
/// an update runs from it, and reads on in the new one where the old one's
/// command ended. A `.cmd` that cannot be read is replaced like a missing one.
fn cmd_shim(bin_dir: &Path, name: &str, engine: &Path) -> (PathBuf, String) {
    let path = bin_dir.join(format!("{name}.cmd"));
    let dlx = ScriptRuntime {
        prog: None,
        args: if pnpm_executor::is_pnpx_alias(name) { "dlx".to_string() } else { String::new() },
    };
    let body = generate_cmd_shim(engine, &path, Some(&dlx), &[], CmdShimBatch::EndedBeforeTarget);
    let body = match fs::read_to_string(&path) {
        Ok(replaced) => end_replaced_cmd_shim_batch(&body, &replaced),
        Err(_) => body,
    };
    (path, body)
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

#[cfg(test)]
mod tests;
