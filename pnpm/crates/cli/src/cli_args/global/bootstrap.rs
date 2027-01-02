//! Opt-in `PNPM_HOME` setup for global installs whose bin directory is not on
//! the current `PATH`.

use crate::{
    path_env::{
        prepend_dirs_to_path,
        set_command_path,
    },
    process::{
        Command,
        Stdio,
    },
};
use pnpm_config::{
    EnvVarOs,
    Host,
};
use pnpm_executor::current_pnpm_exe;
use std::{
    fs,
    path::Path,
};

const AUTO_SETUP_GUARD: &str = "PNPM_AUTO_SETUP_ACTIVE";

/// Whether the user asked pnpm to run `pnpm setup` automatically for an
/// off-path global install.
pub(super) fn auto_setup_enabled() -> bool {
    auto_setup_enabled_with::<Host>()
}

pub(super) fn auto_setup_enabled_with<Sys: EnvVarOs>() -> bool {
    Sys::var_os("PNPM_AUTO_SETUP").is_some_and(|value| value == "1")
        && Sys::var_os(AUTO_SETUP_GUARD).is_none()
}

/// Run the current pnpm executable with `setup` for the resolved pnpm home,
/// using the same home and bin directory as the global install.
pub(super) fn setup_global_pnpm(
    pnpm_home: Option<&Path>,
    global_bin_dir: &Path,
) -> Result<(), String> {
    let Some(pnpm_home) = pnpm_home else {
        return Err(
            r#"Cannot run "pnpm setup" automatically because the pnpm home directory is unknown."#
                .to_string(),
        );
    };
    let pnpm_bin_dir = pnpm_home.join("bin");
    let same_bin_dir =
        global_bin_dir == pnpm_bin_dir || same_file_exists(global_bin_dir, &pnpm_bin_dir)?;
    if !same_bin_dir {
        return Err(format!(
            r#"Skipped automatic setup because the global bin directory "{}" is not the pnpm home bin directory "{}". Add the global bin directory to PATH manually."#,
            global_bin_dir.display(),
            pnpm_bin_dir.display(),
        ));
    }
    if has_global_pnpm(pnpm_home, global_bin_dir) {
        return Ok(());
    }
    create_pnpm_home(pnpm_home)?;
    run_setup(pnpm_home, global_bin_dir)
}

fn same_file_exists(global_bin_dir: &Path, pnpm_bin_dir: &Path) -> Result<bool, String> {
    match same_file::is_same_file(global_bin_dir, pnpm_bin_dir) {
        Ok(same) => Ok(same),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!(
            r#"Failed to compare the global bin directory "{}" with the pnpm home bin directory "{}": {error}"#,
            global_bin_dir.display(),
            pnpm_bin_dir.display(),
        )),
    }
}

fn create_pnpm_home(pnpm_home: &Path) -> Result<(), String> {
    fs::create_dir_all(pnpm_home)
        .map_err(|error| {
            format!("Failed to create the pnpm home directory {}: {error}", pnpm_home.display())
        })
}

fn run_setup(pnpm_home: &Path, global_bin_dir: &Path) -> Result<(), String> {
    let exe = current_pnpm_exe()
        .map_err(|error| format!("Failed to locate the running pnpm executable: {error}"))?;
    let mut command = Command::new(exe);
    // The `pm` prefix forces the built-in setup so a project `setup` script
    // cannot run during automatic setup.
    command.arg("pm");
    command.arg("setup");
    command.env("PNPM_HOME", pnpm_home);
    command.env(AUTO_SETUP_GUARD, "1");
    command.stdout(Stdio::null());
    command.stderr(Stdio::piped());
    let path = prepend_dirs_to_path(&[global_bin_dir.to_path_buf()])
        .map_err(|error| format!(r#"Failed to build PATH for "pnpm setup": {error}"#))?;
    set_command_path(&mut command, &path);
    let output = command
        .output()
        .map_err(|error| format!(r#"Failed to run "pnpm setup": {error}"#))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    let detail = if stderr.is_empty() { String::new() } else { format!(": {stderr}") };
    Err(format!(r#""pnpm setup" exited with {}{detail}"#, output.status))
}

fn has_global_pnpm(pnpm_home: &Path, global_bin_dir: &Path) -> bool {
    let pnpm_bin = pnpm_home.join("bin");
    ["pnpm", "pnpm.exe", "pnpm.cmd"]
        .into_iter()
        .any(|name| {
            binary_exists(global_bin_dir, name)
                || binary_exists(pnpm_home, name)
                || binary_exists(&pnpm_bin, name)
        })
}

fn binary_exists(dir: &Path, name: &str) -> bool {
    dir.join(name).exists()
}
