use super::{
    SelfUpdateError,
    install_pnpm,
};
use miette::{
    Context,
    IntoDiagnostic,
};
use pnpm_cmd_shim::{
    Host as CmdShimHost,
    LinkBinsOptions,
    link_bins_of_packages_with_excludes,
};
use pnpm_config::Config;
use pnpm_fs::{
    force_symlink_dir,
    remove_symlink_dir,
};
use pnpm_global::{
    create_global_cache_key,
    get_hash_link,
    read_installed_packages,
    scan_global_packages,
};
use std::{
    collections::HashSet,
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

const RETIRED_EXECUTABLE_SUFFIX: &str = ".retired";

/// Link the installed engine's bins into the global bin directory and
/// record its cache-keyed hash symlink (so `pnpm ls -g` and `store prune`
/// see it), replacing the group of the engine it switched from.
pub(super) fn link_into_global_bin(
    config: &Config,
    installed: &install_pnpm::InstallPnpmResult,
    version: &str,
) -> miette::Result<()> {
    let global_bin = config.global_bin.clone().ok_or(SelfUpdateError::NoGlobalDir)?;
    let global_pkg_dir = config.global_pkg_dir.clone().ok_or(SelfUpdateError::NoGlobalDir)?;
    let _global_bin_lock = crate::cli_args::global_bin_lock::acquire_global_bin_lock(&global_bin)?;

    // A shim of another package under one of pnpm's names stays as it is.
    let pnpm_slots: Vec<&str> = crate::shim_dispatch::PNPM_SHIM_NAMES
        .into_iter()
        .filter(|name| crate::shim_dispatch::pnpm_may_take_slot(&global_bin, name))
        .collect();
    // The update may run from one of these, as a shim waiting for the engine.
    let retired =
        if cfg!(windows) { retire_executables(&global_bin, &pnpm_slots)? } else { Vec::new() };
    let kept = match SlotFiles::keep(&global_bin, &pnpm_slots) {
        Ok(kept) => kept,
        Err(error) => return Err(restore_retired(retired, error)),
    };
    let aliases = vec![installed.package_name.to_string()];
    let cache_hash = create_global_cache_key(&aliases, &registries_for_cache_key(config));
    let hash_link = get_hash_link(&global_pkg_dir, &cache_hash);
    let linked = refresh_global_shims(&global_bin, installed, version)
        .and_then(|()| link_pnpm_commands(installed, &global_bin, version, &pnpm_slots))
        .and_then(|()| register_install_dir(&installed.install_dir, &hash_link));
    finish_retirement(retired, kept.finish(linked))?;
    unlink_replaced_engine_groups(&global_pkg_dir, &cache_hash)
}

/// Point `hash_link` at `install_dir`. Replacing a link removes it before
/// creating the new one, so a failure puts back the install it registered.
fn register_install_dir(install_dir: &Path, hash_link: &Path) -> miette::Result<()> {
    let registered = fs::read_link(hash_link).ok();
    force_symlink_dir(install_dir, hash_link)
        .map(drop)
        .inspect_err(|_| {
            if let Some(registered) = &registered {
                let _ = force_symlink_dir(registered, hash_link);
            }
        })
        .into_diagnostic()
        .wrap_err("link the global pnpm install directory")
}

pub(super) const LEGACY_HOME_DIR_WARNING: &str = "Detected a pnpm v10 installation layout at \
    PNPM_HOME. The pnpm shims there now point to the new version, but pnpm expects bins in \
    PNPM_HOME/bin. Run \"pnpm setup\" to add PNPM_HOME/bin to your PATH.";

/// pnpm v10 put the standalone executable straight into `PNPM_HOME` and that
/// directory on PATH, while an update links into `PNPM_HOME/bin`. Replace
/// that executable, or the shims an earlier update replaced it with, with
/// shims of the updated pnpm, so PATH reaches the update. Returns whether
/// `pnpm_home_dir` had that layout.
pub(super) fn link_into_legacy_home_dir(
    pnpm_home_dir: &Path,
    installed: &install_pnpm::InstallPnpmResult,
) -> miette::Result<bool> {
    // The lock would create a missing PNPM_HOME.
    if !pnpm_home_dir.is_dir() {
        return Ok(false);
    }
    let _lock = crate::cli_args::global_bin_lock::acquire_global_bin_lock(pnpm_home_dir)?;
    if crate::shim_dispatch::native_shim_is_installed(pnpm_home_dir, "pnpm") {
        return Ok(false);
    }
    let retired = retire_executables(pnpm_home_dir, &["pnpm"])?;
    if retired.is_empty() && !has_legacy_home_dir_shim(pnpm_home_dir) {
        return Ok(false);
    }
    finish_retirement(retired, link_pnpm_bins(installed, pnpm_home_dir))?;
    Ok(true)
}

/// A `pnpm` shim whose target is gone is a leftover, not a layout PATH
/// still uses (pnpm/pnpm#12496). Only the POSIX shim names its target, so
/// `pnpm.cmd` counts when that one is absent.
fn has_legacy_home_dir_shim(pnpm_home_dir: &Path) -> bool {
    match fs::read_to_string(pnpm_home_dir.join("pnpm")) {
        Ok(content) => content
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix("# cmd-shim-target="))
            .is_none_or(|target| pnpm_home_dir.join(target).exists()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            pnpm_home_dir.join("pnpm.cmd").is_file()
        }
        Err(_) => true,
    }
}

/// Link the commands of the pnpm in `installed` into the global bin
/// directory: native shims for a pnpm that serves them, the package's own
/// bins for an older one.
fn link_pnpm_commands(
    installed: &install_pnpm::InstallPnpmResult,
    global_bin: &Path,
    version: &str,
    pnpm_slots: &[&str],
) -> miette::Result<()> {
    if serves_pnpm_shims(version) {
        let executable =
            install_pnpm::pnpm_executable_path(&installed.install_dir, installed.package_name);
        return crate::shim_dispatch::link_pnpm_shims(
            global_bin,
            &executable,
            pnpm_slots.iter().copied(),
        )
        .into_diagnostic()
        .wrap_err("link the pnpm shims");
    }
    crate::shim_dispatch::remove_pnpm_shims(global_bin)
        .into_diagnostic()
        .wrap_err("remove the pnpm shims")?;
    link_pnpm_bins(installed, global_bin)
}

/// Whether pnpm `version` handles a launch through its own shims, which
/// first shipped in pnpm 13.
fn serves_pnpm_shims(version: &str) -> bool {
    node_semver::Version::parse(version).is_ok_and(|version| version.major >= 13)
}

fn link_pnpm_bins(
    installed: &install_pnpm::InstallPnpmResult,
    bin_dir: &Path,
) -> miette::Result<()> {
    let pkgs = read_installed_packages(&installed.install_dir);
    link_bins_of_packages_with_excludes::<CmdShimHost>(
        &pkgs,
        bin_dir,
        &HashSet::new(),
        &LinkBinsOptions::default(),
    )
    .map_err(miette::Report::new)
    .wrap_err_with(|| format!("link the updated pnpm bins into {}", bin_dir.display()))
}

/// A `<name>.exe` renamed out of the way of the shims being linked. Windows
/// refuses to replace or delete an executable while it runs but lets it be
/// renamed. A standalone `pnpm.exe` left on PATH would also keep running the
/// old version, since Windows prefers it over `pnpm.cmd`.
#[derive(Debug)]
pub(super) struct RetiredExecutable {
    executable: PathBuf,
    retired: PathBuf,
}

/// The files of pnpm's command slots as an update found them, so a failed
/// update leaves each slot running the engine it ran before, which is the
/// one the global package still links. A `<name>.exe` is a
/// [`RetiredExecutable`].
#[derive(Debug)]
pub(super) struct SlotFiles {
    copies: Vec<RetiredExecutable>,
    /// Each symlink, with its target.
    links: Vec<(PathBuf, PathBuf)>,
    absent: Vec<PathBuf>,
}

impl SlotFiles {
    /// Copy aside the files of each of `names` in `dir` that an update
    /// replaces, and note the ones it may add.
    pub(super) fn keep(dir: &Path, names: &[&str]) -> miette::Result<Self> {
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
            self.links.push((path, target));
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
    pub(super) fn finish(self, linked: miette::Result<()>) -> miette::Result<()> {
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
        for (path, target) in self.links {
            if let Err(link_error) = restore_symlink(&path, &target) {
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

/// Put the link at `path` back to `target`, unless it still points there.
fn restore_symlink(path: &Path, target: &Path) -> io::Result<()> {
    if fs::read_link(path).is_ok_and(|current| current == target) {
        return Ok(());
    }
    remove_if_exists(path)?;
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, path);
    #[cfg(windows)]
    return if target.is_dir() {
        std::os::windows::fs::symlink_dir(target, path)
    } else {
        std::os::windows::fs::symlink_file(target, path)
    };
    #[cfg(not(any(unix, windows)))]
    return Err(io::Error::from(io::ErrorKind::Unsupported));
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
pub(super) fn retire_executables(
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
pub(super) fn finish_retirement(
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
fn restore_retired(retired: Vec<RetiredExecutable>, mut error: miette::Report) -> miette::Report {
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

/// Unlink every other group that holds nothing but a pnpm engine. The engine
/// switched from may be installed under the other alias, whose group the new
/// hash link does not overwrite (pnpm/pnpm#14709). The install directories are
/// left to [`pnpm_global::clean_orphaned_install_dirs`], as the running pnpm
/// may still execute from one of them.
fn unlink_replaced_engine_groups(global_pkg_dir: &Path, kept_hash: &str) -> miette::Result<()> {
    let groups =
        scan_global_packages(global_pkg_dir).into_diagnostic().wrap_err("scan global packages")?;
    for group in groups {
        if group.hash == kept_hash
            || !group.dependencies
                .iter()
                .all(|(alias, _)| install_pnpm::ENGINE_ALIASES.contains(&alias.as_str()))
        {
            continue;
        }
        let hash_link = get_hash_link(global_pkg_dir, &group.hash);
        remove_symlink_dir(&hash_link)
            .into_diagnostic()
            .wrap_err_with(|| format!("unlink the replaced pnpm at {}", hash_link.display()))?;
    }
    Ok(())
}

pub(super) fn refresh_global_shims(
    global_bin: &Path,
    installed: &install_pnpm::InstallPnpmResult,
    version: &str,
) -> miette::Result<()> {
    // Named native shims first shipped in pnpm 12.3. An older engine
    // cannot interpret their sidecars, so leave the working shim engine
    // in place when downgrading.
    if !node_semver::Version::parse(version)
        .is_ok_and(|version| (version.major, version.minor) >= (12, 3))
    {
        return Ok(());
    }
    let executable =
        install_pnpm::pnpm_executable_path(&installed.install_dir, installed.package_name);
    crate::shim_dispatch::refresh_native_shims(&executable, global_bin)
        .into_diagnostic()
        .wrap_err("refresh the global shims")
}

/// Build the registry map (`{ default, ...scoped }`) hashed into the
/// global cache key, from the trusted package-manager bootstrap registries,
/// never the repo-controlled project registries, so a project `.npmrc`
/// can't change the hash-symlink name (which would create duplicate global
/// `pnpm` groups that `find_global_package` resolves non-deterministically).
fn registries_for_cache_key(config: &Config) -> Vec<(String, String)> {
    let bootstrap = &config.package_manager_bootstrap;
    let mut registries = vec![("default".to_string(), bootstrap.registry.clone())];
    registries.extend(
        bootstrap.registries
            .iter()
            .map(|(key, value)| (key.clone(), value.clone())),
    );
    registries
}
