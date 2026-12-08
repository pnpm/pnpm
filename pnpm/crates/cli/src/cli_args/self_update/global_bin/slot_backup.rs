//! The files of pnpm's command slots kept aside while an update publishes
//! over them, to remove once it succeeds or put back when it fails.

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

const RETIRED_EXECUTABLE_SUFFIX: &str = ".retired";

/// A `<name>.exe` renamed out of the way of the shims being linked. Windows
/// refuses to replace or delete an executable while it runs but lets it be
/// renamed. A standalone `pnpm.exe` left on PATH would also keep running the
/// old version, since Windows prefers it over `pnpm.cmd`.
#[derive(Debug)]
pub(in crate::cli_args::self_update) struct RetiredExecutable {
    executable: PathBuf,
    retired: PathBuf,
}

/// The files of pnpm's command slots as an update found them, so a failed
/// update leaves each slot running the engine it ran before, which is the
/// one the global package still links. A `<name>.exe` is a
/// [`RetiredExecutable`].
#[derive(Debug)]
pub(in crate::cli_args::self_update) struct SlotFiles {
    copies: Vec<RetiredExecutable>,
    links: Vec<KeptLink>,
    absent: Vec<PathBuf>,
}

impl SlotFiles {
    /// Copy aside the files of each of `names` in `dir` that an update
    /// replaces, and note the ones it may add.
    pub(in crate::cli_args::self_update) fn keep(
        dir: &Path,
        names: &[&str],
    ) -> miette::Result<Self> {
        let mut kept = Self { copies: Vec::new(), links: Vec::new(), absent: Vec::new() };
        let paths = names.iter().flat_map(|name| slot_files(dir, name));
        match paths
            .into_iter()
            .try_for_each(|path| kept.keep_file(path))
        {
            Ok(()) => Ok(kept),
            Err(error) => Err(kept.restore(error)),
        }
    }

    fn keep_file(&mut self, path: PathBuf) -> miette::Result<()> {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.absent.push(path);
                return Ok(());
            }
            Err(error) => {
                let path = path.display();
                return Err(miette::miette!("inspect {path}: {error}"));
            }
        };
        if metadata.is_symlink() {
            let target = fs::read_link(&path)
                .into_diagnostic()
                .wrap_err_with(|| format!("read the link at {}", path.display()))?;
            self.links.push(KeptLink { path, target, file_type: metadata.file_type() });
            return Ok(());
        }
        if !metadata.is_file() {
            return Ok(());
        }
        let copy = retired_path(&path);
        keep_copy(&path, &copy)
            .into_diagnostic()
            .wrap_err_with(|| format!("keep a copy of {}", path.display()))?;
        self.copies.push(RetiredExecutable { executable: path, retired: copy });
        Ok(())
    }

    /// Drop the copies once `linked` succeeded, or put the slots back.
    pub(in crate::cli_args::self_update) fn finish(
        self,
        linked: miette::Result<()>,
    ) -> miette::Result<()> {
        match linked {
            Ok(()) => {
                for RetiredExecutable { retired, .. } in self.copies {
                    remove_retired_executable(&retired)
                        .into_diagnostic()
                        .wrap_err_with(|| format!("remove {}", retired.display()))?;
                }
                Ok(())
            }
            Err(error) => Err(self.restore(error)),
        }
    }

    fn restore(self, mut error: miette::Report) -> miette::Report {
        for path in self.absent {
            if let Err(remove_error) = remove_retired_executable(&path) {
                error = error.wrap_err(format!("remove {}: {remove_error}", path.display()));
            }
        }
        for link in self.links {
            let path = &link.path;
            if let Err(link_error) = restore_symlink(&link) {
                error =
                    error.wrap_err(format!("restore the link at {}: {link_error}", path.display()));
            }
        }
        restore_retired(self.copies, error)
    }
}

/// Keep the content of `path` at `copy`, in a file of its own: whatever
/// held that name is removed, never written through. An executable is hard
/// linked, as an update replaces or removes a slot file and never writes
/// into it.
fn keep_copy(path: &Path, copy: &Path) -> io::Result<()> {
    remove_if_exists(copy)?;
    if crate::shim_dispatch::is_native_executable(path) && fs::hard_link(path, copy).is_ok() {
        return Ok(());
    }
    let mut source = fs::File::open(path)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut kept = options.open(copy)?;
    io::copy(&mut source, &mut kept)?;
    kept.set_permissions(source.metadata()?.permissions())
}

/// A symlink in a slot, as an update found it.
#[derive(Debug)]
struct KeptLink {
    path: PathBuf,
    target: PathBuf,
    /// Says whether a Windows link points at a directory, as a relative
    /// `target` resolves against the bin directory, not the working one.
    file_type: fs::FileType,
}

/// Put the link back to its target, unless it still points there.
fn restore_symlink(link: &KeptLink) -> io::Result<()> {
    let KeptLink { path, target, file_type } = link;
    if fs::read_link(path).is_ok_and(|current| current == *target) {
        return Ok(());
    }
    remove_link(path)?;
    #[cfg(unix)]
    {
        let _ = file_type;
        std::os::unix::fs::symlink(target, path)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt as _;
        if file_type.is_symlink_dir() {
            std::os::windows::fs::symlink_dir(target, path)
        } else {
            std::os::windows::fs::symlink_file(target, path)
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file_type, target);
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

/// Remove the link at `path`, which Windows removes as a directory when it
/// points at one.
fn remove_link(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt as _;
        if fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink_dir()) {
            return fs::remove_dir(path);
        }
    }
    remove_if_exists(path)
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// The files that make up the command `name` in `dir`.
fn slot_files(dir: &Path, name: &str) -> [PathBuf; 5] {
    [
        dir.join(name),
        dir.join(format!("{name}.exe")),
        dir.join(format!("{name}.cmd")),
        dir.join(format!("{name}.ps1")),
        pnpm_cmd_shim::native_shim_target_path(dir, name),
    ]
}

/// Where `path` is kept aside, beside it.
fn retired_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .expect("a slot file has a name")
        .to_string_lossy();
    let process_id = pnpm_fs::process_id();
    path.with_file_name(format!(".{file_name}.{process_id}{RETIRED_EXECUTABLE_SUFFIX}"))
}

/// Move the `<name>.exe` of each of `names` in `dir` out of the way, first
/// removing the files earlier updates kept aside.
pub(in crate::cli_args::self_update) fn retire_executables(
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
        let moved_to = retired_path(&executable);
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

/// Remove the `retired` executables once the shims replacing them are linked,
/// or put them back when linking failed, so the directory keeps a working
/// pnpm. One that is still running stays until a later update removes it.
pub(in crate::cli_args::self_update) fn finish_retirement(
    retired: Vec<RetiredExecutable>,
    linked: miette::Result<()>,
) -> miette::Result<()> {
    match linked {
        Ok(()) => {
            for RetiredExecutable { retired, .. } in retired {
                remove_retired_executable(&retired)
                    .into_diagnostic()
                    .wrap_err_with(|| {
                        format!("remove the old pnpm executable at {}", retired.display())
                    })?;
            }
            Ok(())
        }
        Err(error) => Err(restore_retired(retired, error)),
    }
}

/// Put the `retired` executables back after `error`, adding to it each one
/// that cannot be restored.
pub(in crate::cli_args::self_update) fn restore_retired(
    retired: Vec<RetiredExecutable>,
    mut error: miette::Report,
) -> miette::Report {
    for RetiredExecutable { executable, retired } in retired {
        // A hard-linked copy renamed over another name of its own file
        // would stay beside it.
        let _ = remove_retired_executable(&executable);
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
            .is_some_and(|file_name| is_kept_slot_file(dir, names, file_name));
        if is_retired {
            remove_retired_executable(&entry.path())?;
        }
    }
    Ok(())
}

/// Whether `file_name` in `dir` is a slot file of one of `names` that an
/// update kept aside.
fn is_kept_slot_file(dir: &Path, names: &[&str], file_name: &str) -> bool {
    let Some(kept) = file_name.strip_suffix(RETIRED_EXECUTABLE_SUFFIX) else {
        return false;
    };
    names
        .iter()
        .flat_map(|name| slot_files(dir, name))
        .any(|path| {
            path.file_name()
                .is_some_and(|slot_file| is_kept_copy_of(kept, &slot_file.to_string_lossy()))
        })
}

/// Whether `kept`, a file name without its suffix, is `.<slot_file>.<pid>`.
fn is_kept_copy_of(kept: &str, slot_file: &str) -> bool {
    kept.strip_prefix('.')
        .and_then(|rest| rest.strip_prefix(slot_file))
        .and_then(|rest| rest.strip_prefix('.'))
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
