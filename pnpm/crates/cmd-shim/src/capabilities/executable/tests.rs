use super::{
    FsSetPermissions,
    ensure_executable,
    ensure_executable_bits,
};
use pnpm_fs::CopyPermissions as Permissions;
use std::{
    fs,
    io,
    os::unix::fs::PermissionsExt,
    path::Path,
};
use tempfile::tempdir;

/// Refuses every chmod, as the kernel does for a file another user owns.
struct DeniedPermissions;
impl FsSetPermissions for DeniedPermissions {
    fn set_permissions(_: &Path, _: Permissions) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    }
}

#[test]
fn executable_owned_by_another_user_does_not_require_chmod() {
    let tmp = tempdir().unwrap();
    let target = tmp.path().join("node_modules/foo/cli.js");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, "#!/usr/bin/env node\n").unwrap();
    for mode in [0o555, 0o755, 0o770] {
        Permissions::from_mode(mode).apply_to_path(&target).unwrap();
        ensure_executable_bits::<DeniedPermissions>(&target, None).unwrap();
    }
    Permissions::from_mode(0o660).apply_to_path(&target).unwrap();
    let error = ensure_executable_bits::<DeniedPermissions>(&target, None).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn shim_owned_by_another_user_does_not_require_chmod() {
    let tmp = tempdir().unwrap();
    let shim = tmp.path().join("node_modules/.bin/foo");
    fs::create_dir_all(shim.parent().unwrap()).unwrap();
    fs::write(&shim, "#!/bin/sh\n").unwrap();
    for mode in [0o755, 0o775] {
        Permissions::from_mode(mode).apply_to_path(&shim).unwrap();
        ensure_executable::<DeniedPermissions>(&shim).unwrap();
    }
}

#[test]
fn shim_missing_executable_bits_still_requires_chmod() {
    let tmp = tempdir().unwrap();
    let shim = tmp.path().join("node_modules/.bin/foo");
    fs::create_dir_all(shim.parent().unwrap()).unwrap();
    fs::write(&shim, "#!/bin/sh\n").unwrap();
    for mode in [0o644, 0o744] {
        Permissions::from_mode(mode).apply_to_path(&shim).unwrap();
        let error = ensure_executable::<DeniedPermissions>(&shim).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);

        ensure_executable::<crate::capabilities::Host>(&shim).unwrap();
        let mode = fs::metadata(&shim)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
    }
}

#[test]
fn world_writable_shim_still_requires_chmod() {
    let tmp = tempdir().unwrap();
    let shim = tmp.path().join("node_modules/.bin/foo");
    fs::create_dir_all(shim.parent().unwrap()).unwrap();
    fs::write(&shim, "#!/bin/sh\n").unwrap();
    Permissions::from_mode(0o777).apply_to_path(&shim).unwrap();
    let error = ensure_executable::<DeniedPermissions>(&shim).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);

    ensure_executable::<crate::capabilities::Host>(&shim).unwrap();
    let mode = fs::metadata(&shim)
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);
}

#[test]
fn asymmetric_umasks_mask_each_execute_bit_independently() {
    use pnpm_fs::file_mode::Umask;
    assert_eq!(super::target_execute_bits(Umask::from_mask(0o010)), 0o101);
    assert_eq!(super::target_execute_bits(Umask::from_mask(0o001)), 0o110);
}

#[test]
fn target_missing_executable_bits_has_bits_added() {
    let tmp = tempdir().unwrap();
    let target = tmp.path().join("node_modules/foo/cli.js");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, "#!/usr/bin/env node\n").unwrap();
    for initial_mode in [0o644, 0o744] {
        Permissions::from_mode(initial_mode).apply_to_path(&target).unwrap();
        ensure_executable_bits::<crate::capabilities::Host>(&target, None).unwrap();
        let mode = fs::metadata(&target)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(
            mode & 0o777,
            initial_mode | (0o111 & !pnpm_fs::file_mode::current_umask().mask()) | 0o100,
        );
    }
}

#[test]
fn target_in_the_installed_modules_dir_has_bits_added() {
    let tmp = tempdir().unwrap();
    let modules_dir = tmp.path().join("vendor");
    let installed = modules_dir.join("foo/cli.js");
    let elsewhere = tmp.path().join("tools/foo/cli.js");
    for target in [&installed, &elsewhere] {
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, "#!/usr/bin/env node\n").unwrap();
        Permissions::from_mode(0o644).apply_to_path(target).unwrap();
        ensure_executable_bits::<crate::capabilities::Host>(target, Some(&modules_dir)).unwrap();
    }
    let mode = |path: &Path| {
        fs::metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(
        mode(&installed),
        0o644 | (0o111 & !pnpm_fs::file_mode::current_umask().mask()) | 0o100,
    );
    assert_eq!(mode(&elsewhere), 0o644);
}
