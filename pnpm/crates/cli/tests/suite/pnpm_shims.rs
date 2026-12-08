//! pnpm's own shims: `pnpm`, `pn`, `pnpx`, and `pnx` in the global bin
//! directory are the pnpm executable under those names, with the installed
//! pnpm recorded beside them as the target.

use command_extra::CommandExtra;
use pnpm_cmd_shim::{
    ShimTarget,
    write_native_shim_target,
};
use pnpm_testing_utils_registry::command_env::CommandTestExt;
use std::{
    env::consts::EXE_SUFFIX,
    fs,
    path::{
        Path,
        PathBuf,
    },
    process::Command,
};
use tempfile::TempDir;

/// Publish the pnpm executable under test as the shim `name` in `bin_dir`,
/// with `engine` recorded as its target.
fn install_pnpm_shim(bin_dir: &Path, name: &str, engine: &Path) -> PathBuf {
    fs::create_dir_all(bin_dir).unwrap();
    let shim = bin_dir.join(format!("{name}{EXE_SUFFIX}"));
    fs::copy(assert_cmd::cargo::cargo_bin("pnpm"), &shim).unwrap();
    write_native_shim_target(bin_dir, name, &ShimTarget::Installed(engine.to_path_buf())).unwrap();
    shim
}

fn isolated(shim: &Path, root: &TempDir) -> Command {
    Command::new(shim)
        .without_ambient_pnpm_config()
        .with_current_dir(root.path())
        .with_env("PNPM_HOME", root.path().join("pnpm-home"))
        .with_env("XDG_STATE_HOME", root.path().join("state"))
        .with_env("XDG_CONFIG_HOME", root.path().join("config"))
}

/// A stand-in for the installed pnpm that prints the arguments it got, one
/// per line.
#[cfg(unix)]
fn argument_printing_engine(root: &TempDir) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let engine = root.path().join("engine").join("pnpm");
    fs::create_dir_all(engine.parent().unwrap()).unwrap();
    fs::write(&engine, "#!/bin/sh\nfor arg in \"$@\"; do echo \"$arg\"; done\n").unwrap();
    fs::set_permissions(&engine, fs::Permissions::from_mode(0o755)).unwrap();
    engine
}

#[cfg(unix)]
#[test]
fn the_pnpm_shim_hands_the_arguments_to_the_installed_pnpm_unchanged() {
    let root = TempDir::new().unwrap();
    let engine = argument_printing_engine(&root);
    let bin_dir = root.path().join("bin");

    for name in ["pnpm", "pn"] {
        let output = isolated(&install_pnpm_shim(&bin_dir, name, &engine), &root)
            .with_args(["--filter", "@scope/a^...", "run", "build"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{name}: {output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "--filter\n@scope/a^...\nrun\nbuild\n");
    }
}

#[cfg(unix)]
#[test]
fn the_pnx_shim_runs_the_installed_pnpm_as_dlx() {
    let root = TempDir::new().unwrap();
    let engine = argument_printing_engine(&root);
    let bin_dir = root.path().join("bin");

    for name in ["pnpx", "pnx"] {
        let output = isolated(&install_pnpm_shim(&bin_dir, name, &engine), &root)
            .with_args(["cowsay", "hi"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{name}: {output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "dlx\ncowsay\nhi\n");
    }
}

#[test]
fn the_pnx_shim_of_a_real_pnpm_prints_the_dlx_help() {
    let root = TempDir::new().unwrap();
    let engine = root
        .path()
        .join("engine")
        .join(format!("pnpm{EXE_SUFFIX}"));
    fs::create_dir_all(engine.parent().unwrap()).unwrap();
    fs::copy(assert_cmd::cargo::cargo_bin("pnpm"), &engine).unwrap();
    let pnx = install_pnpm_shim(&root.path().join("bin"), "pnx", &engine);

    let via_shim = isolated(&pnx, &root)
        .with_arg("--help")
        .output()
        .unwrap();
    let via_dlx = isolated(&engine, &root)
        .with_args(["dlx", "--help"])
        .output()
        .unwrap();

    assert!(via_shim.status.success(), "{via_shim:?}");
    assert_eq!(via_shim.stdout, via_dlx.stdout);
}
