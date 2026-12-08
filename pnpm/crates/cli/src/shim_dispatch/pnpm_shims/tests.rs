use super::{
    ShimTarget,
    cmd_shim,
    pnpm_shim_engine,
    remove_pnpm_shims,
};
use pnpm_cmd_shim::{
    read_native_shim_target,
    write_native_shim_target,
};
use std::fs;

#[test]
fn the_cmd_sibling_ends_its_batch_and_runs_pnpx_as_dlx() {
    let dir = tempfile::tempdir().unwrap();
    let engine = dir
        .path()
        .join("engine")
        .join("pnpm.exe");

    let (path, pnpm) = cmd_shim(dir.path(), "pnpm", &engine);
    let (_, pnx) = cmd_shim(dir.path(), "pnx", &engine);

    assert_eq!(path, dir.path().join("pnpm.cmd"));
    assert!(pnpm.contains("@GOTO #_undefined_# 2>NUL || "), "{pnpm}");
    assert!(pnpm.contains(r#"pnpm.exe"  %*"#), "{pnpm}");
    assert!(pnx.contains(r#"pnpm.exe" dlx %*"#), "{pnx}");
}

/// A `pnpm.cmd` from pnpm 12.8 or older keeps its batch while pnpm runs, so
/// the sibling is laid out to end that batch where cmd.exe reads on.
#[test]
fn the_cmd_sibling_ends_the_batch_of_the_cmd_it_replaces() {
    let dir = tempfile::tempdir().unwrap();
    let engine = dir
        .path()
        .join("engine")
        .join("pnpm.exe");
    fs::write(dir.path().join("pnpm.cmd"), "@SETLOCAL\r\n@\"%~dp0\\old\\pnpm.exe\"  %*\r\n")
        .unwrap();

    let (_, body) = cmd_shim(dir.path(), "pnpm", &engine);

    assert!(body.starts_with("@GOTO :pnpm\r\n"), "{body}");
    assert!(body.contains("@EXIT /B %ERRORLEVEL%\r\n:pnpm\r\n"), "{body}");
}

#[test]
fn removing_the_pnpm_shims_keeps_a_shim_of_another_package() {
    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join("bin");
    let engine = dir.path().join("engine").join("pnpm");
    let other = dir.path().join("other").join("cli.js");
    write_native_shim_target(&bin_dir, "pnpm", &ShimTarget::Installed(engine)).unwrap();
    write_native_shim_target(&bin_dir, "pn", &ShimTarget::Installed(other.clone())).unwrap();

    remove_pnpm_shims(&bin_dir).unwrap();

    assert_eq!(read_native_shim_target(&bin_dir, "pnpm").unwrap(), None);
    assert_eq!(
        read_native_shim_target(&bin_dir, "pn").unwrap(),
        Some(ShimTarget::Installed(other)),
    );
}

#[test]
fn only_a_native_pnpm_takes_the_pnpm_shim_shortcut() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("script").join("pnpm");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(&script, "#!/bin/sh\n").unwrap();
    let native = dir.path().join("native").join("pnpm");
    fs::create_dir_all(native.parent().unwrap()).unwrap();
    fs::write(&native, b"\x7fELF and the rest").unwrap();

    let script_target = ShimTarget::Installed(script);
    let native_target = ShimTarget::Installed(native.clone());
    assert_eq!(pnpm_shim_engine("pnpm", &script_target), None);
    assert_eq!(pnpm_shim_engine("pnx", &native_target), Some(native.as_path()));
    assert_eq!(pnpm_shim_engine("tsc", &native_target), None);
}
