use super::{
    failed_native_shim_publish,
    install_native_shim_from,
    refresh_native_shims,
};
use pnpm_cmd_shim::{
    ShimTarget,
    native_shim_executable_path,
};
use std::{
    fs,
    io,
};

#[test]
fn failed_target_restore_removes_the_previous_shim_executable() {
    let root = tempfile::tempdir().unwrap();
    let executable = root.path().join("tool");
    fs::write(&executable, "previous shim").unwrap();

    let error = failed_native_shim_publish(
        io::Error::other("publishing the new shim failed"),
        Err(io::Error::other("restoring the previous target failed")),
        &executable,
    );

    assert!(!executable.exists());
    assert!(error.to_string().contains("publishing the new shim failed"));
    assert!(error.to_string().contains("restoring the previous target failed"));
}

#[test]
fn failed_shim_removal_is_reported_when_target_restore_fails() {
    let root = tempfile::tempdir().unwrap();
    let executable = root.path().join("tool");
    fs::create_dir(&executable).unwrap();

    let error = failed_native_shim_publish(
        io::Error::other("publishing the new shim failed"),
        Err(io::Error::other("restoring the previous target failed")),
        &executable,
    );

    assert!(executable.is_dir());
    assert!(error.to_string().contains("could not remove the previous shim executable"));
}

#[cfg(windows)]
#[test]
fn refresh_leaves_recorded_direct_bin_executables_unchanged() {
    use pnpm_cmd_shim::write_native_shim_target;

    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("pnpm.exe");
    fs::write(&source, "new pnpm executable").unwrap();
    let bin_dir = root.path().join("bin");
    fs::create_dir(&bin_dir).unwrap();
    let executable = native_shim_executable_path(&bin_dir, "tool");
    fs::write(&executable, "direct package executable").unwrap();
    fs::write(bin_dir.join(".pnpm-exe-link-v1-tool"), "").unwrap();
    write_native_shim_target(
        &bin_dir,
        "tool",
        &ShimTarget::Executable(root.path().join("package/tool.exe")),
    )
    .unwrap();

    refresh_native_shims(&source, &bin_dir).unwrap();

    assert_eq!(fs::read(executable).unwrap(), b"direct package executable");
}

#[cfg(windows)]
#[test]
fn refresh_updates_pnpm_backed_executable_with_launcher_siblings() {
    use pnpm_cmd_shim::write_native_shim_target;

    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("pnpm.exe");
    fs::write(&source, "new pnpm executable").unwrap();
    let bin_dir = root.path().join("bin");
    fs::create_dir(&bin_dir).unwrap();
    let executable = native_shim_executable_path(&bin_dir, "tool");
    fs::write(&executable, "old pnpm executable").unwrap();
    fs::write(bin_dir.join("tool.cmd"), "command shim").unwrap();
    write_native_shim_target(
        &bin_dir,
        "tool",
        &ShimTarget::Executable(root.path().join("package/tool.exe")),
    )
    .unwrap();

    refresh_native_shims(&source, &bin_dir).unwrap();

    assert_eq!(fs::read(executable).unwrap(), b"new pnpm executable");
}

#[cfg(windows)]
#[test]
fn refresh_updates_a_shim_installed_over_a_direct_bin_executable() {
    let root = tempfile::tempdir().unwrap();
    let old_source = root.path().join("old-pnpm.exe");
    fs::write(&old_source, "old pnpm executable").unwrap();
    let source = root.path().join("pnpm.exe");
    fs::write(&source, "new pnpm executable").unwrap();
    let bin_dir = root.path().join("bin");
    fs::create_dir(&bin_dir).unwrap();
    let executable = native_shim_executable_path(&bin_dir, "tool");
    fs::write(&executable, "direct package executable").unwrap();
    let link_record = bin_dir.join(".pnpm-exe-link-v1-tool");
    fs::write(&link_record, "").unwrap();
    let target = ShimTarget::Installed(root.path().join("package/tool.js"));
    install_native_shim_from(&old_source, &bin_dir, "tool", &target).unwrap();
    assert!(!link_record.exists());

    refresh_native_shims(&source, &bin_dir).unwrap();

    assert_eq!(fs::read(executable).unwrap(), b"new pnpm executable");
}

#[test]
fn a_failed_refresh_names_the_shim() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("pnpm");
    fs::write(&source, "pnpm executable").unwrap();
    let bin_dir = root.path().join("bin");
    let target = ShimTarget::Installed(root.path().join("package/tool.js"));
    install_native_shim_from(&source, &bin_dir, "tool", &target).unwrap();

    let error = refresh_native_shims(&root.path().join("missing-pnpm"), &bin_dir).unwrap_err();

    let executable = native_shim_executable_path(&bin_dir, "tool");
    assert!(
        error
            .to_string()
            .contains(&executable.display().to_string()),
    );
}
