//! Windows refuses to replace or delete an executable while it runs but lets
//! it be renamed. A command that updates pnpm may run from one of pnpm's own
//! shims, as a shim waiting for the engine, so the `<name>.exe` of each
//! slot it publishes is renamed aside first.

use miette::{
    Context,
    IntoDiagnostic,
};
use std::{
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

const RETIRED_SUFFIX: &str = ".retired";
const REPLACED_MARK: &str = "-replaced";

/// A `<name>.exe` renamed out of the way of the shims being linked. A
/// standalone `pnpm.exe` left on PATH would also keep running the old
/// version, since Windows prefers it over `pnpm.cmd`.
#[derive(Debug)]
pub(crate) struct RetiredExecutable {
    executable: PathBuf,
    retired: PathBuf,
}

/// Move the `<name>.exe` of each of `names` in `dir` out of the way, first
/// removing the ones earlier commands retired.
pub(crate) fn retire_executables(
    dir: &Path,
    names: &[&str],
) -> miette::Result<Vec<RetiredExecutable>> {
    remove_retired_executables(dir, names)
        .into_diagnostic()
        .wrap_err_with(|| format!("remove retired pnpm executables from {}", dir.display()))?;
    let mut retired = Vec::new();
    for name in names {
        let executable = dir.join(format!("{name}.exe"));
        if !executable.is_file() {
            continue;
        }
        let moved_to = retired_path(&executable, "");
        if let Err(error) = fs::rename(&executable, &moved_to)
            .into_diagnostic()
            .wrap_err_with(|| {
                format!("move the old pnpm executable at {} aside", executable.display())
            })
        {
            return Err(restore_retired(retired, error));
        }
        retired.push(RetiredExecutable { executable, retired: moved_to });
    }
    Ok(retired)
}

/// Remove the `retired` executables once `linked` succeeded, or put them
/// back, so the directory keeps a working pnpm. One that is still running
/// stays until a later command removes it.
pub(crate) fn finish_retirement<Linked>(
    retired: Vec<RetiredExecutable>,
    linked: miette::Result<Linked>,
) -> miette::Result<Linked> {
    match linked {
        Ok(linked) => {
            discard_retired(retired)?;
            Ok(linked)
        }
        Err(error) => Err(restore_retired(retired, error)),
    }
}

/// Remove the `retired` executables, for a caller whose own backup puts the
/// old ones back. One that is still running stays until a later command
/// removes it.
pub(crate) fn discard_retired(retired: Vec<RetiredExecutable>) -> miette::Result<()> {
    for RetiredExecutable { retired, .. } in retired {
        remove_retired_executable(&retired)
            .into_diagnostic()
            .wrap_err_with(|| format!("remove the old pnpm executable at {}", retired.display()))?;
    }
    Ok(())
}

/// Put the `retired` executables back after `error`, adding to it each one
/// that cannot be restored. An executable published in the meantime is
/// renamed aside first, as it may be running too.
fn restore_retired(retired: Vec<RetiredExecutable>, mut error: miette::Report) -> miette::Report {
    for RetiredExecutable { executable, retired } in retired {
        let replaced = retired_path(&executable, REPLACED_MARK);
        match fs::rename(&executable, &replaced) {
            Ok(()) => {
                let _ = remove_retired_executable(&replaced);
            }
            Err(rename_error) if rename_error.kind() == io::ErrorKind::NotFound => {}
            Err(rename_error) => {
                error = error.wrap_err(format!(
                    "move the new pnpm executable at {} aside: {rename_error}",
                    executable.display(),
                ));
                continue;
            }
        }
        if let Err(restore_error) = fs::rename(&retired, &executable) {
            error = error.wrap_err(format!(
                "restore the old pnpm executable at {} from {}: {restore_error}",
                executable.display(),
                retired.display(),
            ));
        }
    }
    error
}

/// Where `executable` is renamed aside, beside it.
fn retired_path(executable: &Path, mark: &str) -> PathBuf {
    let file_name = executable
        .file_name()
        .expect("an executable has a name")
        .to_string_lossy();
    let process_id = pnpm_fs::process_id();
    executable.with_file_name(format!(".{file_name}.{process_id}{mark}{RETIRED_SUFFIX}"))
}

fn remove_retired_executables(dir: &Path, names: &[&str]) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let is_retired = entry
            .file_name()
            .to_str()
            .is_some_and(|file_name| names.iter().any(|name| is_retired_name(file_name, name)));
        if is_retired {
            remove_retired_executable(&entry.path())?;
        }
    }
    Ok(())
}

/// Whether `file_name` is `.<name>.exe.<pid>.retired`, or the same with
/// [`REPLACED_MARK`] after the process ID.
fn is_retired_name(file_name: &str, name: &str) -> bool {
    file_name
        .strip_suffix(RETIRED_SUFFIX)
        .and_then(|rest| rest.strip_prefix('.'))
        .and_then(|rest| rest.strip_prefix(name))
        .and_then(|rest| rest.strip_prefix(".exe."))
        .map(|rest| rest.strip_suffix(REPLACED_MARK).unwrap_or(rest))
        .is_some_and(|process_id| {
            !process_id.is_empty() && process_id.bytes().all(|byte| byte.is_ascii_digit())
        })
}

/// Windows reports a retired executable that is still running as access
/// denied, and one another process holds open as a sharing violation.
fn remove_retired_executable(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound
                    | io::ErrorKind::PermissionDenied
                    | io::ErrorKind::ResourceBusy,
            ) =>
        {
            Ok(())
        }
        result => result,
    }
}
