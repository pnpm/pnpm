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

/// A copy of the pnpm under test, named `file_stem`, in a `pnpm` package, as
/// the installed pnpm the shims run.
fn installed_pnpm(root: &TempDir, file_stem: &str) -> PathBuf {
    let package_dir = root.path().join("engine");
    fs::create_dir_all(&package_dir).unwrap();
    fs::write(package_dir.join("package.json"), r#"{"name":"pnpm"}"#).unwrap();
    let engine = package_dir.join(format!("{file_stem}{EXE_SUFFIX}"));
    fs::copy(assert_cmd::cargo::cargo_bin("pnpm"), &engine).unwrap();
    engine
}

#[test]
fn the_pnpm_and_pn_shims_run_the_installed_pnpm() {
    let root = TempDir::new().unwrap();
    let engine = installed_pnpm(&root, "pnpm");
    let expected = isolated(&engine, &root)
        .with_arg("--version")
        .output()
        .unwrap();

    for name in ["pnpm", "pn"] {
        let shim = install_pnpm_shim(&root.path().join("bin"), name, &engine);
        let output = isolated(&shim, &root)
            .with_arg("--version")
            .output()
            .unwrap();
        assert!(output.status.success(), "{name}: {output:?}");
        assert_eq!(output.stdout, expected.stdout, "{name}");
    }
}

#[test]
fn the_pnx_shims_run_the_installed_pnpm_as_dlx() {
    assert_pnx_shims_run_as_dlx("pnpm");
}

/// `pnpm setup` from a standalone executable that kept its download name.
#[test]
fn the_pnx_shims_run_a_renamed_pnpm_executable_as_dlx() {
    assert_pnx_shims_run_as_dlx("pnpm-linux-x64");
}

fn assert_pnx_shims_run_as_dlx(engine_file_stem: &str) {
    let root = TempDir::new().unwrap();
    let engine = installed_pnpm(&root, engine_file_stem);
    let via_dlx = isolated(&engine, &root)
        .with_args(["dlx", "--help"])
        .output()
        .unwrap();

    for name in ["pnpx", "pnx"] {
        let shim = install_pnpm_shim(&root.path().join("bin"), name, &engine);
        let via_shim = isolated(&shim, &root)
            .with_arg("--help")
            .output()
            .unwrap();
        assert!(via_shim.status.success(), "{name}: {via_shim:?}");
        assert_eq!(via_shim.stdout, via_dlx.stdout, "{name}");
    }
}
