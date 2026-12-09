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
    path::Path,
};

use crate::shim_dispatch::{
    finish_retirement,
    retire_executables,
    serves_pnpm_shims,
};

/// Link the installed engine's bins into the global bin directory and
/// record its cache-keyed hash symlink (so `pnpm ls -g` and `store prune`
/// see it), replacing the group of the engine it switched from.
pub(super) fn link_into_global_bin(
    config: &Config,
    installed: &install_pnpm::InstallPnpmResult,
    version: &str,
) -> miette::Result<Option<String>> {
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
    let aliases = vec![installed.package_name.to_string()];
    let cache_hash = create_global_cache_key(&aliases, &registries_for_cache_key(config));
    let hash_link = get_hash_link(&global_pkg_dir, &cache_hash);
    let slot_names = pnpm_slots
        .iter()
        .map(ToString::to_string)
        .collect();
    // A failure puts pnpm's commands back on the engine the global package
    // still links.
    let linked = crate::cli_args::global::replace_bin_slots(&global_bin, &slot_names, || {
        refresh_global_shims(&global_bin, installed, version)?;
        link_pnpm_commands(installed, &global_bin, version, &pnpm_slots)?;
        register_install_dir(&installed.install_dir, &hash_link)
    });
    let leftover_backup = finish_retirement(retired, linked)?;
    unlink_replaced_engine_groups(&global_pkg_dir, &cache_hash)?;
    Ok(leftover_backup)
}

/// Point `hash_link` at `install_dir`. Replacing a link removes it before
/// creating the new one, so a failure puts back the install it registered.
fn register_install_dir(install_dir: &Path, hash_link: &Path) -> miette::Result<()> {
    let registered = fs::read_link(hash_link).ok();
    let Err(error) = force_symlink_dir(install_dir, hash_link)
        .map(drop)
        .into_diagnostic()
        .wrap_err("link the global pnpm install directory")
    else {
        return Ok(());
    };
    let Some(registered) = registered else {
        return Err(error);
    };
    match force_symlink_dir(&registered, hash_link) {
        Ok(_) => Err(error),
        Err(restore_error) => Err(error.wrap_err(format!(
            "the previous pnpm at {} is no longer registered as a global package: {restore_error}",
            registered.display(),
        ))),
    }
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
