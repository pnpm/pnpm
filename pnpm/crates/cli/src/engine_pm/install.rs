//! Install a registry-published package-manager engine into the shared
//! global virtual store.
//!
//! The engine lands in `<store>/links/...` (shared across invocations and,
//! unlike `self-update`, not registered in the global packages directory,
//! so `pnpm ls -g` does not see it). A genuine download has its registry
//! signature checked before the engine runs; where no signature can be
//! obtained and the release was resolved through the user's own trusted
//! configuration, the install proceeds on the lockfile's integrity pin
//! with a warning (see [`crate::cli_args::self_update::verify_engine`]).
//! Native target installs have their platform binary linked, and the
//! package bins are linked into a `bin/` directory the caller prepends to
//! `PATH`.
//!
//! The slot is entered only under its [`crate::slot_lock`]. When another
//! process holds that lock, the engine is installed into a
//! [`PrivateInstall`] of this process's own instead, and runs from there.

pub(crate) use env_lockfile::EngineEnvRoot;

use crate::{
    cli_args::{
        pre_command::warn_unfiltered,
        reporter::SkippedDownloads,
        self_update::{
            install_pnpm::{
                build_engine_base_config,
                link_exe_platform_binary,
                package_dir,
                run_install,
                shared_engine_slot_config,
            },
            verify_engine::{
                EngineToVerify,
                PlatformBinaries,
                verify_engine_identity,
            },
        },
    },
    config_deps,
    engine_pm::{
        channel::{
            EnginePackages,
            PackageManager,
        },
        error::EngineError,
        provision::engine_bin,
    },
};
use miette::{
    Context,
    IntoDiagnostic,
};
use pnpm_cmd_shim::{
    Host as CmdShimHost,
    LinkBinsOptions,
    PackageBinSource,
    link_bins_of_packages,
};
use pnpm_config::Config;
use pnpm_deps_restorer::materialization_plan::probe_engine_name;
use pnpm_env_installer::{
    RecordedEntries,
    read_resolved_package_manager,
};
use pnpm_lockfile::{
    EnvLockfile,
    PackageKey,
};
use pnpm_package_manager::{
    AllowBuildPolicy,
    VirtualStoreLayout,
};
use pnpm_package_manifest::parse_manifest;
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
    Reporter,
};
use pnpm_store_dir::{
    PrivateInstall,
    SlotInUse,
    StoreDir,
    use_slot,
};
use serde_json::Value;
use std::{
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// An engine installed and ready to run.
pub(crate) struct InstalledEngine {
    /// The directory holding the engine's linked bins.
    pub(crate) bin_dir: PathBuf,
    /// The host's native binary, for an engine that ships one.
    pub(crate) native_binary: Option<PathBuf>,
    /// The private directory the engine was installed into when its shared
    /// slot was held. It is removed when dropped, and the engine runs from
    /// it, so it lives for as long as the engine may run.
    pub(crate) private_install: Option<PrivateInstall>,
    /// Keeps the engine's global-virtual-store slot from `pnpm store prune`
    /// while the engine may run.
    pub(crate) slot_in_use: Option<SlotInUse>,
}

impl InstalledEngine {
    /// The executable that runs `pm` itself. A native binary runs directly:
    /// on POSIX its bin is a shell script that forks several more processes
    /// before it reaches the binary, on every run.
    pub(crate) fn program(&self, pm: PackageManager) -> miette::Result<PathBuf> {
        let name = pm.name();
        let dir = || self.bin_dir.display().to_string();
        self.native_binary
            .clone()
            .or_else(|| engine_bin(&self.bin_dir, name))
            .ok_or_else(|| EngineError::MissingEngineBin { name, dir: dir() }.into())
    }
}

/// Install the `pm` engine for `version` into the global virtual store, or
/// privately when its slot is held, and return where its bins are linked.
///
/// `spec` is the user's bare specifier (a version, range, or dist-tag) and
/// `version` the exact version it resolved to. A project's env lockfile
/// records `spec`. The global one belongs to a single version, so it records
/// that instead. `recorded_entries` and `frozen_lockfile` are the
/// [`resolve_package_manager_integrities`] arguments of the same name; only
/// a caller whose `env_record` is the project itself passes the latter,
/// since a global env lockfile is not what `--frozen-lockfile` freezes.
///
/// [`resolve_package_manager_integrities`]: pnpm_env_installer::resolve_package_manager_integrities
pub(crate) async fn install_engine_to_store<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    pm: PackageManager,
    env_record: &EngineEnvRoot,
    spec: &str,
    version: &str,
    frozen_lockfile: bool,
    recorded_entries: RecordedEntries,
) -> miette::Result<InstalledEngine> {
    let packages = registry_engine_packages(pm, version)?;
    let (env_root, spec) = match env_record {
        EngineEnvRoot::Global => (&global_engine_env_root(config, pm, version)?, version),
        EngineEnvRoot::Project(env_root) => (env_root, spec),
    };
    let config = package_manager_engine_config(config)?.leak();
    // Before the lock, so a recorded engine waits for no other process. The
    // file is replaced atomically.
    let recorded = match recorded_entries {
        RecordedEntries::Reuse => {
            read_resolved_package_manager(env_root, packages.pinned, spec, version)
                .map_err(miette::Report::new)
                .wrap_err("read the recorded package manager dependencies")?
        }
        RecordedEntries::Resync => None,
    };
    let env = if let Some(env) = recorded {
        env
    } else {
        fs::create_dir_all(env_root)
            .into_diagnostic()
            .wrap_err_with(|| {
                format!("create the package-manager env directory at {}", env_root.display())
            })?;
        let _lock = package_manager_env_lock::<Reporter>(config, env_root).await?;
        // Reads the env lockfile again: the wait may have been for a process
        // that recorded this very version.
        config_deps::sync_engine_dependencies(
            config,
            env_root,
            packages.pinned,
            spec,
            version,
            frozen_lockfile,
            recorded_entries,
        )
        .await?
    };
    let global_record = (*env_record == EngineEnvRoot::Global).then_some(env_root.as_path());
    install_engine_from_env_with_config::<Reporter>(config, pm, &env, version, global_record).await
}

pub(crate) async fn install_engine_from_env<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    pm: PackageManager,
    env: &EnvLockfile,
    version: &str,
) -> miette::Result<InstalledEngine> {
    let config = package_manager_engine_config(config)?.leak();
    install_engine_from_env_with_config::<Reporter>(config, pm, env, version, None).await
}

/// The packages that make up `pm` at `version`. Errors for an engine that
/// ships as a platform archive instead of npm packages, the binary
/// channels never reach this installer.
fn registry_engine_packages(pm: PackageManager, version: &str) -> miette::Result<EnginePackages> {
    let name = pm.name();
    pm.engine_packages(version)
        .ok_or_else(|| {
            EngineError::NotRegistryPublished { name, version: version.to_string() }.into()
        })
}

/// `global_record` is the directory `env` was read from when that is the
/// global record of `version`, which an install that disproves it removes.
async fn install_engine_from_env_with_config<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    pm: PackageManager,
    env: &EnvLockfile,
    version: &str,
    global_record: Option<&Path>,
) -> miette::Result<InstalledEngine> {
    let package = registry_engine_packages(pm, version)?;
    if let Some(engine) = installed_engine(config, env, package, version)? {
        return Ok(engine);
    }
    let _store_lock = config.store_dir
        .lock_for_use(warn_unfiltered)
        .wrap_err("lock the package-manager engine store")?;
    let engine = install_missing_engine::<Reporter>(config, pm, env, version, package)
        .await
        .inspect_err(|error| {
            if let Some(env_root) = global_record
                && disproves_record(error)
            {
                forget_global_record(config, env_root, env);
            }
        })?;
    hold_engine(config, engine)
}

/// The engine, when it is already in its slot with its bins linked. It needs
/// neither the signature check nor the install, so it does not wait for the
/// prune of another store.
fn installed_engine(
    config: &Config,
    env: &EnvLockfile,
    package: EnginePackages,
    version: &str,
) -> miette::Result<Option<InstalledEngine>> {
    let _store_lock = config.store_dir
        .lock_for_slot_lookup(warn_unfiltered)
        .wrap_err("lock the package-manager engine store")?;
    linked_engine_bins(config, env, package, version)
        .map(|engine| hold_engine(config, engine))
        .transpose()
}

/// Hold the slot that `engine` runs from. The caller holds a store lock, so
/// a prune cannot remove the slot between finding it and holding it.
fn hold_engine(config: &Config, engine: InstalledEngine) -> miette::Result<InstalledEngine> {
    // A frozen store records no use, as it does for `crate:` tool builds.
    if engine.private_install.is_some() || config.frozen_store {
        return Ok(engine);
    }
    let slot_in_use = engine.bin_dir
        .parent()
        .map(hold_engine_slot)
        .transpose()?
        .flatten();
    Ok(InstalledEngine { slot_in_use, ..engine })
}

/// Hold the engine's slot so `pnpm store prune` keeps it. `None` when the
/// engine store is read-only: nothing can prune it then.
fn hold_engine_slot(slot: &Path) -> miette::Result<Option<SlotInUse>> {
    match use_slot(slot) {
        Ok(slot_in_use) => Ok(Some(slot_in_use)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::ReadOnlyFilesystem | io::ErrorKind::PermissionDenied,
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error)
            .into_diagnostic()
            .wrap_err_with(|| format!("mark {} as in use", slot.display())),
    }
}

async fn install_missing_engine<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    pm: PackageManager,
    env: &EnvLockfile,
    version: &str,
    package: EnginePackages,
) -> miette::Result<InstalledEngine> {
    // A task runner that pins `packageManager` spawns many `pnpm run`
    // children at once, all of which reach this point together on a cold
    // cache; without the lock, one clears the slot out from under another
    // and the loser dies looking for a binary that no longer exists.
    let lock = engine_install_lock::<Reporter>(config, package.wrapper, version);
    // The wait may have been for a process that installed the very engine
    // we want, so ask the cache again before paying for the download. A slot
    // whose bins are missing or were linked by another pnpm is relinked here,
    // under the lock, since other processes may be running the engine from it.
    if lock.is_some() {
        if let Some(engine) = linked_engine_bins(config, env, package, version) {
            return Ok(engine);
        }
        // A slot that cannot be linked, such as one an earlier install left
        // without the host's native binary, is reinstalled below.
        if let Some(slot) = populated_engine_slot(config, env, package, version)
            && let Ok(engine) =
                link_engine_bins(&slot, package.wrapper, package.links_native_binary)
        {
            return Ok(engine);
        }
    }

    verify_registry_engine::<Reporter>(config, pm, env, version, package).await?;

    match lock {
        Some(_lock) => install_engine_into_slot::<Reporter>(config, pm, version, package).await,
        None => install_engine_privately::<Reporter>(config, pm, version, package).await,
    }
}

/// Install the engine into its slot in the global virtual store, under the
/// slot lock, and return it linked.
async fn install_engine_into_slot<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    pm: PackageManager,
    version: &str,
    package: EnginePackages,
) -> miette::Result<InstalledEngine> {
    let package_name = package.wrapper;
    // Install into a throwaway directory with the global virtual store
    // enabled, so the engine itself materializes in `<store>/links/...`
    // and the temp directory holds only symlinks into it.
    let tmp_install_dir =
        config.store_dir.unique_tmp_dir(&format!("{}-engine-{version}", pm.name()));
    fs::create_dir_all(&tmp_install_dir)
        .into_diagnostic()
        .wrap_err("create the temporary package manager install directory")?;
    let install = async {
        let slot = Box::pin(run_install::<Reporter>(
            config,
            &tmp_install_dir,
            package_name,
            version,
            // The engine runs on this host, whatever platforms the project installs for.
            None,
            Some(package.pinned),
        ))
        .await
        .and_then(|()| resolve_slot(&tmp_install_dir, package_name));
        // The temp directory held only symlinks into the GVS, so removing it
        // does not touch the installed engine. Refuse to recurse through a
        // symlink at the temp path as defense-in-depth (even though the store
        // is within pnpm's trust domain) mirroring the guard `patch-commit`
        // applies before its own `remove_dir_all`.
        let _ = remove_dir_if_not_symlink(&tmp_install_dir);
        slot
    };
    install_then_link(install, |slot| {
        link_engine_bins(&slot, package_name, package.links_native_binary)
    })
    .await
}

/// Install the engine into a private directory of this process's own,
/// self-contained rather than linked into the global virtual store, for
/// when another process holds the slot lock.
async fn install_engine_privately<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    pm: PackageManager,
    version: &str,
    package: EnginePackages,
) -> miette::Result<InstalledEngine> {
    let private_install = config.store_dir
        .create_private_install(&format!("{}-{version}", pm.name()))
        .map_err(miette::Report::new)
        .wrap_err("create the private package manager install directory")?;
    let install = Box::pin(run_install::<Reporter>(
        config,
        private_install.dir(),
        package.wrapper,
        version,
        // The engine runs on this host, whatever platforms the project installs for.
        None,
        None,
    ));
    let engine = install_then_link(install, |()| {
        link_engine_bins(private_install.dir(), package.wrapper, package.links_native_binary)
    })
    .await?;
    Ok(InstalledEngine { private_install: Some(private_install), ..engine })
}

/// Run an engine `install`, then `link` what it installed. The host's platform
/// binary is an optional dependency, which the install skips when its download
/// fails, so only the link reports it missing: its error names those downloads.
async fn install_then_link<Installed>(
    install: impl Future<Output = miette::Result<Installed>>,
    link: impl FnOnce(Installed) -> miette::Result<InstalledEngine>,
) -> miette::Result<InstalledEngine> {
    let skipped_downloads = SkippedDownloads::capture();
    let installed = install.await?;
    link(installed).map_err(|error| skipped_downloads.explain(error))
}

/// Remove the package manager versions that no pnpm ran since the last
/// prune, and the private installs no process holds. `pnpm store prune`
/// sweeps another store, so this one is swept here.
pub(crate) fn prune_package_manager_store(config: &Config) -> miette::Result<()> {
    let Some(global_pkg_dir) = &config.global_pkg_dir else {
        return Ok(());
    };
    // An older pnpm, which does not mark slots, may have started this
    // process from one.
    let running: Vec<PathBuf> = std::env::current_exe().into_iter().collect();
    let removed = StoreDir::new(package_manager_engine_store_root(global_pkg_dir))
        .prune_slots_unused_since_last_prune(&running)
        .map_err(miette::Report::new)
        .wrap_err("prune the package manager store")?;
    if removed > 0 {
        pnpm_diagnostics::eprintln!(
            "Removed {removed} package{} from the package manager store",
            if removed == 1 { "" } else { "s" },
        );
    }
    Ok(())
}

/// Build the engine [`Config`] from scratch, retargeted at the shared engine
/// store so project-scoped settings cannot alter the engine install or its
/// slot path.
fn package_manager_engine_config(config: &Config) -> miette::Result<Config> {
    let global_pkg_dir = config.global_pkg_dir.as_ref().ok_or(EngineError::NoGlobalDir)?;
    let store_dir = StoreDir::new(package_manager_engine_store_root(global_pkg_dir));
    let mut engine_config = build_engine_base_config(config, store_dir);
    engine_config.symlinked_lockfile_target_dirs.clone_from(&config.symlinked_lockfile_target_dirs);
    Ok(engine_config)
}

fn package_manager_engine_store_root(global_pkg_dir: &Path) -> PathBuf {
    package_manager_home(global_pkg_dir).join("package-manager-store")
}

/// The pnpm home directory, derived from the versioned global packages
/// directory (`<home>/global/<version>`) it contains.
fn package_manager_home(global_pkg_dir: &Path) -> &Path {
    global_pkg_dir
        .parent()
        .and_then(Path::parent)
        .unwrap_or(global_pkg_dir)
}

/// Link the engine installed under `install_root` (its global-virtual-store
/// slot or a private install directory) for running: the host's native
/// binary into the wrapper when the engine ships one (replicating the
/// wrapper's preinstall, which the install skips), and the wrapper's bins
/// into `<install_root>/bin`.
fn link_engine_bins(
    install_root: &Path,
    package_name: &str,
    links_native_binary: bool,
) -> miette::Result<InstalledEngine> {
    let pkg_dir = package_dir(install_root, package_name);
    let bin_dir = install_root.join("bin");
    let native_binary = links_native_binary
        .then(|| link_exe_platform_binary(install_root, package_name))
        .transpose()?;
    link_bins(&pkg_dir, &bin_dir)?;
    linked_bins::mark_current(&bin_dir)
        .into_diagnostic()
        .wrap_err("record the linked package manager bins")?;
    Ok(InstalledEngine { bin_dir, native_binary, private_install: None, slot_in_use: None })
}

/// The global-virtual-store slot the selected engine wrapper resolves to, or `None`
/// when it can't be derived (e.g. the engine snapshot is missing or the
/// allow-build policy fails to compile). Drives only the cache-hit
/// short-circuit, so `None` is a safe "treat as a miss".
fn compute_engine_slot(
    config: &Config,
    env: &EnvLockfile,
    packages: EnginePackages,
    version: &str,
) -> Option<PathBuf> {
    let wanted: PackageKey = format!("{}@{version}", packages.wrapper).parse().ok()?;
    let key = env.snapshots
        .keys()
        .find(|key| key.without_peer() == wanted)?
        .clone();

    let cfg = shared_engine_slot_config(config, packages.pinned);
    let policy = AllowBuildPolicy::from_config(&cfg).ok()?;
    let engine = probe_engine_name();
    let layout = VirtualStoreLayout::new(
        &cfg,
        engine.as_deref(),
        Some(&env.snapshots),
        Some(&env.packages),
        Some(&policy),
        // No lockfile directory: this lockfile only ever holds the engine
        // packages and their registry dependencies, and the install that
        // materializes the slot runs from a throwaway directory that
        // differs on every run.
        None,
    );
    Some(layout.slot_dir(&key))
}

/// Derive the engine's GVS slot from the install's own wrapper symlink. This
/// is the ground truth after an install, independent of any hash
/// recomputation.
///
/// Errors when the wrapper is a real directory inside `install_dir` rather
/// than a symlink into the store: `install_dir` is thrown away right after,
/// so a slot naming it would be gone before the engine is linked.
fn resolve_slot(install_dir: &Path, package_name: &str) -> miette::Result<PathBuf> {
    let link = package_dir(install_dir, package_name);
    let real = fs::canonicalize(&link)
        .into_diagnostic()
        .wrap_err_with(|| format!("resolve the installed {package_name} at {}", link.display()))?;
    let install_real = fs::canonicalize(install_dir)
        .into_diagnostic()
        .wrap_err_with(|| {
            format!("resolve the temporary install directory at {}", install_dir.display())
        })?;
    if real.starts_with(&install_real) {
        let real_display = real.display();
        return Err(miette::miette!(
            "the installed {package_name} at {real_display} did not materialize in the global virtual store"
        ));
    }
    // The slot becomes a bin directory on PATH, where a `\\?\` path breaks
    // the `..` in the `.cmd` shims.
    slot_from_package_dir(&real, package_name)
        .map(|slot| dunce::simplified(&slot).to_path_buf())
        .ok_or_else(|| {
            miette::miette!("could not locate the {package_name} global-virtual-store slot")
        })
}

pub(crate) fn slot_from_package_dir(package_dir: &Path, package_name: &str) -> Option<PathBuf> {
    let mut slot = package_dir;
    for _ in package_name.split('/') {
        slot = slot.parent()?;
    }
    slot.parent().map(Path::to_path_buf)
}

/// Link the wrapper's declared bins into `bin_dir` after the engine
/// install.
fn link_bins(pkg_dir: &Path, bin_dir: &Path) -> miette::Result<()> {
    let manifest_path = pkg_dir.join("package.json");
    let text = fs::read_to_string(&manifest_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("read {}", manifest_path.display()))?;
    let manifest: Value = parse_manifest(&text)
        .into_diagnostic()
        .wrap_err_with(|| format!("parse {}", manifest_path.display()))?;
    let source = PackageBinSource::new(pkg_dir.to_path_buf(), Arc::new(manifest));
    let options = LinkBinsOptions { force: true, ..LinkBinsOptions::default() };
    link_bins_of_packages::<CmdShimHost>(&[source], bin_dir, &options)
        .map_err(miette::Report::new)
        .wrap_err("link the package manager bins")
}

/// Remove `path` and its contents, refusing to recurse through a symlink
/// at `path` itself. A missing path is success. Mirrors the symlink guard
/// `patch-commit` applies before `remove_dir_all`.
fn remove_dir_if_not_symlink(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "temporary directory must not be a symbolic link",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

mod env_lockfile;

mod linked_bins;

mod locks;
use env_lockfile::{
    disproves_record,
    forget_global_record,
    global_engine_env_root,
};
use linked_bins::{
    linked_engine_bins,
    populated_engine_slot,
};
use locks::{
    engine_install_lock,
    package_manager_env_lock,
};

#[cfg(test)]
mod tests;

async fn verify_registry_engine<Reporter: self::Reporter>(
    config: &Config,
    pm: PackageManager,
    env: &EnvLockfile,
    version: &str,
    package: EnginePackages,
) -> miette::Result<()> {
    let label = format!("{}@{version}", pm.name());
    let engine = EngineToVerify {
        label: &label,
        package: package.wrapper,
        version,
        platform_binaries: if package.links_native_binary {
            PlatformBinaries::PnpmExe
        } else {
            PlatformBinaries::None
        },
    };
    if let Some(warning) = verify_engine_identity(env, &engine, config).await
        .map_err(miette::Report::new)
        .wrap_err("verify the package manager identity")?
    {
        Reporter::emit(&LogEvent::Pnpm(PnpmLog {
            level: LogLevel::Warn,
            message: warning,
            prefix: String::new(),
        }));
    }

    Ok(())
}
