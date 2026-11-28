//! A rustup home for the toolchains in the store, for the tools that find
//! a toolchain at `$RUSTUP_HOME/toolchains/$RUSTUP_TOOLCHAIN`.
//!
//! `toolchains/<channel>-<host>` links to the toolchain the store holds
//! under that name. rustup keeps one toolchain per name and adds to it, so
//! a name here accumulates what is asked of it too: `requests/<name>`
//! records the profile, components, and targets it holds.

use crate::{
    Channel,
    InstalledToolchain,
    RustToolchainError,
    ToolchainRequest,
    host,
    read_toolchain_file,
    toolchains_dir,
};
use pnpm_config::Config;
use std::{
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// A toolchain in the store under the name rustup gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedToolchain {
    /// `<channel>-<host>`, a value for `RUSTUP_TOOLCHAIN`.
    pub name: String,
    /// A value for `RUSTUP_HOME`.
    pub rustup_home: PathBuf,
    pub toolchain: InstalledToolchain,
}

impl NamedToolchain {
    /// Where rustup would have installed the toolchain: a link to it.
    #[must_use]
    pub fn link(&self) -> PathBuf {
        toolchain_link(&self.rustup_home, &self.name)
    }
}

/// The name rustup gives the toolchain of `channel` on this machine.
/// `None` where Rust publishes no toolchain for it.
#[must_use]
pub fn toolchain_name(channel: &Channel) -> Option<String> {
    Some(format!("{channel}-{}", host::host_triple()?))
}

/// `request`, widened by what the name of its channel already holds.
#[must_use]
pub fn accumulated_request(config: &Config, request: &ToolchainRequest) -> ToolchainRequest {
    let held = toolchain_name(&request.channel)
        .map(|name| request_record(&rustup_home(config), &name))
        .and_then(|record| read_toolchain_file(&record).ok()?.ok())
        .filter(|held| held.channel == request.channel);
    match held {
        Some(held) => request.clone().widened_by(&held),
        None => request.clone(),
    }
}

/// Make `toolchain`, installed for `request`, the toolchain its channel
/// names.
pub fn name_toolchain(
    config: &Config,
    request: &ToolchainRequest,
    toolchain: InstalledToolchain,
) -> Result<NamedToolchain, RustToolchainError> {
    let name = toolchain_name(&request.channel).ok_or(RustToolchainError::UnsupportedHost)?;
    let rustup_home = rustup_home(config);
    let link = toolchain_link(&rustup_home, &name);
    record_and_link(&request_record(&rustup_home, &name), request, &toolchain.dir, &link)
        .map_err(|error| RustToolchainError::Install { dir: link, error: Arc::new(error) })?;
    Ok(NamedToolchain { name, rustup_home, toolchain })
}

fn record_and_link(
    record: &Path,
    request: &ToolchainRequest,
    toolchain: &Path,
    link: &Path,
) -> io::Result<()> {
    let contents = request.to_toolchain_file();
    if fs::read_to_string(record).ok().as_deref() != Some(contents.as_str()) {
        fs::create_dir_all(record.parent().expect("a request record has a parent directory"))?;
        pnpm_fs::write_atomic(record, contents.as_bytes())?;
    }
    pnpm_fs::force_symlink_dir(toolchain, link).map(drop)
}

fn rustup_home(config: &Config) -> PathBuf {
    toolchains_dir(config).join(".rustup")
}

fn toolchain_link(rustup_home: &Path, name: &str) -> PathBuf {
    rustup_home.join("toolchains").join(name)
}

fn request_record(rustup_home: &Path, name: &str) -> PathBuf {
    rustup_home.join("requests").join(name)
}

#[cfg(test)]
mod tests;
