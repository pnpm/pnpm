use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use pretty_assertions::assert_eq;
use std::{
    fs,
    path::Path,
    process::Command,
};

/// Run `pnpm setup` as a child of Nushell and return its stdout.
///
/// Setup installs the directory of the running executable, so the binary runs
/// from a directory of its own. The environment is cleared to keep setup away
/// from the developer's shell config and the CI job's GitHub Actions files.
fn run_setup_in_nushell(root: &Path, cwd: &Path, xdg_config_home: &Path) -> String {
    let bin_dir = root.join("standalone");
    fs::create_dir_all(&bin_dir).unwrap();
    let source = assert_cmd::cargo::cargo_bin("pnpm");
    let executable = bin_dir.join("pnpm");
    fs::hard_link(&source, &executable)
        .or_else(|_| fs::copy(&source, &executable).map(drop))
        .expect("place the pnpm binary in its own directory");

    let output = Command::new(&executable)
        .with_no_env()
        .with_current_dir(cwd)
        .with_env("PATH", "/usr/bin:/bin")
        .with_env("HOME", root.join("home"))
        .with_env("PNPM_HOME", root.join("pnpm-home"))
        .with_env("XDG_CONFIG_HOME", xdg_config_home)
        .with_env("NU_VERSION", "0.118.0")
        .with_args(["setup"])
        .assert()
        .success();
    String::from_utf8_lossy(&output.get_output().stdout).into_owned()
}

fn assert_nushell_block_written(root: &Path, env_file: &Path, stdout: &str) {
    eprintln!("STDOUT:\n{stdout}\n");
    let written = fs::read_to_string(env_file).expect("read env.nu");
    eprintln!("env.nu:\n{written}\n");
    assert_eq!(
        written,
        format!(
            "# pnpm\n$env.PNPM_HOME = \"{}\"\n$env.PATH = ($env.PATH | split row (char esep) | prepend ($env.PNPM_HOME | path join \"bin\") )\n# pnpm end\n",
            root.join("pnpm-home").display(),
        ),
    );
    assert!(stdout.contains(&format!(r#"source "{}""#, env_file.display())));
}

#[test]
#[cfg_attr(not(unix), ignore = "setup edits the registry on Windows")]
fn setup_writes_the_nushell_block_under_xdg_config_home() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let xdg_config_home = root.path().join("xdg-config");

    let stdout = run_setup_in_nushell(root.path(), &workspace, &xdg_config_home);

    assert_nushell_block_written(root.path(), &xdg_config_home.join("nushell/env.nu"), &stdout);
    drop(root);
}

#[test]
#[cfg_attr(not(unix), ignore = "setup edits the registry on Windows")]
fn setup_writes_the_nushell_block_under_the_platform_config_dir() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let config_dir =
        if cfg!(target_os = "macos") { "home/Library/Application Support" } else { "home/.config" };

    let stdout = run_setup_in_nushell(root.path(), &workspace, Path::new(""));

    let env_file = root
        .path()
        .join(config_dir)
        .join("nushell/env.nu");
    assert_nushell_block_written(root.path(), &env_file, &stdout);
    drop(root);
}

#[cfg(unix)]
#[test]
fn setup_updates_the_nushell_link_target_and_reports_the_shell_path() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let xdg_config_home = root.path().join("xdg-config");
    let env_file = xdg_config_home.join("nushell/env.nu");
    let target = root.path().join("managed-env");
    fs::create_dir_all(env_file.parent().unwrap()).unwrap();
    fs::write(&target, "# custom settings\n").unwrap();
    std::os::unix::fs::symlink(&target, &env_file).unwrap();

    let stdout = run_setup_in_nushell(root.path(), &workspace, &xdg_config_home);

    assert_eq!(fs::read_link(&env_file).unwrap(), target);
    let written = fs::read_to_string(&target).unwrap();
    eprintln!("STDOUT:\n{stdout}\n{written}");
    assert!(written.starts_with("# custom settings\n\n# pnpm\n$env.PNPM_HOME = "));
    assert!(written.ends_with("# pnpm end\n"));
    assert!(stdout.contains(&format!(r#"source "{}""#, env_file.display())));
}
