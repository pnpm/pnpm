#[cfg(test)]
mod tests;

use super::Host;
use pnpm_fs::CopyPermissions as Permissions;
use std::{
    fs,
    io,
    path::Path,
};

pub(super) trait FsSetPermissions {
    fn set_permissions(path: &Path, permissions: Permissions) -> io::Result<()>;
}

impl FsSetPermissions for Host {
    fn set_permissions(path: &Path, permissions: Permissions) -> io::Result<()> {
        permissions.apply_to_path(path)
    }
}

pub(super) fn ensure_executable<Sys: FsSetPermissions>(path: &Path) -> io::Result<()> {
    let mode = permission_bits(path)?;
    if is_executable_by_everyone(mode) && mode & 0o002 == 0 {
        return Ok(());
    }
    set_executable::<Sys>(path)
}

pub(super) fn set_executable<Sys: FsSetPermissions>(path: &Path) -> io::Result<()> {
    Sys::set_permissions(path, Permissions::from_mode(0o755))
}

pub(super) fn ensure_executable_bits<Sys: FsSetPermissions>(
    path: &Path,
    installed_modules_dir: Option<&Path>,
) -> io::Result<()> {
    let target = fs::canonicalize(path)?;
    let in_node_modules = target
        .ancestors()
        .skip(1)
        .any(|parent| {
            parent
                .file_name()
                .is_some_and(|name| name == "node_modules")
        });
    if !in_node_modules
        && !installed_modules_dir
            .map(fs::canonicalize)
            .and_then(Result::ok)
            .is_some_and(|dir| target.starts_with(dir))
    {
        return Ok(());
    }
    let mode = permission_bits(&target)?;
    let wanted = mode | target_execute_bits(pnpm_fs::file_mode::current_umask());
    if wanted == mode {
        return Ok(());
    }
    match Sys::set_permissions(&target, Permissions::from_mode(wanted)) {
        #[cfg(unix)]
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem,
            ) && pnpm_fs::can_execute(&target) =>
        {
            Ok(())
        }
        result => result,
    }
}

/// Keep the bin runnable by its owner without granting group or other access
/// that the install's umask excludes. The target can share its inode with the store.
fn target_execute_bits(umask: pnpm_fs::file_mode::Umask) -> u32 {
    0o100 | (0o011 & !umask.mask())
}

/// A file that passes needs no chmod. That is what lets an install reuse a
/// file another user owns: only the owner may chmod it, even to its current mode.
fn is_executable_by_everyone(mode: u32) -> bool {
    mode & 0o111 == 0o111
}

fn permission_bits(path: &Path) -> io::Result<u32> {
    // WASI metadata omits the bits, so only the host read reports them.
    #[cfg(not(target_os = "wasi"))]
    return fs::metadata(path).map(|metadata| Permissions::of_metadata(&metadata).mode());
    #[cfg(target_os = "wasi")]
    return pnpm_fs::copy_permissions(path).map(|permissions| permissions.mode());
}
