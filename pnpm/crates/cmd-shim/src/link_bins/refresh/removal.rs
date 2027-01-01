use super::super::LinkBinsError;
use crate::{
    capabilities::FsReadDir,
    link_bins::{
        native_executable::{
            has_record,
            recorded_bin,
            remove_native_executable,
            remove_records,
        },
        shim_writer::remove_if_exists,
    },
    shim::{
        JUMP_OVER,
        WASM_SHIM_MARKER,
        WASM_SHIM_SHEBANG,
    },
};
use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
};

pub(super) fn remove_unclaimed(
    name: &str,
    bins_dir: &Path,
    provided: &HashSet<String>,
) -> Result<(), LinkBinsError> {
    for name in removable_names(name, provided, cfg!(windows)) {
        remove_bin_entry(bins_dir, bins_dir.join(name), provided)?;
    }
    Ok(())
}

/// Remove any pnpm-created shim or symlink in `bins_dir` whose command name is
/// not in `claimed_commands`.
pub fn prune_stale_bins(
    bins_dir: &Path,
    claimed_commands: &HashSet<String>,
) -> Result<(), LinkBinsError> {
    prune_stale_bins_with::<crate::Host>(bins_dir, claimed_commands)
}

pub fn prune_stale_bins_with<Sys: FsReadDir>(
    bins_dir: &Path,
    claimed_commands: &HashSet<String>,
) -> Result<(), LinkBinsError> {
    if is_symlink_or_junction(bins_dir) {
        return Ok(());
    }
    let entries = match Sys::read_dir(bins_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(LinkBinsError::ReadModulesDir { dir: bins_dir.to_path_buf(), error });
        }
    };
    let windows = cfg!(windows);
    let normalized_claimed: HashSet<String>;
    let provided = if windows {
        normalized_claimed = claimed_commands
            .iter()
            .map(|name| normalize(name, true))
            .collect();
        &normalized_claimed
    } else {
        claimed_commands
    };
    for path in entries {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !is_claimed(name, provided, windows)
            && !is_symlink_or_junction(bins_dir)
            && is_pnpm_bin_entry(&path)
        {
            remove_bin_entry(bins_dir, path, provided)?;
        }
    }
    Ok(())
}

/// Remove the entry `path` of `bins_dir`. The record of an `.exe` is what
/// marks it as pnpm's, so the two go together, unless a command in
/// `provided` is named like the `.exe`.
fn remove_bin_entry(
    bins_dir: &Path,
    path: PathBuf,
    provided: &HashSet<String>,
) -> Result<(), LinkBinsError> {
    let Some(bin) = cfg!(windows).then(|| recorded_executable_bin(&path)).flatten() else {
        return remove_if_exists(&path)
            .map_err(|error| LinkBinsError::RemoveStaleBin { path, error });
    };
    if is_claimed(&format!("{bin}.exe"), provided, true) {
        return remove_records(bins_dir, &bin);
    }
    remove_native_executable(&bins_dir.join(bin))
}

/// The bin whose `.exe` pnpm wrote, when `path` is that `.exe` or what
/// records it.
fn recorded_executable_bin(path: &Path) -> Option<String> {
    let file_name = path.file_name()?.to_str()?;
    if let Some(bin) = recorded_bin(file_name) {
        return Some(bin.to_owned());
    }
    let bin = strip_suffix_ignore_ascii_case(file_name, ".exe")?;
    has_record(path.parent()?, bin).then(|| bin.to_owned())
}

fn is_symlink_or_junction(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|meta| meta.file_type())
        .is_ok_and(|file_type| file_type.is_symlink())
        || pnpm_fs::read_symlink_dir(path).is_ok()
}

fn is_pnpm_bin_entry(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    if !meta.file_type().is_file() {
        return false;
    }
    let is_node = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("node.exe"));
    if cfg!(windows) && (is_node || recorded_executable_bin(path).is_some()) {
        return true;
    }
    let mut head = [0u8; 128];
    let Ok(read) = crate::read_head_filled::<crate::Host>(path, &mut head) else {
        return false;
    };
    let prefix = head[..read]
        .strip_prefix(b"\xEF\xBB\xBF")
        .unwrap_or(&head[..read]);
    prefix.starts_with(b"#!/bin/sh\n# Resolve $0 through symlinks")
        || prefix.starts_with(b"#!/bin/sh\nbasedir=")
        || prefix.starts_with(b"@SETLOCAL\r\n")
        || prefix.starts_with(b"@IF EXIST")
        || prefix.starts_with(JUMP_OVER.as_bytes())
        || prefix.starts_with(b"#!/usr/bin/env pwsh\n$basedir=")
        || prefix.starts_with(WASM_SHIM_SHEBANG.as_bytes()) && has_wasm_shim_marker(path)
}

/// Whether a line of `path` starts with [`WASM_SHIM_MARKER`]. The marker tells
/// a launcher from a user's own Node.js script, and follows the launcher's
/// body, so the head of the file does not hold it.
fn has_wasm_shim_marker(path: &Path) -> bool {
    std::fs::read(path)
        .is_ok_and(|content| {
            content
                .split(|&byte| byte == b'\n')
                .any(|line| line.starts_with(WASM_SHIM_MARKER.as_bytes()))
        })
}

fn strip_suffix_ignore_ascii_case<'name>(name: &'name str, suffix: &str) -> Option<&'name str> {
    let (base, end) = name.split_at_checked(name.len().checked_sub(suffix.len())?)?;
    end.eq_ignore_ascii_case(suffix).then_some(base)
}

pub(super) fn removable_names(
    name: &str,
    provided: &HashSet<String>,
    windows: bool,
) -> Vec<String> {
    let mut names = vec![name.to_owned()];
    if windows {
        names.extend(["cmd", "ps1", "exe"].map(|extension| format!("{name}.{extension}")));
    }
    names.retain(|name| !is_claimed(name, provided, windows));
    names
}

pub(super) fn is_claimed(name: &str, provided: &HashSet<String>, windows: bool) -> bool {
    let name = normalize(name, windows);
    let name = recorded_bin(&name).unwrap_or(&name);
    provided.contains(name)
        || windows
            && [".cmd", ".ps1", ".exe"]
                .iter()
                .any(|suffix| {
                    name.strip_suffix(suffix)
                        .is_some_and(|base| provided.contains(base))
                })
}

pub(super) fn normalize(name: &str, windows: bool) -> String {
    if windows { name.to_lowercase() } else { name.to_owned() }
}
