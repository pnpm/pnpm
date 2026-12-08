//! Node.js installs that `pnpm runtime unset node -g` removes besides the
//! global `node` package: the `<PNPM_HOME>/nodejs/<version>` directories
//! that older pnpm versions created, and the links into them.
//!
//! A link is removed only when it points into a removed install. A link
//! that already dangles is kept, because it may belong to another tool.

use crate::shim_dispatch::{
    ShimTarget,
    native_shim_target,
    remove_native_shim,
};
use pnpm_cmd_shim::remove_bin as remove_cmd_shim;
use pnpm_global::{
    GlobalPackageInfo,
    is_global_install_subdir,
};
use std::{
    collections::HashSet,
    fs,
    io,
    path::Path,
};

/// Delete a global package's hash link and install directory, for when
/// there is no global bin directory to unlink its bins from.
pub(super) fn remove_global_node_install(
    global_pkg_dir: &Path,
    pkg: &GlobalPackageInfo,
) -> io::Result<()> {
    let hash_link = pnpm_global::get_hash_link(global_pkg_dir, &pkg.hash);
    ignore_not_found(pnpm_fs::remove_symlink_dir(&hash_link))?;
    if is_global_install_subdir(global_pkg_dir, &pkg.install_dir) {
        ignore_not_found(fs::remove_dir_all(&pkg.install_dir))?;
    }
    Ok(())
}

/// Remove every `<pnpm_home>/nodejs/<version>` directory and the
/// `nodejs_current` link into one. Records each removed version in
/// `removed_names`.
pub(super) fn remove_legacy_node_installs(
    pnpm_home: Option<&Path>,
    removed_names: &mut HashSet<String>,
) -> io::Result<bool> {
    let Some(pnpm_home) = pnpm_home else {
        return Ok(false);
    };
    let dir_removed = remove_legacy_nodejs_dir(&pnpm_home.join("nodejs"), removed_names)?;
    let link_removed = remove_nodejs_current(pnpm_home, removed_names)?;
    Ok(dir_removed || link_removed)
}

/// Remove the bins named `bin_names` from `global_bin_dir` when they point
/// into an install named in `removed_names`.
pub(super) fn remove_bin_links_to(
    global_bin_dir: &Path,
    bin_names: &[&str],
    removed_names: &HashSet<String>,
) -> io::Result<bool> {
    let mut removed = false;
    for &bin_name in bin_names {
        if remove_bin_link_to(global_bin_dir, bin_name, removed_names)? {
            removed = true;
        }
    }
    Ok(removed)
}

fn ignore_not_found(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn remove_legacy_nodejs_dir(
    nodejs_dir: &Path,
    removed_names: &mut HashSet<String>,
) -> io::Result<bool> {
    let entries = match fs::read_dir(nodejs_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    let mut removed = false;
    for entry in entries.flatten() {
        fs::remove_dir_all(entry.path())?;
        removed_names.insert(
            entry
                .file_name()
                .to_string_lossy()
                .into_owned(),
        );
        removed = true;
    }
    Ok(removed)
}

fn is_path_in_removed_names(target: &Path, removed_names: &HashSet<String>) -> bool {
    let target_str = target.to_string_lossy();
    removed_names
        .iter()
        .any(|name| {
            target_str
                .split(['/', '\\'])
                .any(|part| part == name)
        })
}

fn remove_nodejs_current(pnpm_home: &Path, removed_names: &HashSet<String>) -> io::Result<bool> {
    let nodejs_current = pnpm_home.join("nodejs_current");
    if !nodejs_current.is_symlink() {
        return Ok(false);
    }
    let points_to_removed = fs::read_link(&nodejs_current)
        .is_ok_and(|target| is_path_in_removed_names(&target, removed_names));
    if points_to_removed {
        pnpm_fs::remove_symlink_dir(&nodejs_current)?;
    }
    Ok(points_to_removed)
}

fn is_symlink_removed(bin_path: &Path, removed_names: &HashSet<String>) -> io::Result<bool> {
    if !bin_path.is_symlink() {
        return Ok(false);
    }
    Ok(is_path_in_removed_names(&fs::read_link(bin_path)?, removed_names))
}

fn is_native_shim_removed(
    global_bin_dir: &Path,
    bin_name: &str,
    removed_names: &HashSet<String>,
) -> io::Result<bool> {
    match native_shim_target(global_bin_dir, bin_name) {
        Ok(Some(ShimTarget::Installed(target))) => {
            Ok(is_path_in_removed_names(&target, removed_names))
        }
        Ok(
            None
            | Some(
                ShimTarget::Virtual(_) | ShimTarget::Executable(_) | ShimTarget::WithRustup { .. },
            ),
        ) => Ok(false),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

fn is_cmd_shim_removed(
    global_bin_dir: &Path,
    bin_name: &str,
    removed_names: &HashSet<String>,
) -> io::Result<bool> {
    for ext in [".cmd", ".ps1"] {
        let shim = global_bin_dir.join(format!("{bin_name}{ext}"));
        let content = match fs::read_to_string(&shim) {
            Ok(content) => content,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        let points_to_removed = content
            .split(['"', '\'', '\\', '/', ' ', '\t', '\r', '\n'])
            .any(|segment| removed_names.contains(segment));
        if points_to_removed {
            return Ok(true);
        }
    }
    Ok(false)
}

fn remove_bin_link_to(
    global_bin_dir: &Path,
    bin_name: &str,
    removed_names: &HashSet<String>,
) -> io::Result<bool> {
    let bin_path = global_bin_dir.join(bin_name);
    let should_remove = is_symlink_removed(&bin_path, removed_names)?
        || is_native_shim_removed(global_bin_dir, bin_name, removed_names)?
        || is_cmd_shim_removed(global_bin_dir, bin_name, removed_names)?;
    if !should_remove {
        return Ok(false);
    }
    remove_cmd_shim(&bin_path)?;
    remove_native_shim(global_bin_dir, bin_name)?;
    for ext in [".cmd", ".ps1"] {
        let shim = global_bin_dir.join(format!("{bin_name}{ext}"));
        if shim.exists() {
            fs::remove_file(&shim)?;
        }
    }
    if bin_path.exists() || bin_path.is_symlink() {
        fs::remove_file(&bin_path)?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests;
