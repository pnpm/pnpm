use super::{
    cmd_shim,
    pnpm_may_take_slot,
    pnpm_shim_engine,
    remove_pnpm_shims,
    serves_pnpm_shims,
};
use crate::shim_dispatch::ShimTarget;
use pnpm_cmd_shim::{
    read_native_shim_target,
    write_native_shim_target,
};
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};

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

/// A package directory holding `executable` with `contents`, under the
/// package name `package`.
fn package_with(dir: &Path, package: &str, executable: &str, contents: &[u8]) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("package.json"), format!(r#"{{"name":"{package}"}}"#)).unwrap();
    let executable = dir.join(executable);
    fs::write(&executable, contents).unwrap();
    executable
}

#[test]
fn only_a_native_executable_of_pnpm_takes_the_pnpm_shim_shortcut() {
    let dir = tempfile::tempdir().unwrap();
    let native = package_with(&dir.path().join("native"), "pnpm", "pnpm", b"\x7fELF and the rest");
    let renamed = package_with(
        &dir.path().join("renamed"),
        "pnpm",
        "pnpm-linux-x64",
        b"\x7fELF and the rest",
    );
    let script = package_with(&dir.path().join("script"), "pnpm", "pnpm", b"#!/bin/sh\n");
    let foreign = package_with(&dir.path().join("foreign"), "pn", "pn", b"\x7fELF and the rest");

    let native_target = ShimTarget::Installed(native.clone());
    let renamed_target = ShimTarget::Installed(renamed.clone());
    assert_eq!(pnpm_shim_engine("pnx", &native_target), Some(native.as_path()));
    assert_eq!(pnpm_shim_engine("pnx", &renamed_target), Some(renamed.as_path()));
    assert_eq!(pnpm_shim_engine("tsc", &native_target), None);
    assert_eq!(pnpm_shim_engine("pnpm", &ShimTarget::Installed(script)), None);
    assert_eq!(pnpm_shim_engine("pn", &ShimTarget::Installed(foreign)), None);
}

#[test]
fn pnpm_takes_only_slots_that_are_free_or_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join("bin");
    let engine = package_with(&dir.path().join("engine"), "pnpm", "pnpm", b"\x7fELF");
    let other = package_with(&dir.path().join("other"), "pn", "cli.js", b"");
    write_native_shim_target(&bin_dir, "pnpm", &ShimTarget::Installed(engine)).unwrap();
    write_native_shim_target(&bin_dir, "pn", &ShimTarget::Installed(other)).unwrap();

    assert!(pnpm_may_take_slot(&bin_dir, "pnpm"));
    assert!(!pnpm_may_take_slot(&bin_dir, "pn"));
    assert!(pnpm_may_take_slot(&bin_dir, "pnx"));
}

#[test]
fn only_pnpm_13_and_the_running_pnpm_serve_the_pnpm_shims() {
    assert!(!serves_pnpm_shims("12.4.0"));
    assert!(!serves_pnpm_shims("not a version"));
    assert!(serves_pnpm_shims("13.0.0"));
    assert!(serves_pnpm_shims(pnpm_config::PNPM_VERSION));
}
