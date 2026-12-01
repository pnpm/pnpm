//! Installs the Rust toolchain a project's rustup toolchain file names.
//!
//! A release is read from the channel manifest the Rust project publishes
//! and signs. Its components are downloaded, checked against the hashes the
//! manifest names, and unpacked together into one directory under
//! `<store>/rust`, the layout rustup gives an installed toolchain. A
//! toolchain directory is complete or absent: it is unpacked beside where it
//! belongs and moved there.

#[cfg(target_family = "wasm")]
extern crate pnpm_http as reqwest;

pub use channel::{
    Channel,
    ChannelName,
};
pub use newer_release::newer_release;
pub use rustup::{
    InstalledRustup,
    install_rustup,
    rustup_bin_dir,
    rustup_home,
};
pub use rustup_settings::rustup_settings_file;
pub use toolchain_file::{
    Profile,
    ToolchainRequest,
    Unmanaged,
    find_toolchain_file,
    read_toolchain_file,
    with_channel,
};

mod channel;
mod host;
mod install;
mod manifest;
mod newer_release;
mod rustup;
mod rustup_settings;
mod toolchain_file;

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config::Config;
use pnpm_crypto_shasums_file::ReleaseSignatureError;
use pnpm_network::ThrottledClient;
use pnpm_reporter::{
    GlobalLog,
    LogEvent,
    LogLevel,
    Reporter,
};
use std::{
    future::Future,
    io,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
    time::Duration,
};

/// The directory, beside a toolchain file, that pnpm links the toolchain the
/// file names into.
pub const TOOLCHAIN_LINK: [&str; 2] = [".pnpm", "rust"];

const TOOLCHAIN_DOWNLOAD_TIMEOUT: Duration = Duration::from_mins(15);

async fn with_download_deadline<Output>(
    url: &str,
    deadline: tokio::time::Instant,
    timeout: Duration,
    request: impl Future<Output = Result<Output, RustToolchainError>>,
) -> Result<Output, RustToolchainError> {
    match tokio::time::timeout_at(deadline, request).await {
        Ok(result) => result,
        Err(_) => Err(RustToolchainError::DownloadTimedOut { url: url.to_string(), timeout }),
    }
}

/// A toolchain pnpm installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledToolchain {
    pub dir: PathBuf,
}

impl InstalledToolchain {
    #[must_use]
    pub fn bin_dir(&self) -> PathBuf {
        self.dir.join("bin")
    }

    /// The path of one of the toolchain's executables, such as `cargo`.
    #[must_use]
    pub fn executable(&self, name: &str) -> PathBuf {
        self.bin_dir()
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
    }
}

/// Install the toolchain `request` asks for, or find the one an earlier
/// install put in the store.
///
/// A channel that moves, such as `stable`, is read from the distribution
/// server again once a day, so that a new release is picked up. Offline, or
/// when the server cannot be reached, the newest installed release of the
/// channel is used.
pub async fn install_toolchain<Reporter: self::Reporter>(
    config: &Config,
    client: &ThrottledClient,
    request: &ToolchainRequest,
) -> Result<InstalledToolchain, RustToolchainError> {
    let host = host::host_triple().ok_or(RustToolchainError::UnsupportedHost)?;
    install_for_host::<Reporter>(config, client, request, &host).await
}

async fn install_for_host<Reporter: self::Reporter>(
    config: &Config,
    client: &ThrottledClient,
    request: &ToolchainRequest,
    host: &str,
) -> Result<InstalledToolchain, RustToolchainError> {
    let toolchains = toolchains_dir(config);
    if let Some(dir) = installed_without_download(config, &toolchains, host, request) {
        return Ok(InstalledToolchain { dir });
    }
    if config.offline {
        return Err(RustToolchainError::Offline { channel: request.channel.to_string() });
    }
    let server = manifest::dist_server(config);
    let download_deadline = tokio::time::Instant::now() + TOOLCHAIN_DOWNLOAD_TIMEOUT;
    let manifest = match fetch_manifest(config, client, server, request, download_deadline).await {
        Ok(manifest) => manifest,
        Err(error) => {
            return installed_after_failed_fetch::<Reporter>(&toolchains, host, request, error);
        }
    };
    let pinned = manifest.pinned(&request.channel)?;
    refuse_older_release(&toolchains, host, request, &pinned)?;
    let dir = install::toolchain_dir(&toolchains, &pinned, host, request);
    if !dir.is_dir() {
        let archives = manifest.archives(server, &pinned, host, request)?;
        match install::install::<Reporter>(
            config,
            client,
            &pinned,
            host,
            &archives,
            &dir,
            download_deadline,
        )
        .await
        {
            Ok(()) => {}
            Err(error @ RustToolchainError::DownloadTimedOut { .. }) => {
                return installed_after_failed_fetch::<Reporter>(&toolchains, host, request, error);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(finish_install(&toolchains, host, request, &pinned, dir))
}

fn finish_install(
    toolchains: &Path,
    host: &str,
    request: &ToolchainRequest,
    pinned: &Channel,
    dir: PathBuf,
) -> InstalledToolchain {
    if !request.channel.is_pinned() {
        install::record_resolution(toolchains, host, request, pinned);
    }
    InstalledToolchain { dir }
}

async fn fetch_manifest(
    config: &Config,
    client: &ThrottledClient,
    server: &str,
    request: &ToolchainRequest,
    deadline: tokio::time::Instant,
) -> Result<manifest::Manifest, RustToolchainError> {
    let url = format!("{server}/{}", request.channel.manifest_path());
    with_download_deadline(
        &url,
        deadline,
        TOOLCHAIN_DOWNLOAD_TIMEOUT,
        manifest::fetch(config, client, server, &request.channel),
    )
    .await
}

/// The installed toolchain that answers `request` without asking the
/// distribution server: a pinned release, a moving channel resolved within
/// the last day, or offline the newest installed release of the channel.
fn installed_without_download(
    config: &Config,
    toolchains: &Path,
    host: &str,
    request: &ToolchainRequest,
) -> Option<PathBuf> {
    if request.channel.is_pinned() {
        let dir = install::toolchain_dir(toolchains, &request.channel, host, request);
        return dir.is_dir().then_some(dir);
    }
    install::recent_resolution(toolchains, host, request)
        .or_else(|| {
            config.offline.then(|| install::newest_installed(toolchains, host, request)).flatten()
        })
}

/// How long the release a moving channel fell back to is used before the
/// distribution server is asked again.
const UNREACHABLE_RETRY_AFTER: std::time::Duration = std::time::Duration::from_hours(1);

/// The newest installed release of a moving channel, when the distribution
/// server could not be reached, or failed, to say which release it is now.
/// A failure the server answered for, such as a bad signature or a missing
/// release, is not covered.
fn installed_after_failed_fetch<Reporter: self::Reporter>(
    toolchains: &Path,
    host: &str,
    request: &ToolchainRequest,
    error: RustToolchainError,
) -> Result<InstalledToolchain, RustToolchainError> {
    // A server that answers with anything but a transient failure, such as
    // a mirror refusing the credentials or missing the release, is a
    // misconfiguration to report rather than to cover.
    let unreachable = match &error {
        RustToolchainError::Network { .. } | RustToolchainError::DownloadTimedOut { .. } => true,
        // The statuses the network client retries as transient.
        RustToolchainError::StatusNotOk { status, .. } => {
            *status >= 500 || matches!(status, 408 | 429)
        }
        _ => false,
    };
    if !unreachable || request.channel.is_pinned() {
        return Err(error);
    }
    let Some((pinned, dir)) = install::newest_installed_release(toolchains, host, request)
        .filter(|(pinned, _)| {
            install::last_resolution(toolchains, host, request)
                .is_none_or(|last| !install::is_older(pinned, &last))
        })
    else {
        return Err(error);
    };
    // Taken as the channel's release for a while, so the commands that
    // follow do not each wait on the unreachable server again.
    install::record_resolution_for(toolchains, host, request, &pinned, UNREACHABLE_RETRY_AFTER);
    Reporter::emit(&LogEvent::Global(GlobalLog {
        level: LogLevel::Warn,
        message: format!(
            "Using Rust {pinned} for {} for the next hour, the newest release installed: {error}",
            request.channel,
        ),
    }));
    Ok(InstalledToolchain { dir })
}

/// A channel never moves back to an older release, so one that appears to
/// was answered by a mirror serving an older manifest.
fn refuse_older_release(
    toolchains: &Path,
    host: &str,
    request: &ToolchainRequest,
    pinned: &Channel,
) -> Result<(), RustToolchainError> {
    match install::last_resolution(toolchains, host, request) {
        Some(last) if install::is_older(pinned, &last) => Err(RustToolchainError::OlderRelease {
            channel: request.channel.to_string(),
            release: pinned.to_string(),
            last: last.to_string(),
        }),
        _ => Ok(()),
    }
}

/// The release the toolchain `request` asks for last resolved to, and
/// where it is installed, however long ago that was. `None` when it is not
/// installed.
#[must_use]
pub fn installed_release(
    config: &Config,
    request: &ToolchainRequest,
) -> Option<(Channel, InstalledToolchain)> {
    let host = host::host_triple()?;
    let toolchains = toolchains_dir(config);
    let release = if request.channel.is_pinned() {
        request.channel.clone()
    } else {
        install::last_resolution(&toolchains, &host, request)
            .filter(|last| install::toolchain_dir(&toolchains, last, &host, request).is_dir())
            .or_else(|| {
                install::newest_installed_release(&toolchains, &host, request)
                    .map(|(release, _)| release)
            })?
    };
    let dir = install::toolchain_dir(&toolchains, &release, &host, request);
    dir.is_dir()
        .then_some((release, InstalledToolchain { dir }))
}

/// Make the next [`install_toolchain`] of a moving channel ask the
/// distribution server which release it is now, however recently it last
/// did. What it resolved to stays the floor it may not move back past.
pub fn expire_resolution(config: &Config, request: &ToolchainRequest) {
    if let Some(host) = host::host_triple() {
        install::expire_resolution(&toolchains_dir(config), &host, request);
    }
}

/// The toolchain `request` asks for, when it can be used without asking the
/// distribution server: the cheap check [`install_toolchain`] starts with.
#[must_use]
pub fn installed_toolchain(
    config: &Config,
    request: &ToolchainRequest,
) -> Option<InstalledToolchain> {
    let host = host::host_triple()?;
    installed_without_download(config, &toolchains_dir(config), &host, request)
        .map(|dir| InstalledToolchain { dir })
}

/// The `bin` directory of the toolchain pnpm linked for `dir`: the one beside
/// the toolchain file rustup reads there, searched for no higher than
/// `boundary`.
///
/// The link is taken only when it leads to a toolchain in `config`'s store
/// that the toolchain file asks for now. Neither a toolchain the checkout
/// committed nor a link left behind by an earlier install is run as the one
/// the file names.
#[must_use]
pub fn linked_bin_dir(config: &Config, dir: &Path, boundary: &Path) -> Option<PathBuf> {
    let file = find_toolchain_file(dir, boundary)?;
    let request = read_toolchain_file(&file).ok()?.ok()?;
    let link = file
        .parent()?
        .join(TOOLCHAIN_LINK.iter().collect::<PathBuf>());
    let target = dunce::canonicalize(&link).ok()?;
    let toolchains = dunce::canonicalize(toolchains_dir(config)).ok()?;
    let host = host::host_triple()?;
    let installed = target.parent() == Some(toolchains.as_path())
        && target
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| install::is_installation_of(name, &host, &request));
    // The checked target, not the link, which could be replaced meanwhile.
    let bin_dir = target.join("bin");
    (installed && bin_dir.is_dir()).then_some(bin_dir)
}

/// The release channel a rustup toolchain name selects on this machine:
/// a channel such as `nightly-2026-01-01` or `1.95.0`, optionally followed
/// by this machine's host triple. `None` for a name rustup resolves without
/// the distribution server, or one for another host.
#[must_use]
pub fn parse_toolchain_name(name: &str) -> Option<Channel> {
    Channel::parse(name)
        .or_else(|| {
            let host = host::host_triple()?;
            Channel::parse(name.strip_suffix(host.as_str())?.strip_suffix('-')?)
        })
}

/// Where the release `pinned` is installed for `request` on this machine.
/// `None` where Rust publishes no toolchain for it.
#[must_use]
pub fn installation_dir(
    config: &Config,
    pinned: &Channel,
    request: &ToolchainRequest,
) -> Option<PathBuf> {
    let host = host::host_triple()?;
    Some(install::toolchain_dir(&toolchains_dir(config), pinned, &host, request))
}

fn toolchains_dir(config: &Config) -> PathBuf {
    config.store_dir.root().join("rust")
}

/// Errors raised while reading a toolchain file or installing the toolchain
/// it names.
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum RustToolchainError {
    #[display("Failed to read {}", file.display())]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_FILE_INVALID))]
    ReadToolchainFile {
        file: PathBuf,
        #[error(source)]
        error: Arc<io::Error>,
    },

    #[display("{} is not a valid toolchain file: {reason}", file.display())]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_FILE_INVALID))]
    InvalidToolchainFile {
        file: PathBuf,
        #[error(not(source))]
        reason: String,
    },

    #[display("Rust toolchains are not published for this machine")]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_UNAVAILABLE))]
    UnsupportedHost,

    #[display("Rust {channel} is not in the store, and the install is offline")]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_OFFLINE))]
    Offline {
        #[error(not(source))]
        channel: String,
    },

    #[display("Cannot look up a newer Rust release than {pin} offline")]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_OFFLINE))]
    OfflineUpdate {
        #[error(not(source))]
        pin: String,
    },

    #[display("Failed to download {url}")]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_FETCH_FAIL))]
    Network {
        url: String,
        #[error(source)]
        error: Arc<reqwest::Error>,
    },

    #[display("Timed out after {timeout:?} while downloading {url}")]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_FETCH_FAIL))]
    DownloadTimedOut {
        #[error(not(source))]
        url: String,
        timeout: Duration,
    },

    #[display("Failed to download {url} (status: {status})")]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_FETCH_FAIL))]
    StatusNotOk {
        #[error(not(source))]
        url: String,
        status: u16,
    },

    #[display("{url} exceeds {limit} bytes")]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_FETCH_FAIL))]
    TooLarge {
        #[error(not(source))]
        url: String,
        limit: usize,
    },

    #[display(
        "The OpenPGP signature of {url} does not match the Rust release key. The toolchain cannot be verified as a genuine Rust release."
    )]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_SIGNATURE_INVALID))]
    SignatureInvalid {
        #[error(not(source))]
        url: String,
    },

    #[display("Could not check the OpenPGP signature of {url}")]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_SIGNATURE_INVALID))]
    SignatureUnreadable {
        url: String,
        #[error(source)]
        error: ReleaseSignatureError,
    },

    #[display("The Rust release manifest {url} is invalid: {reason}")]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_MANIFEST_INVALID))]
    InvalidManifest {
        #[error(not(source))]
        url: String,
        reason: String,
    },

    #[display(
        "Rust {channel} resolved to {release}, older than {last} it resolved to before. A channel does not move back to an older release."
    )]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_MANIFEST_INVALID))]
    OlderRelease {
        #[error(not(source))]
        channel: String,
        release: String,
        last: String,
    },

    #[display("Rust {channel} is not published for {target}")]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_UNAVAILABLE))]
    NotPublishedForHost {
        #[error(not(source))]
        channel: String,
        target: String,
    },

    #[display("The {component} component of Rust {channel} is not published for {target}")]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_UNAVAILABLE))]
    ComponentUnavailable {
        #[error(not(source))]
        channel: String,
        component: String,
        target: String,
    },

    #[display("{url} does not match the hash the signed Rust release manifest names")]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_INTEGRITY))]
    IntegrityMismatch {
        #[error(not(source))]
        url: String,
    },

    #[display("{url} does not match the SHA-256 published beside it")]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_INTEGRITY))]
    RustupChecksumMismatch {
        #[error(not(source))]
        url: String,
    },

    #[display("{version:?} is not a rustup version. A rustup version is written as 1.29.3")]
    #[diagnostic(code(ERR_PNPM_RUSTUP_VERSION_INVALID))]
    InvalidRustupVersion {
        #[error(not(source))]
        version: String,
    },

    #[display("Failed to unpack {url}: {reason}")]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_UNPACK))]
    Unpack {
        #[error(not(source))]
        url: String,
        reason: String,
    },

    #[display("Failed to install the Rust toolchain into {}", dir.display())]
    #[diagnostic(code(ERR_PNPM_RUST_TOOLCHAIN_UNPACK))]
    Install {
        dir: PathBuf,
        #[error(source)]
        error: Arc<io::Error>,
    },
}

#[cfg(test)]
mod tests;
