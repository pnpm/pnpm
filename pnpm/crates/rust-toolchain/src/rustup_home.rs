//! A rustup home for the toolchains in the store, for the tools that find
//! a toolchain at `$RUSTUP_HOME/toolchains/$RUSTUP_TOOLCHAIN`.
//!
//! The home is `<store>/rust/.rustup/<host>`. Its
//! `toolchains/<channel>-<host>` links to the toolchain the store holds
//! under that name. rustup keeps one toolchain per name and adds to it, so
//! a name here accumulates what is asked of it too: `requests/<name>`
//! records the profile, components, and targets it holds.
//! `settings.toml` records the host the names are for.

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

/// The toolchain the name of `request`'s channel holds, when it already
/// holds everything `request` asks for and is installed.
#[must_use]
pub fn named_toolchain(config: &Config, request: &ToolchainRequest) -> Option<NamedToolchain> {
    let name = toolchain_name(&request.channel)?;
    let rustup_home = rustup_home(config)?;
    let held = held_request(&rustup_home, &name, &request.channel)?;
    if request.clone().widened_by(&held) != held {
        return None;
    }
    let toolchain = crate::installed_toolchain(config, &held)?;
    let linked = dunce::canonicalize(toolchain_link(&rustup_home, &name)).ok()?;
    (dunce::canonicalize(&toolchain.dir).ok()? == linked).then_some(NamedToolchain {
        name,
        rustup_home,
        toolchain,
    })
}

/// Holds the name of a channel while what it holds changes. Reading what
/// the name holds, installing more, and [`name_toolchain`] happen under
/// one lock, so two commands that add to a name do not undo each other.
#[derive(Debug)]
pub struct ToolchainNameLock {
    _file: fs::File,
}

/// Wait for the name of `channel`.
pub fn lock_toolchain_name(
    config: &Config,
    channel: &Channel,
) -> Result<ToolchainNameLock, RustToolchainError> {
    let name = toolchain_name(channel).ok_or(RustToolchainError::UnsupportedHost)?;
    let path = rustup_home(config)
        .ok_or(RustToolchainError::UnsupportedHost)?
        .join("requests")
        .join(format!("{name}.lock"));
    let lock = || {
        fs::create_dir_all(path.parent().expect("a lock file has a parent directory"))?;
        let file = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)?;
        pnpm_fs::lock_file(&file, pnpm_fs::LockMode::Exclusive)?;
        Ok(ToolchainNameLock { _file: file })
    };
    lock()
        .map_err(|error| RustToolchainError::Install { dir: path.clone(), error: Arc::new(error) })
}

/// `request`, widened by what the name of its channel already holds.
#[must_use]
pub fn accumulated_request(
    config: &Config,
    request: &ToolchainRequest,
    _lock: &ToolchainNameLock,
) -> ToolchainRequest {
    let held = toolchain_name(&request.channel)
        .zip(rustup_home(config))
        .and_then(|(name, rustup_home)| held_request(&rustup_home, &name, &request.channel));
    match held {
        Some(held) => request.clone().widened_by(&held),
        None => request.clone(),
    }
}

fn held_request(rustup_home: &Path, name: &str, channel: &Channel) -> Option<ToolchainRequest> {
    read_toolchain_file(&request_record(rustup_home, name))
        .ok()?
        .ok()
        .filter(|held| held.channel == *channel)
}

/// Make `toolchain`, installed for `request`, the toolchain its channel
/// names.
pub fn name_toolchain(
    config: &Config,
    request: &ToolchainRequest,
    toolchain: InstalledToolchain,
    _lock: &ToolchainNameLock,
) -> Result<NamedToolchain, RustToolchainError> {
    let name = toolchain_name(&request.channel).ok_or(RustToolchainError::UnsupportedHost)?;
    let rustup_home = rustup_home(config).ok_or(RustToolchainError::UnsupportedHost)?;
    let named = NamedToolchain { name, rustup_home, toolchain };
    publish(&named, request)
        .map_err(|error| RustToolchainError::Install {
            dir: named.link(),
            error: Arc::new(error),
        })?;
    Ok(named)
}

fn publish(named: &NamedToolchain, request: &ToolchainRequest) -> io::Result<()> {
    let NamedToolchain { name, rustup_home, toolchain } = named;
    fs::create_dir_all(rustup_home.join("requests"))?;
    fs::create_dir_all(rustup_home.join("toolchains"))?;
    // A shim run with this home reads the host from it, where rustup
    // records the one `rustup set default-host` chose.
    let host = name
        .strip_prefix(&format!("{}-", request.channel))
        .expect("a toolchain name starts with its channel");
    write_if_changed(
        &rustup_home.join("settings.toml"),
        &format!("default_host_triple = \"{host}\"\n"),
    )?;
    write_if_changed(&request_record(rustup_home, name), &request.to_toolchain_file())?;
    replace_link(&toolchain.dir, &named.link())
}

fn write_if_changed(file: &Path, contents: &str) -> io::Result<()> {
    if fs::read_to_string(file).ok().as_deref() == Some(contents) {
        return Ok(());
    }
    pnpm_fs::write_atomic(file, contents.as_bytes())
}

/// Point `link` at `toolchain`. A build that runs its compiler through the
/// link never finds it missing: the new link is renamed over the old one.
#[cfg(unix)]
fn replace_link(toolchain: &Path, link: &Path) -> io::Result<()> {
    if dunce::canonicalize(link).ok() == dunce::canonicalize(toolchain).ok() {
        return Ok(());
    }
    let mut staged = link.as_os_str().to_owned();
    staged.push(".new");
    let staged = PathBuf::from(staged);
    match fs::remove_file(&staged) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    pnpm_fs::symlink_dir(toolchain, &staged)?;
    fs::rename(&staged, link)
}

/// Point `link` at `toolchain`. Windows cannot rename a directory link over
/// another, so the link is missing for a moment.
#[cfg(not(unix))]
fn replace_link(toolchain: &Path, link: &Path) -> io::Result<()> {
    pnpm_fs::force_symlink_dir(toolchain, link).map(drop)
}

/// One home per host, so the host a home records never changes under a
/// build that runs with it.
fn rustup_home(config: &Config) -> Option<PathBuf> {
    Some(
        toolchains_dir(config)
            .join(".rustup")
            .join(host::host_triple()?),
    )
}

fn toolchain_link(rustup_home: &Path, name: &str) -> PathBuf {
    rustup_home.join("toolchains").join(name)
}

fn request_record(rustup_home: &Path, name: &str) -> PathBuf {
    rustup_home.join("requests").join(name)
}

#[cfg(test)]
mod tests;
