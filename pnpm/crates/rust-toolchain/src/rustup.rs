//! Installs rustup itself, for a tool that asks rustup for its toolchains.
//!
//! The Rust project publishes rustup as one executable per host, with its
//! SHA-256 beside it and no signature. An install is that executable under
//! `<store>/rustup/<version>-<host>/bin`, as `rustup` and as each of the
//! proxies rustup stands in for. Every install shares the rustup home
//! [`rustup_home`] names.

use crate::{
    RustToolchainError,
    host,
    install,
    manifest,
};
use pnpm_config::Config;
use pnpm_fs::DirLock;
use pnpm_network::ThrottledClient;
use pnpm_reporter::{
    GlobalLog,
    LogEvent,
    LogLevel,
    Reporter,
};
use serde::Deserialize;
use sha2::{
    Digest,
    Sha256,
};
use std::{
    env::consts::EXE_SUFFIX,
    fs,
    io::{
        self,
        Write as _,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
    time::Duration,
};

/// The tools rustup runs from the toolchain it selects when it is started
/// under their names.
const PROXIES: &[&str] = &[
    "cargo",
    "cargo-clippy",
    "cargo-fmt",
    "cargo-miri",
    "clippy-driver",
    "rls",
    "rust-analyzer",
    "rust-gdb",
    "rust-gdbgui",
    "rust-lldb",
    "rustc",
    "rustdoc",
    "rustfmt",
];

/// The rustup executable is about 20 MB.
const MAX_RUSTUP_BYTES: usize = 256 * 1024 * 1024;
const MAX_METADATA_BYTES: usize = 64 * 1024;

/// A rustup pnpm installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledRustup {
    pub dir: PathBuf,
    pub version: String,
}

/// The directory of the rustup install `dir` that holds `rustup` and its
/// proxies.
#[must_use]
pub fn rustup_bin_dir(dir: &Path) -> PathBuf {
    dir.join("bin")
}

/// The rustup home the rustup installed in `dir` keeps its toolchains in.
/// Every rustup in a store shares it, so a toolchain is downloaded once.
#[must_use]
pub fn rustup_home(dir: &Path) -> PathBuf {
    dir.with_file_name("home")
}

/// The shared rustup home inside `store_root` (`<store>/rustup/home`).
#[must_use]
pub fn store_rustup_home(store_root: &Path) -> PathBuf {
    store_root.join("rustup").join("home")
}

/// Ensure `home` has a `settings.toml` with `stable` as the default toolchain
/// when none exists yet.
pub fn ensure_rustup_home(home: &Path) -> io::Result<()> {
    set_default_toolchain(home)
}

/// What `<server>/rustup/release-stable.toml` holds.
#[derive(Debug, Deserialize)]
struct StableRelease {
    version: String,
}

/// Install rustup `version`, the newest stable release when `None`, or find
/// the one an earlier install put in the store. Its home gets a default
/// toolchain when it has no settings.
pub async fn install_rustup<Reporter: self::Reporter>(
    config: &Config,
    client: &ThrottledClient,
    version: Option<&str>,
) -> Result<InstalledRustup, RustToolchainError> {
    let host = host::host_triple().ok_or(RustToolchainError::UnsupportedHost)?;
    let rustup = find_or_download::<Reporter>(config, client, version, &host).await?;
    let home = rustup_home(&rustup.dir);
    set_default_toolchain(&home)
        .map_err(|error| RustToolchainError::Install { dir: home, error: Arc::new(error) })?;
    Ok(rustup)
}

async fn find_or_download<Reporter: self::Reporter>(
    config: &Config,
    client: &ThrottledClient,
    version: Option<&str>,
    host: &str,
) -> Result<InstalledRustup, RustToolchainError> {
    let version = version.map(checked_version).transpose()?;
    let rustups = config.store_dir.root().join("rustup");
    let installed = |version: &str| InstalledRustup {
        dir: rustups.join(format!("{version}-{host}")),
        version: version.to_string(),
    };
    if let Some(rustup) = version.map(&installed).filter(|rustup| is_complete(&rustup.dir)) {
        return Ok(rustup);
    }
    if config.offline {
        return Err(RustToolchainError::Offline { channel: "rustup".to_string() });
    }
    let server = manifest::dist_server(config);
    let version = match version {
        Some(version) => version.to_string(),
        None => stable_version(config, client, server).await?,
    };
    let rustup = installed(&version);
    if !is_complete(&rustup.dir) {
        Reporter::emit(&LogEvent::Global(GlobalLog {
            level: LogLevel::Info,
            message: format!("Installing rustup {version} ({host})"),
        }));
        let url = format!("{server}/rustup/archive/{version}/{host}/rustup-init{EXE_SUFFIX}");
        let executable = download(config, client, &url).await?;
        let dir = rustup.dir.clone();
        tokio::task::spawn_blocking(move || publish(&executable, &dir)).await
            .map_err(io::Error::other)
            .flatten()
            .map_err(|error| RustToolchainError::Install {
                dir: rustup.dir.clone(),
                error: Arc::new(error),
            })?;
    }
    Ok(rustup)
}

/// Make `stable` the default toolchain of the rustup home `home`, unless the
/// home has settings.
///
/// rustup runs `cargo` and `rustc` with the default toolchain in a directory
/// that no `rust-toolchain.toml` covers, and fails there without one. It
/// downloads the toolchain the first time it is run. The name carries no
/// host, so each host that shares the store gets the toolchain built for it.
fn set_default_toolchain(home: &Path) -> io::Result<()> {
    let file = home.join("settings.toml");
    if file.exists() {
        return Ok(());
    }
    fs::create_dir_all(home)?;
    let mut settings = pnpm_fs::umask_named_tempfile_in(home)?;
    writeln!(settings, "version = \"12\"\ndefault_toolchain = \"stable\"")?;
    match settings.persist_noclobber(file) {
        Err(error) if error.error.kind() != io::ErrorKind::AlreadyExists => Err(error.error),
        _ => Ok(()),
    }
}

/// Whether `rustup` and every proxy are in the install at `dir`. An install is moved
/// into place whole, so one that is not complete lost files afterwards.
fn is_complete(dir: &Path) -> bool {
    let bin_dir = rustup_bin_dir(dir);
    std::iter::once(&"rustup")
        .chain(PROXIES)
        .map(|name| bin_dir.join(format!("{name}{EXE_SUFFIX}")))
        .all(|file| file.is_file())
}

/// A version names a directory in the store and a path on the server, so it
/// is digits and dots only.
fn checked_version(version: &str) -> Result<&str, RustToolchainError> {
    let numbers = version.split('.').collect::<Vec<_>>();
    let is_release = numbers.len() == 3
        && numbers
            .iter()
            .all(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()));
    if is_release {
        Ok(version)
    } else {
        Err(RustToolchainError::InvalidRustupVersion { version: version.to_string() })
    }
}

async fn stable_version(
    config: &Config,
    client: &ThrottledClient,
    server: &str,
) -> Result<String, RustToolchainError> {
    let url = format!("{server}/rustup/release-stable.toml");
    let body = manifest::get(config, client, &url, MAX_METADATA_BYTES).await?;
    let invalid = |reason: String| RustToolchainError::InvalidManifest { url: url.clone(), reason };
    let text = std::str::from_utf8(&body).map_err(|error| error.to_string()).map_err(invalid)?;
    let release: StableRelease =
        toml::from_str(text).map_err(|error| invalid(error.message().to_string()))?;
    checked_version(&release.version).map(str::to_string)
}

/// The rustup executable at `url`, once it matches the SHA-256 published
/// beside it.
async fn download(
    config: &Config,
    client: &ThrottledClient,
    url: &str,
) -> Result<Vec<u8>, RustToolchainError> {
    let checksum_url = format!("{url}.sha256");
    let checksum = manifest::get(config, client, &checksum_url, MAX_METADATA_BYTES).await?;
    let executable = manifest::get(config, client, url, MAX_RUSTUP_BYTES).await?;
    let expected = String::from_utf8_lossy(&checksum);
    let expected = expected
        .split_whitespace()
        .next()
        .unwrap_or_default();
    let actual = format!("{:x}", Sha256::digest(&executable));
    if expected.eq_ignore_ascii_case(&actual) {
        Ok(executable)
    } else {
        Err(RustToolchainError::RustupChecksumMismatch { url: url.to_string() })
    }
}

/// How long an install waits for another one to publish the same rustup,
/// which takes a moment, and after how long it takes a lock for abandoned.
const PUBLISH_LOCK_WAIT: Duration = Duration::from_secs(30);

/// Write `executable` as `rustup` and as each proxy, beside where the
/// install belongs, and move the install there.
///
/// Installs of one rustup publish in turn, so that one which finds the
/// directory incomplete does not remove what another has just completed.
fn publish(executable: &[u8], dir: &Path) -> io::Result<()> {
    let parent = dir.parent().expect("a rustup directory has a parent directory");
    fs::create_dir_all(parent)?;
    let staged = tempfile::TempDir::new_in(parent)?;
    let bin_dir = rustup_bin_dir(staged.path());
    fs::create_dir(&bin_dir)?;
    let rustup = bin_dir.join(format!("rustup{EXE_SUFFIX}"));
    fs::write(&rustup, executable)?;
    make_executable(&rustup)?;
    for proxy in PROXIES {
        let proxy = bin_dir.join(format!("{proxy}{EXE_SUFFIX}"));
        if fs::hard_link(&rustup, &proxy).is_err() {
            fs::copy(&rustup, &proxy)?;
        }
    }
    let mut lock = dir.as_os_str().to_owned();
    lock.push(".lock");
    let _lock = DirLock::acquire(lock.into(), PUBLISH_LOCK_WAIT, PUBLISH_LOCK_WAIT)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "another install holds the lock"))?;
    if is_complete(dir) {
        return Ok(());
    }
    // What is there is an install that lost files, which this one replaces.
    match fs::remove_dir_all(dir) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    install::publish(staged, dir)
}

#[cfg(unix)]
fn make_executable(file: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(file, fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "The Unix twin can fail.")]
fn make_executable(_file: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests;
