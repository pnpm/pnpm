//! The context-aware global shims. Each is a native shim, whose files the
//! `native_shim` module of `pnpm-cmd-shim` describes. The shim executable is
//! a hard link or copy of the executable that wrote it, and its target
//! inherits the caller's environment untouched.
//!
//! A legacy shim is a shell script carrying the marker line
//! `# pnpm-shim-style=context-aware` and a `# cmd-shim-target=` trailer,
//! dispatching through a `.pnpm-shim-v1` executable with
//! `--shim <name> <shim> <target> -- <args...>`. An executable installed in
//! that dispatcher slot continues to serve the protocol and migrates the bin
//! directory before dispatching the target.

pub(crate) use pnpm_cmd_shim::{
    ShimTarget,
    read_native_shim_target as native_shim_target,
};

use super::{
    dispatch_target,
    settings::trusted_shim_settings,
};
use crate::cli_args::global_bin_lock::try_acquire_global_bin_lock;
use miette::{
    Context as _,
    IntoDiagnostic as _,
};
#[cfg(not(target_os = "wasi"))]
use pnpm_cmd_shim::replace_executable as publish_executable;
use pnpm_cmd_shim::{
    is_safe_bin_name,
    native_shim_executable_path as executable_path,
    native_shim_name,
    native_shim_target_path as target_file_path,
    write_native_shim_target,
};
use std::{
    ffi::{
        OsStr,
        OsString,
    },
    fs,
    io,
    io::Read as _,
    path::{
        Path,
        PathBuf,
    },
};
#[cfg(target_os = "wasi")]
use wasm_shim::{
    is_published_from,
    publish as publish_executable,
};

const LEGACY_DISPATCHER_NAME: &str = ".pnpm-shim-v1";
const LEGACY_CONTEXT_AWARE_MARKER: &str = "# pnpm-shim-style=context-aware";
const LEGACY_TARGET_MARKER: &str = "# cmd-shim-target=";
const MAX_LEGACY_SHIM_BYTES: u64 = 64 * 1024;

pub(crate) fn install_native_shim(
    bin_dir: &Path,
    name: &str,
    target: &ShimTarget,
) -> io::Result<()> {
    install_native_shim_from(&pnpm_executor::current_executable()?, bin_dir, name, target)
}

/// Publish `source` as the shim `name`, recording `target` beside it. The
/// sidecar lands first so a shim is never launched without its target;
/// the executable is swapped in atomically over whatever held the slot.
pub(crate) fn install_native_shim_from(
    source: &Path,
    bin_dir: &Path,
    name: &str,
    target: &ShimTarget,
) -> io::Result<()> {
    fs::create_dir_all(bin_dir)?;
    let target_file = target_file_path(bin_dir, name);
    let executable = executable_path(bin_dir, name);
    let previous_target = match fs::read(&target_file) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    write_native_shim_target(bin_dir, name, target)?;
    if let Err(error) = publish_executable(source, &executable) {
        // The slot still holds the executable that was published before, so
        // its recorded target comes back: a surviving shim paired with the
        // new target would dispatch to a target the caller never installed.
        let restored = restore_native_shim_target(&target_file, previous_target.as_deref());
        // Without a previous target, whatever holds the slot is not a shim.
        let previous_shim = previous_target.is_some().then_some(executable.as_path());
        return Err(failed_native_shim_publish(error, restored, previous_shim));
    }
    // A legacy shim, or a direct shim being turned context-aware, may hold
    // the slot in the text flavors. On Unix the executable replaces the
    // single flavor in place. Remove the text flavors after the native shim
    // is published, with the extensionless launcher last so its markers keep
    // the shim discoverable for a retry if an earlier removal fails.
    if cfg!(windows) {
        for flavor in [".cmd", ".ps1", ""] {
            remove_if_exists(&bin_dir.join(format!("{name}{flavor}")))?;
        }
    }
    Ok(())
}

/// Remove the shim `name` and its sidecar. A missing shim is not an error.
pub(crate) fn remove_native_shim(bin_dir: &Path, name: &str) -> io::Result<()> {
    remove_if_exists(&executable_path(bin_dir, name))?;
    remove_if_exists(&target_file_path(bin_dir, name))
}

pub(crate) fn native_shim_is_installed(bin_dir: &Path, name: &str) -> bool {
    target_file_path(bin_dir, name).is_file() && executable_path(bin_dir, name).is_file()
}

/// The names of every shim in `bin_dir`, in name order.
pub(crate) fn native_shims(bin_dir: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(bin_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut names = Vec::new();
    for entry in entries {
        let file_name = entry?.file_name();
        let Some(name) = file_name.to_str().and_then(native_shim_name) else {
            continue;
        };
        if is_safe_bin_name(name) {
            names.push(name.to_string());
        }
    }
    names.sort();
    Ok(names)
}

/// The files a shim `name` occupies: its executable and its sidecar.
pub(crate) fn native_shim_paths(bin_dir: &Path, name: &str) -> [PathBuf; 2] {
    [executable_path(bin_dir, name), target_file_path(bin_dir, name)]
}

/// Republish every shim in `bin_dir` from `source`, migrating legacy
/// shims first. A recorded shim whose executable is missing is restored; a
/// bin dir without shims stays without them.
pub(crate) fn refresh_native_shims(source: &Path, bin_dir: &Path) -> io::Result<()> {
    migrate_legacy_shims_from(source, bin_dir)?;
    for name in native_shims(bin_dir)? {
        let executable = executable_path(bin_dir, &name);
        publish_executable(source, &executable)
            .map_err(|error| failed_replacement(&executable, &error))?;
    }
    Ok(())
}

fn failed_replacement(executable: &Path, error: &io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("replace {}: {error}", executable.display()))
}

/// The shims in `bin_dir` that [`refresh_native_shims`] would change, in name
/// order: those whose executable is not `source`, and legacy shims.
pub(crate) fn outdated_shims(source: &Path, bin_dir: &Path) -> io::Result<Vec<String>> {
    let mut outdated = Vec::new();
    for name in native_shims(bin_dir)? {
        if !is_published_from(source, &executable_path(bin_dir, &name))? {
            outdated.push(name);
        }
    }
    outdated.extend(legacy_shims(bin_dir)?.into_iter().map(|(name, _)| name));
    outdated.sort();
    outdated.dedup();
    Ok(outdated)
}

/// Whether `executable` is a link or an executable copy of `source`.
#[cfg(not(target_os = "wasi"))]
fn is_published_from(source: &Path, executable: &Path) -> io::Result<bool> {
    let published = match fs::metadata(executable) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if !published.is_file() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if published.permissions().mode() & 0o111 == 0 {
            return Ok(false);
        }
    }
    if same_file::is_same_file(source, executable)? {
        return Ok(true);
    }
    if published.len() != fs::metadata(source)?.len() {
        return Ok(false);
    }
    Ok(fs::read(source)? == fs::read(executable)?)
}

pub(crate) fn migrate_legacy_shims(bin_dir: &Path) -> io::Result<()> {
    migrate_legacy_shims_from(&pnpm_executor::current_executable()?, bin_dir)
}

/// Turn every legacy shim into a native shim, then drop the
/// `.pnpm-shim-v1` executable the legacy shims dispatch through.
pub(crate) fn migrate_legacy_shims_from(source: &Path, bin_dir: &Path) -> io::Result<()> {
    for (name, target) in legacy_shims(bin_dir)? {
        install_native_shim_from(source, bin_dir, &name, &target)
            .map_err(|error| failed_replacement(&executable_path(bin_dir, &name), &error))?;
    }
    let dispatcher =
        bin_dir.join(format!("{LEGACY_DISPATCHER_NAME}{}", std::env::consts::EXE_SUFFIX));
    // The dispatcher may still be executing on behalf of a shim launched
    // before the migration, which Windows reports as a sharing violation;
    // the next migration pass removes it.
    let _ = fs::remove_file(dispatcher);
    Ok(())
}

/// Every legacy shim in `bin_dir`, with its target.
fn legacy_shims(bin_dir: &Path) -> io::Result<Vec<(String, ShimTarget)>> {
    let entries = match fs::read_dir(bin_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut shims = Vec::new();
    for entry in entries {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str().filter(|name| is_safe_bin_name(name)) else {
            continue;
        };
        if let Some(target) = legacy_shim_target(&entry.path())? {
            shims.push((name.to_string(), target));
        }
    }
    Ok(shims)
}

pub(crate) fn is_legacy_context_aware_shim(path: &Path) -> bool {
    legacy_shim_target(path).is_ok_and(|target| target.is_some())
}

/// The target of the legacy shim at `path`, `None` for anything that is
/// not one. Only the shell flavor carries the markers; the
/// Windows `.cmd` and `.ps1` siblings are removed with it.
fn legacy_shim_target(path: &Path) -> io::Result<Option<ShimTarget>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    // A shell shim is a few hundred bytes; the native shims and other
    // executables in the bin dir are ruled out by size without a read.
    if !metadata.is_file() || metadata.len() > MAX_LEGACY_SHIM_BYTES {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(MAX_LEGACY_SHIM_BYTES).read_to_end(&mut bytes)?;
    if !bytes.starts_with(b"#!") {
        return Ok(None);
    }
    let body = String::from_utf8_lossy(&bytes);
    if !body
        .lines()
        .any(|line| line == LEGACY_CONTEXT_AWARE_MARKER)
    {
        return Ok(None);
    }
    let target = body
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(LEGACY_TARGET_MARKER))
        .and_then(ShimTarget::from_legacy_marker);
    Ok(target)
}

/// Serve a legacy shim's `--shim` invocation. A valid invocation identifies a
/// shim beside the executing dispatcher. Migration is best-effort and does not
/// prevent dispatch.
pub(super) fn dispatch_legacy_shim(rest: &[OsString]) -> i32 {
    let Some((name, shim, target, args)) = parse_legacy_shim_argv(rest) else {
        report_shim_error(&miette::miette!(
            "malformed --shim invocation. Usage: pnpm --shim <name> <shim> <target> -- [args...]",
        ));
        return 1;
    };
    let Some(bin_dir) = executing_dispatcher_bin_dir(shim) else {
        let shim_display = shim.display();
        report_shim_error(&miette::miette!(
            "the legacy shim path {} is not beside the executing dispatcher",
            shim_display,
        ));
        return 1;
    };
    try_migrate_legacy_shims(&bin_dir);
    let settings = trusted_shim_settings();
    let invocation = super::ShimInvocation { name, bin_dir: &bin_dir, target: &target };
    dispatch_target(&invocation, args, &settings.shims, &settings.state_dir)
}

fn executing_dispatcher_bin_dir(shim: &Path) -> Option<PathBuf> {
    let supplied_bin_dir = shim
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())?;
    let dispatcher = pnpm_executor::current_executable().ok()?;
    let dispatcher_name = format!("{LEGACY_DISPATCHER_NAME}{}", std::env::consts::EXE_SUFFIX);
    if dispatcher.file_name() != Some(OsStr::new(&dispatcher_name)) {
        return None;
    }
    let bin_dir = dispatcher.parent()?.to_path_buf();
    same_file::is_same_file(supplied_bin_dir, &bin_dir).unwrap_or(false).then_some(bin_dir)
}

fn try_migrate_legacy_shims(bin_dir: &Path) {
    let lock = match try_acquire_global_bin_lock(bin_dir) {
        Ok(Some(lock)) => lock,
        Ok(None) => return,
        Err(error) => {
            report_shim_error(&error);
            return;
        }
    };
    if let Err(error) = migrate_legacy_shims(bin_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("cannot migrate the global shims in {}", bin_dir.display()))
    {
        report_shim_error(&error);
    }
    drop(lock);
}

fn report_shim_error(error: &miette::Report) {
    pnpm_diagnostics::eprintln!("pnpm: {error:?}");
}

/// Split the machine-generated tail of a `--shim` invocation into the bin
/// name, the shim's own path, its global target, and the forwarded
/// arguments. The target slot carries what the shim's trailer would:
/// a path, or `pkg:<package>` for a target-less shim.
fn parse_legacy_shim_argv(rest: &[OsString]) -> Option<(&str, &Path, ShimTarget, &[OsString])> {
    let [name, shim, target, separator, args @ ..] = rest else {
        return None;
    };
    if separator != "--" {
        return None;
    }
    let name = name.to_str().filter(|name| is_safe_bin_name(name))?;
    let target = match target.to_str() {
        Some(target) => ShimTarget::from_legacy_marker(target)?,
        None => ShimTarget::Installed(PathBuf::from(target)),
    };
    Some((name, Path::new(shim), target, args))
}

/// The native-shim half of [`super::ShimLaunch`]: what the executing
/// binary's name and sidecar say about this launch, read exactly once.
pub(super) enum NativeLaunch {
    /// Not a shim launch; run the CLI.
    Cli,
    /// Dispatch to the recorded global target.
    Dispatch { name: String, bin_dir: PathBuf, target: ShimTarget },
    /// The launch names a shim whose target cannot be used. The message is
    /// already formatted for stderr; dispatch prints it and exits 1.
    Broken(String),
}

/// Read the sidecar beside the executing binary once. An unreadable target
/// still dispatches (to an error), so only the absence of a target file
/// means this is pnpm itself.
pub(super) fn resolve_native_launch() -> NativeLaunch {
    let Some(executable) = pnpm_executor::current_executable().ok() else {
        return NativeLaunch::Cli;
    };
    let Some(file_name) = executable.file_name() else {
        return NativeLaunch::Cli;
    };
    let Some(name) = shim_name(file_name) else {
        return NativeLaunch::Cli;
    };
    let Some(bin_dir) = executable.parent().map(Path::to_path_buf) else {
        return NativeLaunch::Cli;
    };
    let target = match native_shim_target(&bin_dir, &name) {
        Ok(Some(target)) => target,
        Ok(None) => return NativeLaunch::Cli,
        Err(error) => {
            return NativeLaunch::Broken(format!(
                "pnpm: cannot read the global target of the {name} shim: {error}",
            ));
        }
    };
    if let ShimTarget::Installed(path) = &target
        && is_shim_path(path, &executable)
    {
        return NativeLaunch::Broken(format!(
            "pnpm: the global target of the {name} shim points back at the shim",
        ));
    }
    NativeLaunch::Dispatch { name, bin_dir, target }
}

/// Whether running `target` would launch `shim` again. A hard link of the
/// shim elsewhere does not: launched under its own path it finds no
/// sidecar and runs the CLI. pnpm's own shim and the `pnpm` bin of its
/// global package are often hard links of one file.
fn is_shim_path(target: &Path, shim: &Path) -> bool {
    // The file identity check is the cheap filter on the launch path; only
    // the same file can be the shim.
    if !same_file::is_same_file(target, shim).unwrap_or(false) {
        return false;
    }
    match (dunce::canonicalize(target), dunce::canonicalize(shim)) {
        (Ok(target), Ok(shim)) => target == shim,
        _ => false,
    }
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn restore_native_shim_target(target_file: &Path, previous: Option<&[u8]>) -> io::Result<()> {
    match previous {
        Some(bytes) => pnpm_fs::write_atomic(target_file, bytes),
        None => remove_if_exists(target_file),
    }
}

/// The error of a failed publication. When the target could not be restored
/// either, `previous_shim` is removed so that it cannot run the new target.
fn failed_native_shim_publish(
    publish_error: io::Error,
    restore_result: io::Result<()>,
    previous_shim: Option<&Path>,
) -> io::Error {
    let Err(restore_error) = restore_result else {
        return publish_error;
    };
    let rollback = match previous_shim.map(remove_if_exists) {
        None => format!("could not remove the new shim target: {restore_error}"),
        Some(Ok(())) => format!(
            "could not restore the previous shim target: {restore_error}; removed the previous shim executable",
        ),
        Some(Err(remove_error)) => format!(
            "could not restore the previous shim target: {restore_error}; could not remove the previous shim executable: {remove_error}",
        ),
    };
    io::Error::new(publish_error.kind(), format!("{publish_error}; {rollback}"))
}

#[cfg(windows)]
fn shim_name(file_name: &OsStr) -> Option<String> {
    let file_name = file_name.to_str()?;
    let name = file_name.get(..file_name.len().checked_sub(4)?)?;
    file_name[name.len()..].eq_ignore_ascii_case(".exe").then(|| name.to_string())
}

#[cfg(not(windows))]
fn shim_name(file_name: &OsStr) -> Option<String> {
    Some(file_name.to_str()?.to_string())
}

#[cfg(any(target_os = "wasi", test))]
mod wasm_shim;

#[cfg(test)]
mod tests;
