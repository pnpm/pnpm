//! Silent `PNPM_HOME` bootstrap for global installs whose bin directory is
//! not on the current `PATH`.

use crate::process::{
    Command,
    Stdio,
};
use std::{
    ffi::OsString,
    fs,
    path::{
        Path,
        PathBuf,
    },
};

/// Repair an off-path global bin directory without emitting diagnostics.
///
/// The target follows `PNPM_HOME` when it is set and non-empty, otherwise
/// `XDG_STATE_HOME/pnpm`, then `~/.local/state/pnpm`. Failures are skipped so
/// a non-fatal setup problem never turns a successful install into an error.
pub(super) fn repair_off_path_global_bin() {
    let Some(pnpm_home) = resolve_pnpm_home(
        std::env::var_os("PNPM_HOME"),
        std::env::var_os("XDG_STATE_HOME"),
        std::env::var_os("HOME"),
    ) else {
        return;
    };
    if fs::create_dir_all(&pnpm_home).is_err() {
        return;
    }
    if has_global_pnpm(&pnpm_home) {
        return;
    }
    let path_env = prepend_path_if_absent(&pnpm_home, std::env::var_os("PATH"));
    let mut command = Command::new("pnpm");
    command.arg("setup");
    command.env("PNPM_HOME", &pnpm_home);
    if let Some(path_env) = path_env {
        command.env("PATH", path_env);
    }
    command.stdout(Stdio::null());
    command.stderr(Stdio::null());
    let _ = command.status();
}

fn resolve_pnpm_home(
    pnpm_home: Option<OsString>,
    xdg_state_home: Option<OsString>,
    home: Option<OsString>,
) -> Option<PathBuf> {
    if let Some(pnpm_home) = non_empty_os(pnpm_home) {
        return Some(PathBuf::from(pnpm_home));
    }
    if let Some(xdg_state_home) = non_empty_os(xdg_state_home) {
        return Some(PathBuf::from(xdg_state_home).join("pnpm"));
    }
    let home = non_empty_os(home)?;
    Some(PathBuf::from(home).join(".local/state/pnpm"))
}

fn non_empty_os(value: Option<OsString>) -> Option<OsString> {
    value.filter(|value| !value.is_empty())
}

fn has_global_pnpm(pnpm_home: &Path) -> bool {
    let bin = pnpm_home.join("bin");
    ["pnpm", "pnpm.exe", "pnpm.cmd"]
        .into_iter()
        .any(|name| pnpm_home.join(name).exists() || bin.join(name).exists())
}

fn prepend_path_if_absent(pnpm_home: &Path, path_env: Option<OsString>) -> Option<OsString> {
    let path_env = path_env.unwrap_or_default();
    if std::env::split_paths(&path_env).any(|entry| entry == pnpm_home) {
        return None;
    }
    let entries = std::iter::once(pnpm_home.to_path_buf())
        .chain(std::env::split_paths(&path_env).filter(|entry| !entry.as_os_str().is_empty()));
    std::env::join_paths(entries)
        .ok()
        .or_else(|| Some(pnpm_home.as_os_str().to_os_string()))
}
