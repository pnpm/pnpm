//! pnpm's own commands in the global bin directory.
//!
//! `pnpm`, `pn`, `pnpx`, and `pnx` are native shims of the installed pnpm,
//! the way `node` is a native shim of a globally installed Node.js. A
//! launch through one hands the command line to the installed pnpm, whose
//! pre-command check then switches to the pnpm the project pins. The
//! project's own settings decide that switch, so `globalShims` has no
//! entry for pnpm.

pub(crate) mod retire;

use super::{
    ShimInvocation,
    ShimTarget,
    identity::provider_of_target,
    native_shim::{
        install_native_shim_from,
        native_shim_target as read_native_shim_target,
        remove_native_shim,
    },
    run_program::run_pnpm_in_place,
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

pub(crate) const PNPM_SHIM_NAMES: [&str; 4] = ["pnpm", "pn", "pnpx", "pnx"];

/// Whether pnpm `version` handles a launch through its own shims. They first
/// shipped in pnpm 13, and the running pnpm handles them whatever its
/// version says.
pub(crate) fn serves_pnpm_shims(version: &str) -> bool {
    version == pnpm_config::PNPM_VERSION
        || node_semver::Version::parse(version).is_ok_and(|version| version.major >= 13)
}

/// Publish each of `names`, a subset of [`PNPM_SHIM_NAMES`], as a shim of
/// the pnpm executable `engine`, replacing whatever held those slots.
///
/// On Windows each shim also gets a `.cmd` sibling, for programs that start
/// `pnpm.cmd` by name. Command lookup prefers the `.exe`.
pub(crate) fn link_pnpm_shims<'name>(
    bin_dir: &Path,
    engine: &Path,
    names: impl IntoIterator<Item = &'name str>,
) -> io::Result<()> {
    let target = ShimTarget::Installed(engine.to_path_buf());
    for name in names {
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
        env: Vec::new(),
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

/// Whether the file at `path` is an ELF, PE, or Mach-O executable rather
/// than a script.
pub(crate) fn is_native_executable(path: &Path) -> bool {
    let mut magic = [0; 4];
    fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_ok_and(|()| has_executable_magic(magic))
}

/// Whether a file starting with `magic` is an ELF, PE, or Mach-O executable.
fn has_executable_magic(magic: [u8; 4]) -> bool {
    const MACH_O: [[u8; 4]; 5] = [
        [0xfe, 0xed, 0xfa, 0xce],
        [0xfe, 0xed, 0xfa, 0xcf],
        [0xce, 0xfa, 0xed, 0xfe],
        [0xcf, 0xfa, 0xed, 0xfe],
        [0xca, 0xfe, 0xba, 0xbe],
    ];
    magic == *b"\x7fELF" || magic.starts_with(b"MZ") || MACH_O.contains(&magic)
}

/// Remove pnpm's own shims, with their `.cmd` siblings, for an installed
/// pnpm that cannot serve them. A shim of another package under one of those
/// names stays.
pub(crate) fn remove_pnpm_shims(bin_dir: &Path) -> io::Result<()> {
    for name in PNPM_SHIM_NAMES {
        if read_native_shim_target(bin_dir, name)?.as_ref().is_some_and(targets_pnpm) {
            remove_native_shim(bin_dir, name)?;
            if cfg!(windows) {
                remove_if_exists(&bin_dir.join(format!("{name}.cmd")))?;
            }
        }
    }
    Ok(())
}

/// Whether the slot `name` in `bin_dir` is free for pnpm's own shim: empty,
/// or not a shim of another package. A sidecar that cannot be read counts as
/// free, so pnpm can repair its own shim.
pub(crate) fn pnpm_may_take_slot(bin_dir: &Path, name: &str) -> bool {
    read_native_shim_target(bin_dir, name)
        .map_or(true, |target| target.as_ref().is_none_or(targets_pnpm))
}

/// Whether `target` is an executable of the pnpm package, which only pnpm's
/// own shims record. An executable the package has gone from counts by its
/// file name.
fn targets_pnpm(target: &ShimTarget) -> bool {
    let ShimTarget::Installed(engine) = target else {
        return false;
    };
    match provider_of_target(engine) {
        Some(provider) => provider.name == "pnpm",
        None => engine
            .file_stem()
            .is_some_and(|stem| stem.eq_ignore_ascii_case("pnpm")),
    }
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// The pnpm executable behind the shim `name`, when it is one of pnpm's
/// own. The target has to be a native executable of the pnpm package,
/// whatever its file name, so a global package that provides a `pn`
/// command, or a script of the pnpm package, keeps its ordinary dispatch.
pub(super) fn pnpm_shim_engine<'target>(
    name: &str,
    target: &'target ShimTarget,
) -> Option<&'target Path> {
    let ShimTarget::Installed(engine) = target else {
        return None;
    };
    (PNPM_SHIM_NAMES.contains(&name)
        && is_native_executable(engine)
        && provider_of_target(engine).is_some_and(|provider| provider.name == "pnpm"))
    .then_some(engine.as_path())
}

/// Hand the command line to the installed pnpm, as `pnpm dlx` for the
/// `pnpx` and `pnx` aliases.
pub(super) fn run_pnpm_shim(shim: &ShimInvocation<'_>, engine: &Path, args: &[OsString]) -> i32 {
    let mut forwarded = Vec::with_capacity(args.len() + 1);
    if pnpm_executor::is_pnpx_alias(shim.name) {
        forwarded.push(OsString::from("dlx"));
    }
    forwarded.extend_from_slice(args);
    run_pnpm_in_place(engine, &forwarded)
}

#[cfg(test)]
mod tests;
