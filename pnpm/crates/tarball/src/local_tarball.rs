//! Reading tarballs already on disk.
//!
//! Covers `file:` tarball payloads and the metadata probes that read a
//! local archive without going through the store.

use super::{
    Cursor,
    MAX_UNTRUSTED_PREALLOC_BYTES,
    Path,
    PathBuf,
    Read,
    TarEnd,
    TarballError,
    allocate_tarball_buffer,
    clean_archive_entry_path,
    decompress_gzip,
    io,
    is_eager_decode_limit_exceeded,
    oversized_manifest_error,
    post_download_semaphore,
    tar_entry_payload,
    verify_tarball_integrity,
};
use crate::extraction_task::spawn_extraction;
use pnpm_package_manifest::{
    normalize_bundled_manifest,
    parse_manifest_bytes,
};
use ssri::{
    Integrity,
    IntegrityChecker,
};
use tar::Archive;

#[cfg(not(target_os = "wasi"))]
pub(crate) async fn open_local_tarball(
    path: &Path,
) -> Result<(tokio::fs::File, u64), TarballError> {
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK);
    let file = match options.open(path).await {
        Ok(file) => file,
        Err(source) => {
            if path.is_dir() {
                return Err(read_local_tarball_error(
                    path.to_path_buf(),
                    io::ErrorKind::InvalidInput,
                    "local tarball path is not a regular file",
                ));
            }
            return Err(TarballError::ReadLocalTarball { path: path.to_path_buf(), source });
        }
    };
    let metadata = file
        .metadata()
        .await
        .map_err(|source| TarballError::ReadLocalTarball { path: path.to_path_buf(), source })?;
    reject_non_file_local_tarball(path, &metadata)?;
    Ok((file, metadata.len()))
}

#[cfg(target_os = "wasi")]
pub(crate) async fn open_local_tarball(
    path: &Path,
) -> Result<(tokio::fs::File, u64), TarballError> {
    let opened_path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let file = open_local_file_sync(&opened_path)?;
        let length = file
            .metadata()
            .map_err(|source| TarballError::ReadLocalTarball { path: opened_path, source })?
            .len();
        Ok((tokio::fs::File::from_std(file), length))
    })
    .await
    .map_err(|source| TarballError::ReadLocalTarball {
        path: path.to_path_buf(),
        source: io::Error::other(source),
    })?
}

#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::needless_borrowed_parameters,
        reason = "the path is copied only into the error for a non-file, and callers keep using their own"
    )
)]
pub(crate) fn reject_non_file_local_tarball(
    path: &Path,
    metadata: &std::fs::Metadata,
) -> Result<(), TarballError> {
    if metadata.is_file() {
        return Ok(());
    }
    Err(read_local_tarball_error(
        path.to_path_buf(),
        io::ErrorKind::InvalidInput,
        "local tarball path is not a regular file",
    ))
}

pub(crate) async fn read_local_tarball_buffer(
    file: tokio::fs::File,
    path: &Path,
    package_url: &str,
    size: u64,
) -> Result<Vec<u8>, TarballError> {
    use tokio::io::AsyncReadExt;

    let read_limit = size
        .checked_add(1)
        .ok_or_else(|| {
            read_local_tarball_error(
                path.to_path_buf(),
                io::ErrorKind::InvalidData,
                format!("local tarball is too large to read into memory ({size} bytes)"),
            )
        })?;
    let mut buffer = allocate_local_tarball_buffer(path, package_url, size)?;
    let mut reader = file.take(read_limit);
    reader
        .read_to_end(&mut buffer)
        .await
        .map_err(|source| TarballError::ReadLocalTarball { path: path.to_path_buf(), source })?;
    if u64::try_from(buffer.len()).unwrap_or(u64::MAX) > size {
        return Err(read_local_tarball_error(
            path.to_path_buf(),
            io::ErrorKind::InvalidData,
            format!("local tarball changed while reading; refused to read past {size} bytes"),
        ));
    }
    Ok(buffer)
}

pub(crate) fn allocate_local_tarball_buffer(
    path: &Path,
    package_url: &str,
    size: u64,
) -> Result<Vec<u8>, TarballError> {
    allocate_tarball_buffer(Some(size), package_url)
        .map_err(|error| match error {
            TarballError::TarballTooLarge { .. } => read_local_tarball_error(
                path.to_path_buf(),
                io::ErrorKind::InvalidData,
                format!("local tarball is too large to read into memory ({size} bytes)"),
            ),
            other => other,
        })
}

pub(crate) fn read_local_tarball_error(
    path: PathBuf,
    kind: io::ErrorKind,
    message: impl Into<String>,
) -> TarballError {
    TarballError::ReadLocalTarball { path, source: io::Error::new(kind, message.into()) }
}

/// Decode a local archive URL without probing the filesystem. Network paths are excluded.
#[must_use]
pub fn local_file_tarball_path(package_url: &str) -> Option<PathBuf> {
    let path = package_url.strip_prefix("file:")?;
    if is_unc_like_file_payload(path) {
        return None;
    }
    if path.starts_with('/')
        && let Ok(url) = url::Url::parse(package_url)
    {
        if url.scheme() != "file" || url.has_host() {
            return None;
        }
        let path = url.to_file_path().ok()?;
        return (!is_unc_like_file_payload(&path.to_string_lossy())).then_some(path);
    }
    Some(PathBuf::from(path))
}

pub(crate) fn is_unc_like_file_payload(path: &str) -> bool {
    path.starts_with(r"\\")
        || path.starts_with("////")
        || (path.starts_with("//") && !path.starts_with("///"))
}

/// Read `relative_path` out of extracted CAS paths and return the
/// bundled-manifest subset. Missing or unparsable JSON is `None` so
/// the caller can degrade rather than fail the resolve.
pub async fn read_cas_package_json(
    cas_paths: &pnpm_fs::CasPaths,
    relative_path: &str,
) -> Result<Option<serde_json::Value>, TarballError> {
    let parsed = read_cas_manifest(cas_paths, relative_path).await?;
    Ok(parsed
        .flatten()
        .as_ref()
        .and_then(normalize_bundled_manifest))
}

/// Read `relative_path` out of extracted CAS paths as the manifest that
/// names the package at resolution time.
///
/// - `None` when the archive ships no such file. pnpm's placeholder
///   `package.json` counts as none.
/// - The bundled-manifest subset otherwise, or an empty object when
///   nothing survives the narrowing or the file is not JSON. The
///   resolver then reports the missing name, as it does for a `file:`
///   tarball with such a manifest.
pub(crate) async fn read_resolution_manifest(
    cas_paths: &pnpm_fs::CasPaths,
    relative_path: &str,
) -> Result<Option<serde_json::Value>, TarballError> {
    let Some(parsed) = read_cas_manifest(cas_paths, relative_path).await? else {
        return Ok(None);
    };
    if parsed
        .as_ref()
        .is_some_and(|parsed| parsed.get("_pnpmPlaceholder").is_some())
    {
        return Ok(None);
    }
    Ok(Some(
        parsed
            .as_ref()
            .and_then(normalize_bundled_manifest)
            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new())),
    ))
}

/// The JSON at `relative_path` of extracted CAS paths: `None` when there
/// is no such file, `Some(None)` when it does not parse.
async fn read_cas_manifest(
    cas_paths: &pnpm_fs::CasPaths,
    relative_path: &str,
) -> Result<Option<Option<serde_json::Value>>, TarballError> {
    let Some(cas_path) = cas_paths.get(relative_path) else { return Ok(None) };
    let file_size = tokio::fs::metadata(cas_path).await
        .map_err(|source| TarballError::ReadLocalTarball { path: cas_path.path.clone(), source })?
        .len();
    if file_size > MAX_UNTRUSTED_PREALLOC_BYTES as u64 {
        return Err(oversized_manifest_error(file_size));
    }
    let bytes = tokio::fs::read(cas_path).await
        .map_err(|source| TarballError::ReadLocalTarball { path: cas_path.path.clone(), source })?;
    match parse_manifest_bytes(&bytes) {
        Ok(parsed) => Ok(Some(Some(parsed))),
        Err(error) => {
            tracing::debug!(
                ?error,
                relative_path,
                "package.json in extracted archive failed to parse as JSON",
            );
            Ok(Some(None))
        }
    }
}

/// Read `<subdir>/package.json` out of a freshly extracted archive.
///
/// Extraction only stashes the *root* `package.json` on the
/// [`pnpm_store_dir::PackageFilesIndex`], so a package living in a subdirectory of the
/// archive has to be read back from the CAS. Returns `None` when the
/// subdirectory has no `package.json`, matching the root path's
/// best-effort contract, the caller degrades rather than failing the
/// resolve.
pub async fn read_subdir_manifest(
    cas_paths: &pnpm_fs::CasPaths,
    subdir: &str,
) -> Result<Option<serde_json::Value>, TarballError> {
    read_cas_package_json(cas_paths, &subdir_manifest_path(subdir)).await
}

/// The key of `<subdir>/package.json` in an archive's CAS paths.
///
/// `cas_paths` is keyed by the archive-relative path left after the
/// top-level prefix strip; the resolution's `path` keeps the leading
/// slash it was written with (`#path:/packages/foo`).
pub(crate) fn subdir_manifest_path(subdir: &str) -> String {
    format!("{}/package.json", subdir.trim_matches('/'))
}

/// Outcome of [`read_local_tarball_metadata`]: the sha512 integrity
/// computed from the tarball's bytes and the bundled manifest read from
/// its root `package.json`.
#[derive(Debug)]
pub struct LocalTarballMetadata {
    /// The hash the requested [`IntegrityKind`](crate::IntegrityKind) names:
    /// the file's, or that of the tar the file holds.
    pub integrity: Integrity,
    /// `None` when the narrowing kept nothing, the archive has no root
    /// `package.json`, or one that is not a JSON object, or one whose
    /// every field was dropped.
    pub manifest: Option<serde_json::Value>,
    /// Whether the archive carried a root `package.json` at all,
    /// regardless of what survived the narrowing.
    ///
    /// The two shapes behind a `None` manifest call for opposite
    /// handling, and only the reader can tell them apart: pnpm installs
    /// an archive that ships no manifest (synthesizing a name from the
    /// alias) but refuses one whose manifest names no package
    /// (`ERR_PNPM_MISSING_PACKAGE_NAME`).
    pub has_manifest_entry: bool,
}

/// Read a local tarball's sha512 integrity and bundled manifest during
/// *resolution*.
///
/// A `file:` tarball dependency carries no name, version, or integrity
/// in its specifier (those live in the archive's own `package.json`)
/// and pacquet builds the lockfile before the install pass runs, so the
/// local resolver has to read them here.
///
/// Nothing is written to the store, unlike the remote-tarball sibling
/// [`crate::FetchTarballForResolution`]: the install pass addresses a `file:`
/// tarball's store-index row by its `<name>@file:<path>` dep path, not
/// by the `<name>@<version>` a resolve-time extraction could key, so a
/// row written here would never be read.
pub async fn read_local_tarball_metadata(
    path: &Path,
    kind: crate::IntegrityKind,
) -> Result<LocalTarballMetadata, TarballError> {
    let package_url = format!("file:{}", path.display());
    // pnpm names the plain filesystem path, not the `file:` URL, when
    // it reports a bad tarball, so the manifest error quotes the same.
    let tarball_path = path.display().to_string();
    let (file, size) = open_local_tarball(path).await?;
    let buffer = read_local_tarball_buffer(file, path, &package_url, size).await?;

    let post_download_permit = post_download_semaphore()
        .acquire()
        .await
        .expect("post-download semaphore shouldn't be closed this soon");
    spawn_extraction(post_download_permit, move || {
        let integrity = match kind {
            crate::IntegrityKind::Resource => verify_tarball_integrity(&buffer, None, package_url)?,
            crate::IntegrityKind::Tar | crate::IntegrityKind::ResourceOrTar => {
                crate::archive_integrity::check_tar_integrity(
                    buffer.as_slice(),
                    None,
                    &package_url,
                )?
            }
        };
        let (manifest, has_manifest_entry) =
            read_bundled_manifest_from_archive(&buffer, &tarball_path)?;
        Ok(LocalTarballMetadata { integrity, manifest, has_manifest_entry })
    })
    .await
    .map_err(TarballError::TaskJoin)?
}

/// Read the root `package.json` out of a gzipped archive, decoding it
/// whole while it is small enough for [`decompress_gzip`] and streaming
/// it past that. See [`crate::extract::extract_gzipped_tarball_with_tar`] for
/// why the whole-archive decode has a ceiling and why reaching it is
/// not a refusal.
pub(crate) fn read_bundled_manifest_from_archive(
    gz_data: &[u8],
    tarball_path: &str,
) -> Result<(Option<serde_json::Value>, bool), TarballError> {
    let streamed = || {
        read_bundled_manifest_streaming(flate2::read::MultiGzDecoder::new(gz_data), tarball_path)
    };
    match decompress_gzip(gz_data, None) {
        // The eager decoder reads one gzip member. A tar that stops before
        // its end-of-archive marker, or fails, may go on in the next member,
        // which node-tar reads.
        Ok(tar_data) => match read_bundled_manifest(&tar_data, tarball_path) {
            Ok((manifest, TarEnd::Marker)) => Ok(manifest),
            _ => streamed(),
        },
        Err(error) if is_eager_decode_limit_exceeded(&error) => streamed(),
        Err(error) => Err(error),
    }
}

/// Read the root `package.json` out of a decompressed tar stream,
/// narrowed by [`normalize_bundled_manifest`] so it matches the
/// manifest an extraction stashes on [`pnpm_store_dir::PackageFilesIndex`].
///
/// Shares the entry conventions of
/// [`crate::extract::extract_tarball_entries_with_bins`] but deliberately not its
/// error handling: there an unparsable `package.json` degrades to
/// `None`, since install-side consumers re-read it from disk. Here it
/// is the only thing naming the package, and an unnamed package
/// resolves to a dep path no lockfile key parses, so it raises
/// [`TarballError::ParseBundledManifest`].
///
/// The returned flag reports whether a root `package.json` existed,
/// which `None` alone cannot: narrowing also yields `None` for a
/// non-object manifest, or one whose every field was dropped.
///
/// Also returns where the tar ended.
fn read_bundled_manifest(
    tar_data: &[u8],
    tarball_path: &str,
) -> Result<((Option<serde_json::Value>, bool), TarEnd), TarballError> {
    let mut archive = Archive::new(Cursor::new(tar_data));
    archive.set_max_metadata_size(Some(crate::MAX_TARBALL_METADATA_BYTES));
    archive.set_read_like_node_tar(true);
    let mut payload = None;
    for entry in archive.entries_with_seek().map_err(TarballError::ReadTarballEntries)? {
        let entry = entry.map_err(TarballError::ReadTarballEntries)?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().map_err(TarballError::ReadTarballEntries)?;
        if !is_root_manifest_entry_path(&path) {
            continue;
        }
        drop(path);
        // Only the surviving entry is parsed, so a malformed duplicate
        // that a later one supersedes can't fail the read.
        payload = Some(tar_entry_payload(tar_data, &entry)?);
    }
    let end = TarEnd::of(&archive);
    let Some(payload) = payload else { return Ok(((None, false), end)) };
    Ok((finish_bundled_manifest(payload, tarball_path)?, end))
}

/// [`read_bundled_manifest`] over a tar stream that is not held in
/// memory: only the manifest entry itself is buffered, so the archive's
/// size no longer bounds this read.
fn read_bundled_manifest_streaming(
    reader: impl Read,
    tarball_path: &str,
) -> Result<(Option<serde_json::Value>, bool), TarballError> {
    let mut archive = Archive::new(reader);
    archive.set_max_metadata_size(Some(crate::MAX_TARBALL_METADATA_BYTES));
    archive.set_read_like_node_tar(true);
    let mut payload: Option<Vec<u8>> = None;
    for entry in archive.entries().map_err(TarballError::ReadTarballEntries)? {
        let mut entry = entry.map_err(TarballError::ReadTarballEntries)?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let is_manifest = {
            let path = entry.path().map_err(TarballError::ReadTarballEntries)?;
            is_root_manifest_entry_path(&path)
        };
        if !is_manifest {
            continue;
        }
        let file_size = entry.size();
        if file_size > MAX_UNTRUSTED_PREALLOC_BYTES as u64 {
            return Err(oversized_manifest_error(file_size));
        }
        let data =
            crate::read_buffered_tar_entry(&mut entry).map_err(TarballError::ReadTarballEntries)?;
        payload = Some(data);
    }
    let Some(payload) = payload else { return Ok((None, false)) };
    finish_bundled_manifest(&payload, tarball_path)
}

/// Whether an archive entry is the package's own `package.json`: the one
/// that lands at the package root once the entry path is cleaned, not a
/// `package.json` shipped in a subdirectory.
///
/// Answered by [`clean_archive_entry_path`] rather than by a rule of its
/// own, because this resolve-time read and the extraction that follows it
/// must name the same entry. A `file:` archive whose manifest they
/// disagree about is recorded under the alias its consumer gave it at
/// version `0.0.0`, while the `package.json` extracted beside it names
/// something else.
fn is_root_manifest_entry_path(path: &Path) -> bool {
    clean_archive_entry_path(&path.to_string_lossy()).is_ok_and(|cleaned| cleaned == "package.json")
}

fn finish_bundled_manifest(
    payload: &[u8],
    tarball_path: &str,
) -> Result<(Option<serde_json::Value>, bool), TarballError> {
    let parsed = parse_manifest_bytes(payload)
        .map_err(|source| TarballError::ParseBundledManifest {
            tarball: tarball_path.to_string(),
            source,
        })?;
    Ok((normalize_bundled_manifest(&parsed), true))
}

/// Verifies a local tarball on disk matches the expected integrity, which
/// names the hash `kind` says.
pub fn verify_local_file_integrity(
    path: &Path,
    integrity: &Integrity,
    kind: crate::IntegrityKind,
) -> Result<(), TarballError> {
    let check_tar = || {
        crate::archive_integrity::check_tar_integrity(
            open_local_file_sync(path)?,
            Some(integrity),
            &format!("file:{}", path.display()),
        )
        .map(|_| ())
    };
    match kind {
        crate::IntegrityKind::Resource => {
            stream_check_integrity(path, &mut open_local_file_sync(path)?, integrity)
        }
        crate::IntegrityKind::Tar => check_tar(),
        crate::IntegrityKind::ResourceOrTar => {
            stream_check_integrity(path, &mut open_local_file_sync(path)?, integrity)
                .or_else(|_| check_tar())
        }
    }
}

fn open_local_file_sync(path: &Path) -> Result<std::fs::File, TarballError> {
    #[cfg(not(target_os = "wasi"))]
    let mut options = std::fs::OpenOptions::new();
    #[cfg(not(target_os = "wasi"))]
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    #[cfg(not(target_os = "wasi"))]
    let opened = options.open(path);
    #[cfg(target_os = "wasi")]
    let opened = std::fs::canonicalize(path)
        .and_then(|resolved| pnpm_fs::open_file_without_following(&resolved));
    let file = match opened {
        Ok(file) => file,
        Err(source) => {
            if path.is_dir() {
                return Err(read_local_tarball_error(
                    path.to_path_buf(),
                    io::ErrorKind::InvalidInput,
                    "local tarball path is not a regular file",
                ));
            }
            return Err(TarballError::ReadLocalTarball { path: path.to_path_buf(), source });
        }
    };
    let metadata = file
        .metadata()
        .map_err(|source| TarballError::ReadLocalTarball { path: path.to_path_buf(), source })?;
    reject_non_file_local_tarball(path, &metadata)?;
    Ok(file)
}

pub(crate) fn stream_check_integrity(
    path: &Path,
    file: &mut std::fs::File,
    integrity: &Integrity,
) -> Result<(), TarballError> {
    let mut checker = IntegrityChecker::new(integrity.clone());
    let mut buffer = vec![0_u8; 64 * 1024].into_boxed_slice();
    loop {
        match file.read(&mut buffer) {
            Ok(0) => {
                return checker
                    .result()
                    .map(|_| ())
                    .map_err(|error| {
                        TarballError::Checksum(crate::VerifyChecksumError {
                            url: format!("file:{}", path.display()),
                            error,
                        })
                    });
            }
            Ok(read) => checker.input(&buffer[..read]),
            Err(source) => {
                return Err(TarballError::ReadLocalTarball { path: path.to_path_buf(), source });
            }
        }
    }
}
