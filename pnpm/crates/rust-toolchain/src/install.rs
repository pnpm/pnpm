//! Downloading a release's archives and unpacking them into one toolchain
//! directory.

use crate::{
    Channel,
    RustToolchainError,
    ToolchainRequest,
    manifest::Archive,
};
use pnpm_config::Config;
use pnpm_network::ThrottledClient;
use pnpm_reporter::{
    GlobalLog,
    LogEvent,
    LogLevel,
    Reporter,
};
use pnpm_tarball::BoundedReader;
use sha2::{
    Digest,
    Sha256,
};
use std::{
    fmt::Write as _,
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
    time::Duration,
};

/// `rustc`, the largest archive, is about 130 MB.
const MAX_ARCHIVE_BYTES: usize = 512 * 1024 * 1024;

/// What one archive may unpack to, in the two costs its compressed size
/// does not bound.
const MAX_UNPACKED_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 200_000;

/// Where the toolchain `pinned` names is installed for `request`.
///
/// The name ends in a digest of the components and targets, since two
/// projects pinning the same release may ask for different ones. It is built
/// from validated parts only, so no manifest can name a directory of its own.
pub(crate) fn toolchain_dir(
    toolchains: &Path,
    pinned: &Channel,
    host: &str,
    request: &ToolchainRequest,
) -> PathBuf {
    toolchains.join(format!("{pinned}-{host}-{}", selection_digest(request)))
}

fn selection_digest(request: &ToolchainRequest) -> String {
    let mut hasher = Sha256::new();
    hasher.update(request.profile.as_str());
    for name in request.components
        .iter()
        .chain([&String::new()])
        .chain(&request.targets)
    {
        hasher.update(b"\n");
        hasher.update(name);
    }
    hasher.finalize()[..8]
        .iter()
        .fold(String::new(), |mut digest, byte| {
            write!(digest, "{byte:02x}").expect("writing to a String does not fail");
            digest
        })
}

/// Whether the toolchain directory `name` holds a release `request`'s channel
/// names, with the components and targets it asks for.
pub(crate) fn is_installation_of(name: &str, host: &str, request: &ToolchainRequest) -> bool {
    release_of(name, host, request).is_some()
}

/// The release the toolchain directory `name` holds, when it holds one
/// `request`'s channel names with the components and targets it asks for.
pub(crate) fn release_of(name: &str, host: &str, request: &ToolchainRequest) -> Option<Channel> {
    name.strip_suffix(&format!("-{host}-{}", selection_digest(request)))
        .and_then(Channel::parse)
        .filter(|pinned| request.channel == *pinned || request.channel.accepts(pinned))
}

/// The newest installed toolchain the channel `request` names may resolve
/// to, for an install that cannot ask the distribution server which one it
/// resolves to now.
pub(crate) fn newest_installed(
    toolchains: &Path,
    host: &str,
    request: &ToolchainRequest,
) -> Option<PathBuf> {
    newest_installed_release(toolchains, host, request).map(|(_, dir)| dir)
}

/// [`newest_installed`], with the release the directory holds.
pub(crate) fn newest_installed_release(
    toolchains: &Path,
    host: &str,
    request: &ToolchainRequest,
) -> Option<(Channel, PathBuf)> {
    let suffix = format!("-{host}-{}", selection_digest(request));
    fs::read_dir(toolchains)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            if !entry.file_type().ok()?.is_dir() {
                return None;
            }
            let name = entry.file_name().into_string().ok()?;
            let pinned = Channel::parse(name.strip_suffix(&suffix)?)?;
            request.channel
                .accepts(&pinned)
                .then(|| (release_order(&pinned), pinned, entry.path()))
        })
        .max_by(|(left, ..), (right, ..)| left.cmp(right))
        .map(|(_, pinned, dir)| (pinned, dir))
}

/// How long a channel that moves is taken to resolve to the release it
/// resolved to last, before the distribution server is asked again.
const CHANNEL_MAX_AGE: Duration = Duration::from_hours(24);

/// Where the release a moving channel last resolved to is recorded.
fn resolution_record(toolchains: &Path, host: &str, request: &ToolchainRequest) -> PathBuf {
    toolchains
        .join(".channels")
        .join(format!("{}-{host}-{}", request.channel, selection_digest(request)))
}

/// The toolchain a moving channel resolved to within the last
/// [`CHANNEL_MAX_AGE`], if it is still installed.
pub(crate) fn recent_resolution(
    toolchains: &Path,
    host: &str,
    request: &ToolchainRequest,
) -> Option<PathBuf> {
    let record = resolution_record(toolchains, host, request);
    let age = fs::metadata(&record)
        .ok()?
        .modified()
        .ok()?
        .elapsed()
        .ok()?;
    if age > CHANNEL_MAX_AGE {
        return None;
    }
    let pinned = Channel::parse(&fs::read_to_string(&record).ok()?)?;
    let dir = toolchain_dir(toolchains, &pinned, host, request);
    (request.channel.accepts(&pinned) && dir.is_dir()).then_some(dir)
}

/// Age the record of what a moving channel resolved to past
/// [`CHANNEL_MAX_AGE`], so the next install asks the server again. The
/// record stays, as the floor the channel may not move back past.
pub(crate) fn expire_resolution(toolchains: &Path, host: &str, request: &ToolchainRequest) {
    let record = resolution_record(toolchains, host, request);
    if let Some(expired) = std::time::SystemTime::now().checked_sub(CHANNEL_MAX_AGE * 2)
        && let Ok(file) = fs::File::options().write(true).open(record)
    {
        let _ = file.set_modified(expired);
    }
}

/// What a moving channel last resolved to, however long ago. A channel
/// never moves back to an older release.
pub(crate) fn last_resolution(
    toolchains: &Path,
    host: &str,
    request: &ToolchainRequest,
) -> Option<Channel> {
    let record = resolution_record(toolchains, host, request);
    Channel::parse(&fs::read_to_string(record).ok()?)
        .filter(|pinned| request.channel.accepts(pinned))
}

/// Whether `release` comes before `other` in the line of releases they both
/// belong to.
pub(crate) fn is_older(release: &Channel, other: &Channel) -> bool {
    release_order(release) < release_order(other)
}

/// Record what a moving channel resolved to. A record that cannot be
/// written only costs the next install a manifest download.
pub(crate) fn record_resolution(
    toolchains: &Path,
    host: &str,
    request: &ToolchainRequest,
    pinned: &Channel,
) {
    record_resolution_for(toolchains, host, request, pinned, CHANNEL_MAX_AGE);
}

/// [`record_resolution`], taken as current for `fresh_for` rather than the
/// full [`CHANNEL_MAX_AGE`].
pub(crate) fn record_resolution_for(
    toolchains: &Path,
    host: &str,
    request: &ToolchainRequest,
    pinned: &Channel,
    fresh_for: Duration,
) {
    // Another install may have recorded a newer release meanwhile.
    if last_resolution(toolchains, host, request).is_some_and(|last| is_older(pinned, &last)) {
        return;
    }
    let record = resolution_record(toolchains, host, request);
    let Some(parent) = record.parent() else { return };
    if fs::create_dir_all(parent).is_err()
        || pnpm_fs::write_atomic(&record, pinned.to_string().as_bytes()).is_err()
    {
        return;
    }
    // The record's age is what expires it, so a shorter freshness is an
    // older modification time.
    if let Some(modified) =
        std::time::SystemTime::now().checked_sub(CHANNEL_MAX_AGE.saturating_sub(fresh_for))
        && let Ok(file) = fs::File::options().write(true).open(&record)
    {
        let _ = file.set_modified(modified);
    }
}

fn release_order(pinned: &Channel) -> (u64, u64, u64, String) {
    match pinned {
        Channel::Version { major, minor, patch } => {
            (*major, *minor, patch.unwrap_or(0), String::new())
        }
        Channel::Named { date, .. } => (0, 0, 0, date.clone().unwrap_or_default()),
    }
}

/// Download every archive and unpack them together into `dir`.
pub(crate) async fn install<Reporter: self::Reporter>(
    config: &Config,
    client: &ThrottledClient,
    pinned: &Channel,
    host: &str,
    archives: &[Archive],
    dir: &Path,
    download_deadline: tokio::time::Instant,
) -> Result<(), RustToolchainError> {
    Reporter::emit(&LogEvent::Global(GlobalLog {
        level: LogLevel::Info,
        message: format!("Installing Rust {pinned} ({host})"),
    }));
    let install_error = |error: io::Error| RustToolchainError::Install {
        dir: dir.to_path_buf(),
        error: Arc::new(error),
    };
    let parent = dir.parent().expect("a toolchain directory has a parent directory");
    fs::create_dir_all(parent).map_err(install_error)?;
    let mut staged = tempfile::TempDir::new_in(parent).map_err(install_error)?;
    for archive in archives {
        let body = crate::with_download_deadline(
            &archive.url,
            download_deadline,
            crate::TOOLCHAIN_DOWNLOAD_TIMEOUT,
            crate::manifest::get(config, client, &archive.url, MAX_ARCHIVE_BYTES),
        )
        .await?;
        let archive = archive.clone();
        // The worker owns the staging directory while it writes into it, so
        // an install cancelled meanwhile removes it only after the worker is
        // done.
        staged = tokio::task::spawn_blocking(move || {
            verify_and_unpack(&archive, &body, staged.path()).map(|()| staged)
        })
        .await
        .map_err(io::Error::other)
        .map_err(install_error)??;
    }
    publish(staged, dir).map_err(install_error)
}

/// Hashing and unpacking a component of a hundred megabytes is work for a
/// blocking thread.
fn verify_and_unpack(
    archive: &Archive,
    body: &[u8],
    destination: &Path,
) -> Result<(), RustToolchainError> {
    let mut checker = ssri::IntegrityChecker::new(archive.integrity.clone());
    checker.input(body);
    if checker.result().is_err() {
        return Err(RustToolchainError::IntegrityMismatch { url: archive.url.clone() });
    }
    unpack(body, destination)
        .map_err(|reason| RustToolchainError::Unpack { url: archive.url.clone(), reason })
}

/// Move a fully unpacked toolchain into place. The staging directory is
/// removed when it is not the one that ends up there.
pub(crate) fn publish(staged: tempfile::TempDir, dir: &Path) -> io::Result<()> {
    match fs::rename(staged.path(), dir) {
        Ok(()) => {
            let _ = staged.keep();
            Ok(())
        }
        // Another install of the same toolchain won the race, and unpacked
        // the same archives this one did.
        Err(_) if dir.is_dir() => Ok(()),
        Err(error) => Err(error),
    }
}

/// Unpack the files of one component archive into `destination`.
///
/// An archive holds `<name>-<version>-<target>/<component>/...` beside the
/// installer's own files. Only what is below a component directory is
/// installed, as rustup installs it, without the component's file list.
pub(crate) fn unpack(gzipped: &[u8], destination: &Path) -> Result<(), String> {
    let mut archive = tar::Archive::new(BoundedReader::new(
        flate2::read::GzDecoder::new(gzipped),
        MAX_UNPACKED_BYTES,
    ));
    archive.set_max_metadata_size(Some(pnpm_tarball::MAX_TARBALL_METADATA_BYTES));
    archive.set_preserve_permissions(true);
    let entries = archive.entries().map_err(|error| error.to_string())?;
    for (count, entry) in entries.enumerate() {
        if count >= MAX_ENTRIES {
            return Err(format!("it holds more than {MAX_ENTRIES} entries"));
        }
        let mut entry = entry.map_err(|error| error.to_string())?;
        let path = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let Some(relative) = installed_path(&path)? else { continue };
        let entry_type = entry.header().entry_type();
        if entry_type.is_dir() {
            continue;
        }
        if !entry_type.is_file() {
            return Err(format!("{path} is not a regular file"));
        }
        let target = destination.join(relative);
        let parent = target.parent().expect("an installed file has a parent directory");
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        entry
            .unpack(&target)
            .map_err(|error| format!("{path}: {error}"))?;
    }
    Ok(())
}

/// Where an archive entry is installed, relative to the toolchain
/// directory. `None` for what is not installed. A path that would leave the
/// toolchain directory is refused.
///
/// `\` counts as a separator, as it does on Windows, so an entry means the
/// same on every platform.
fn installed_path(path: &str) -> Result<Option<PathBuf>, String> {
    if path.starts_with(['/', '\\']) {
        return Err(format!("{path} leaves the archive"));
    }
    let mut segments = Vec::new();
    for segment in path.split(['/', '\\']) {
        match segment {
            "" | "." => {}
            ".." => return Err(format!("{path} leaves the archive")),
            // A drive or a stream, which Windows would not read as a file name.
            _ if segment.contains(':') => return Err(format!("{path} leaves the archive")),
            _ => segments.push(segment),
        }
    }
    let [_, _, rest @ ..] = segments.as_slice() else { return Ok(None) };
    if rest.is_empty() || rest == ["manifest.in"] {
        return Ok(None);
    }
    Ok(Some(rest.iter().collect()))
}

#[cfg(test)]
mod tests;
