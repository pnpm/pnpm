//! On-disk packument-mirror helpers.
//!
//! The cache-path and IO helpers the verifier needs to share the
//! resolver's metadata mirror:
//!
//! - [`get_pkg_mirror_path`], `<cache_dir>/<meta_dir>/<registry-encoded>/<encoded-name>.jsonl`.
//! - [`load_meta_headers`], read just the headers record (etag,
//!   modified) to feed conditional GETs without touching the rest.
//! - [`load_meta`], read the headers + index records and reconstruct
//!   a [`Package`] whose versions hydrate from byte spans on demand.
//! - [`save_meta_indexed`] / [`save_meta_ndjson`], atomic write via
//!   temp + rename so a torn write never leaks a half-formed mirror to
//!   the next install.
//!
//! ## File layout
//!
//! Pacquet's indexed format:
//!
//! ```text
//! pnpm-meta-v1 <headers_len> <index_len>\n
//! <headers JSON>           # MetaHeaders: etag, fullEtag, modified
//! <index JSON>             # MirrorIndex: name, distTags, time, homepage,
//!                          #   versions: [version, off, len]
//! <fragments>              # concatenated raw per-version JSON
//! ```
//!
//! The magic line stays `pnpm-meta-v1` so the published pnpm v12 keeps
//! reading pacquet-written mirrors. Alongside each `.jsonl`, pacquet
//! writes a columnar sidecar (`<name>.jsonl.v3col`, see
//! `mirror::columnar`): version strings in one string table and
//! fixed-width columns for the fragment span and the publish time in
//! nanoseconds, so pacquet's load bounds-checks bytes instead of
//! deserializing the JSON index (pnpm/tasks#328, option 3). pnpm's
//! two-line NDJSON format is also readable.
//!
//! Offsets in the index are relative to the fragment section; the
//! loader rebases them so each version's slot can read its span
//! directly. A warm pick therefore costs the two leading records plus
//! one span read per version it actually hydrates, never the whole
//! body.
//!
//! pnpm's two-line NDJSON format is also readable and is used when
//! writing filtered full metadata.
//!
//! Plus the constants and name-encoding rules:
//!
//! - [`FULL_META_DIR`] / [`FULL_FILTERED_META_DIR`] /
//!   [`ABBREVIATED_META_DIR`], directory slugs pnpm and pacquet share.
//! - [`encode_pkg_name`], mixed-case package names get a sha256 hex
//!   suffix so case-insensitive filesystems (HFS+, NTFS by default)
//!   can't collide two distinct package names onto one mirror file.
//! - [`get_registry_name`], a registry URL's host, port and path as
//!   one filesystem-safe directory name, and [`decode_registry_name`]
//!   to read it back.
//! - [`is_unreadable_registry_key`], whether a directory name in the
//!   mirror root predates the current key shape, so nothing can read it.

#[cfg(test)]
pub(crate) mod save_fail;

pub use headers::MetaHeaders;
pub use legacy::{
    LEGACY_META_DIRS,
    LEGACY_PRIVATE_META_ROOT,
    find_legacy_pkg_mirror,
    get_legacy_pkg_mirror_paths,
};
pub use registry_key::{
    EncodeRegistryError,
    decode_registry_name,
    encode_pkg_name,
    get_legacy_registry_name,
    get_registry_name,
    is_unreadable_registry_key,
};
pub use release_records::{
    RELEASE_RECORDS_DIR,
    RecordKind,
    release_record_path,
};

mod columnar;
use columnar::{
    IndexRecord,
    encode_index_from_meta,
    parse_columnar_index,
    parse_v1_index,
};

mod read_records;
use read_records::{
    held_mirror_file_cap,
    load_meta_with_hold_cap,
};

mod registry_key;

mod headers;

mod legacy;

mod release_records;

use std::{
    collections::HashMap,
    fmt::Write as _,
    fs::{
        self,
        File,
        OpenOptions,
    },
    io::{
        self,
        BufWriter,
        Read,
        Write,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::{
        Arc,
        atomic::{
            AtomicU64,
            Ordering,
        },
    },
};

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use percent_encoding::{
    AsciiSet,
    NON_ALPHANUMERIC,
    percent_decode_str,
    utf8_percent_encode,
};
use pnpm_network::{
    MetadataCacheScope,
    redact_and_sanitize,
    redact_url_for_display,
};
use pnpm_registry::{
    DerivedPackuments,
    MirrorFile,
    Package,
    PackageVersions,
};
use serde::{
    Deserialize,
    Serialize,
};
use serde_json::{
    Map,
    Value,
};
use sha2::{
    Digest,
    Sha256,
};

/// Mirror directory for the **abbreviated** metadata cache.
pub const ABBREVIATED_META_DIR: &str = "v12/metadata";

/// Mirror directory for pnpr's own package documents, read from registries
/// declared `serverType: pnpr`. They are kept apart from npm's documents, so
/// a pnpm release that predates the format and shares the cache never reads
/// one.
pub const PNPR_META_DIR: &str = "v12/metadata-pnpr";

/// Mirror directory for the **full** metadata cache.
pub const FULL_META_DIR: &str = "v12/metadata-full";

/// Mirror directory for the filtered full metadata cache.
pub const FULL_FILTERED_META_DIR: &str = "v12/metadata-full-filtered";

/// Error from [`save_meta`]. Surfaced to callers that care about
/// individual write failures (tests, in particular); production
/// callers ignore it and treat cache writes as fire-and-forget.
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum SaveMetaError {
    #[display("Failed to create mirror directory {dir:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_RESOLVING_NPM_RESOLVER_MIRROR_CREATE_DIR))]
    CreateDir {
        dir: PathBuf,
        #[error(source)]
        error: io::Error,
    },
    #[display("Failed to write mirror temp file {temp:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_RESOLVING_NPM_RESOLVER_MIRROR_WRITE_TEMP))]
    WriteTemp {
        temp: PathBuf,
        #[error(source)]
        error: io::Error,
    },
    #[diagnostic(transparent)]
    Encode(#[error(source)] EncodeMetaError),
    #[display("Failed to rename mirror temp {temp:?} → {target:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_RESOLVING_NPM_RESOLVER_MIRROR_RENAME))]
    Rename {
        temp: PathBuf,
        target: PathBuf,
        #[error(source)]
        error: io::Error,
    },
}

/// The declared record lengths in a mirror's magic line come from the
/// file itself, so a corrupted or hostile mirror must never drive an
/// arbitrarily large allocation. The headers record is ~100 bytes of
/// etag + timestamp; the index scales with the version count (~100
/// bytes per version), so its bound leaves six-figure version counts
/// of headroom.
const MAX_HEADERS_LEN: usize = 64 * 1024;
const MAX_INDEX_LEN: usize = 64 * 1024 * 1024;

/// Cap for reading the columnar sidecar. It scales with the version
/// count (~32 bytes per version), so the same bound as the v1 index
/// leaves ample headroom while capping what a tampered or stale
/// sidecar can make one load allocate.
const MAX_SIDECAR_LEN: usize = 64 * 1024 * 1024;

/// Ceiling for a single version fragment's declared span. The span
/// end is validated against the file size, but a sparse file makes
/// the file size itself untrustworthy, without a per-fragment bound
/// a corrupt mirror could declare a multi-gigabyte span and drive an
/// equally large hydration allocation.
const MAX_FRAGMENT_LEN: u32 = 16 * 1024 * 1024;

/// Mirror root for descriptor-scoped private metadata. A
/// [`MetadataCacheScope::Private`] route stores its packuments under
/// `<cache_dir>/v12/metadata-private/<descriptor-id>/<meta-suffix>/...`
/// so one caller's private metadata never lands in the global mirror
/// every other caller reads.
const PRIVATE_META_ROOT: &str = "v12/metadata-private";

/// The mirror directory `base_meta_dir` resolves to under `scope`.
///
/// * [`MetadataCacheScope::Public`] keeps the global directory unchanged
///   (the CLI and public routes).
/// * [`MetadataCacheScope::Private`] relocates it under
///   `v12/metadata-private/<descriptor-id>/` keyed by the descriptor id,
///   preserving the abbreviated/full/filtered split via the suffix after
///   `v12/`.
#[must_use]
pub fn scoped_meta_dir(scope: &MetadataCacheScope, base_meta_dir: &str) -> String {
    match scope {
        MetadataCacheScope::Public => base_meta_dir.to_string(),
        MetadataCacheScope::Private { descriptor_id } => {
            let suffix = base_meta_dir.strip_prefix("v12/").unwrap_or(base_meta_dir);
            format!("{PRIVATE_META_ROOT}/{descriptor_id}/{suffix}")
        }
    }
}

/// On-disk path of the JSONL document where pacquet mirrors a
/// package's registry metadata.
pub fn get_pkg_mirror_path(
    cache_dir: &Path,
    meta_dir: &str,
    registry: &str,
    pkg_name: &str,
) -> Result<PathBuf, EncodeRegistryError> {
    let registry_name = get_registry_name(registry)?;
    let encoded_name = encode_pkg_name(pkg_name);
    Ok(cache_dir
        .join(meta_dir)
        .join(registry_name)
        .join(format!("{encoded_name}.jsonl")))
}

/// Magic + format version. The trailing space separates it from the
/// two record lengths on the same line; see the module docs for why the
/// value stays `pnpm-meta-v1`.
const MIRROR_FORMAT_ID: &str = "pnpm-meta-v1";
/// Extension of the columnar sidecar written next to each `.jsonl`.
const COLUMNAR_SIDECAR_EXT: &str = "v3col";

/// Top-level packument fields persisted in the mirror's v1 JSON
/// index record, unchanged so pnpm v12 keeps reading the file.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct MirrorIndex {
    pub(super) name: String,
    #[serde(default, rename = "distTags")]
    pub(super) dist_tags: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) time: Option<HashMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) homepage: Option<String>,
    pub(super) versions: Vec<(String, u64, u32)>,
}

/// Error from [`save_meta_indexed`]'s record-encoding step.
#[derive(Debug, Display, Error, Diagnostic)]
#[display("Failed to encode mirror records: {_0}")]
#[diagnostic(code(ERR_PNPM_RESOLVING_NPM_RESOLVER_MIRROR_ENCODE))]
pub struct EncodeMetaError(#[error(source)] serde_json::Error);

impl EncodeMetaError {
    pub(crate) fn into_inner(self) -> serde_json::Error {
        self.0
    }
}

/// Atomically persist `meta` at `pkg_mirror` in the indexed format.
///
/// Version fragments come from [`PackageVersions::fragments`], for a
/// freshly-fetched packument these borrow the raw bytes the registry
/// served, so the write is one buffered pass with no re-serialization.
pub fn save_meta_indexed(
    pkg_mirror: &Path,
    meta: &Package,
    etag: Option<&str>,
    uncacheable: bool,
) -> Result<(), SaveMetaError> {
    save_meta_indexed_with_headers(pkg_mirror, meta, &MetaHeaders::new(meta, etag, uncacheable))
}

/// [`save_meta_indexed`] with the headers record given in full.
pub fn save_meta_indexed_with_headers(
    pkg_mirror: &Path,
    meta: &Package,
    headers: &MetaHeaders,
) -> Result<(), SaveMetaError> {
    let headers =
        serde_json::to_string(headers).map_err(EncodeMetaError).map_err(SaveMetaError::Encode)?;

    // A version manifest past the loader's fragment bound would be
    // persisted only to be skipped on every read; omit it so the saved and
    // served views agree.
    let fragments: Vec<_> = meta.versions
        .fragments()
        .filter(|(_, json)| u32::try_from(json.len()).is_ok_and(|len| len <= MAX_FRAGMENT_LEN))
        .collect();
    let mut offset = 0;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "`fragments` keeps only a fragment whose length fits `u32`"
    )]
    let spans: Vec<(String, u64, u32)> = fragments
        .iter()
        .map(|(version, json)| {
            let span = ((*version).clone(), offset, json.len() as u32);
            offset += json.len() as u64;
            span
        })
        .collect();

    let index = serde_json::to_string(&MirrorIndex {
        name: meta.name.clone(),
        dist_tags: meta.dist_tags.clone(),
        time: meta.time.as_deref().cloned(),
        homepage: meta.homepage.clone(),
        versions: spans.clone(),
    })
    .map_err(EncodeMetaError)
    .map_err(SaveMetaError::Encode)?;

    save_meta_with(pkg_mirror, |file| {
        let mut writer = BufWriter::new(file);
        writeln!(writer, "{MIRROR_FORMAT_ID} {} {}", headers.len(), index.len())?;
        writer.write_all(headers.as_bytes())?;
        writer.write_all(index.as_bytes())?;
        for (_, json) in &fragments {
            writer.write_all(json.as_bytes())?;
        }
        writer.flush()
    })?;

    // Best-effort sidecar: a write failure here leaves the v1 mirror
    // fully usable, just without the faster load path.
    write_columnar_sidecar(pkg_mirror, meta, &fragments, &spans, index.as_bytes());
    Ok(())
}

/// Write the columnar sidecar next to `pkg_mirror`, best-effort. The
/// sidecar's leading hash ties it to `index`, the v1 JSON index region
/// just written, so a stale sidecar is rejected on load.
fn write_columnar_sidecar(
    pkg_mirror: &Path,
    meta: &Package,
    fragments: &[(&String, std::borrow::Cow<'_, str>)],
    spans: &[(String, u64, u32)],
    index: &[u8],
) {
    if let Ok(blob) = encode_index_from_meta(meta, fragments, spans, index) {
        let _ = save_meta(&columnar_sidecar_path(pkg_mirror), &blob);
    }
}

/// Path of the columnar sidecar written next to `pkg_mirror`.
#[must_use]
pub fn columnar_sidecar_path(pkg_mirror: &Path) -> PathBuf {
    let mut name = pkg_mirror
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("mirror")
        .to_string();
    name.push('.');
    name.push_str(COLUMNAR_SIDECAR_EXT);
    pkg_mirror.with_file_name(name)
}

/// Atomically persist `meta` at `pkg_mirror` in pnpm's two-line
/// NDJSON mirror format.
pub fn save_meta_ndjson(
    pkg_mirror: &Path,
    meta: &Package,
    etag: Option<&str>,
    uncacheable: bool,
) -> Result<(), SaveMetaError> {
    save_meta_ndjson_with_headers(pkg_mirror, meta, &MetaHeaders::new(meta, etag, uncacheable))
}

/// [`save_meta_ndjson`] with the headers record given in full.
pub fn save_meta_ndjson_with_headers(
    pkg_mirror: &Path,
    meta: &Package,
    headers: &MetaHeaders,
) -> Result<(), SaveMetaError> {
    let headers =
        serde_json::to_vec(headers).map_err(EncodeMetaError).map_err(SaveMetaError::Encode)?;
    let mut body_meta = meta.clone();
    body_meta.etag = None;
    let body =
        serde_json::to_vec(&body_meta).map_err(EncodeMetaError).map_err(SaveMetaError::Encode)?;

    let mut bytes = Vec::with_capacity(headers.len() + 1 + body.len());
    bytes.extend_from_slice(&headers);
    bytes.push(b'\n');
    bytes.extend_from_slice(&body);
    save_meta(pkg_mirror, &bytes)
}

/// Strip full packuments down to the fields pnpm keeps when
/// `filterMetadata` is enabled.
pub fn clear_meta(meta: &Package) -> Result<Package, EncodeMetaError> {
    let mut versions = Map::new();
    for (version, json) in meta.versions.fragments() {
        let info: Value = serde_json::from_str(&json).map_err(EncodeMetaError)?;
        let Value::Object(info) = info else {
            continue;
        };
        let mut filtered = Map::new();
        for key in VERSION_KEYS {
            if let Some(value) = info.get(*key) {
                filtered.insert((*key).to_string(), value.clone());
            }
        }
        versions.insert(version.clone(), Value::Object(filtered));
    }

    let mut pkg = Map::new();
    pkg.insert("name".to_string(), Value::String(meta.name.clone()));
    pkg.insert(
        "dist-tags".to_string(),
        serde_json::to_value(&meta.dist_tags).map_err(EncodeMetaError)?,
    );
    pkg.insert("versions".to_string(), Value::Object(versions));
    if let Some(time) = meta.time.as_ref() {
        pkg.insert("time".to_string(), serde_json::to_value(&**time).map_err(EncodeMetaError)?);
    }
    if let Some(modified) = meta.modified.as_ref() {
        pkg.insert("modified".to_string(), Value::String(modified.clone()));
    }

    let mut cleared: Package = serde_json::from_value(Value::Object(pkg)).map_err(EncodeMetaError)?;
    cleared.etag.clone_from(&meta.etag);
    Ok(cleared)
}

/// One-time, best-effort raise of the process's soft `RLIMIT_NOFILE`
/// toward the hard limit. Loaded mirrors keep their file handle open
/// so version fragments can be read on demand without buffering the
/// body (see [`load_meta`]), which holds one descriptor per packument,
/// beyond the conservative soft defaults some platforms ship (256
/// on macOS, 1024 on several Linux distros) once a workspace consults
/// thousands of packuments. Raising the soft limit to the hard limit
/// needs no privileges; it is the same startup adjustment the Go
/// runtime performs.
#[cfg(unix)]
fn raise_open_file_limit_once() {
    static RAISE: std::sync::Once = std::sync::Once::new();
    RAISE.call_once(|| {
        const CEILING: u64 = 1 << 20;
        pnpm_ffi_process::raise_open_file_limit(CEILING);
    });
}

/// Windows has no `RLIMIT_NOFILE`; per-process handle capacity is far
/// above any realistic packument count.
#[cfg(not(unix))]
fn raise_open_file_limit_once() {}

/// Parse the `pnpm-meta-v<N> <headers_len> <index_len>` line.
/// `None` for anything else, including pnpm's NDJSON format.
pub(super) fn parse_format_line(line: &str) -> Option<(usize, usize)> {
    let rest = line.strip_prefix(MIRROR_FORMAT_ID)?.strip_prefix(' ')?;
    let (headers_len, index_len) = rest.split_once(' ')?;
    Some((headers_len.parse().ok()?, index_len.parse().ok()?))
}

/// Read the headers record without touching the full metadata body.
/// `None` for anything unreadable.
fn read_mirror_headers(file: &mut File) -> Option<MetaHeaders> {
    // Magic + two decimal lengths fit well inside this; the headers
    // record is ~100 bytes of etag + timestamp.
    let mut buf = [0u8; 1024];
    let filled = fill_probe(file, &mut buf)?;
    let chunk = &buf[..filled];
    let newline = chunk
        .iter()
        .position(|&byte| byte == b'\n')?;
    let line = std::str::from_utf8(&chunk[..newline]).ok()?;
    let Some((headers_len, _)) = parse_format_line(line) else {
        return serde_json::from_str(line).ok();
    };
    if headers_len > MAX_HEADERS_LEN {
        return None;
    }
    let headers_start = newline + 1;
    let headers_json =
        read_headers_json(file, chunk, headers_start, headers_start.checked_add(headers_len)?)?;
    serde_json::from_slice(&headers_json).ok()
}

/// Fill `buf` from `file` until it is full or the file ends.
fn fill_probe(file: &mut File, buf: &mut [u8]) -> Option<usize> {
    let mut filled = 0usize;
    while filled < buf.len() {
        let n = file.read(&mut buf[filled..]).ok()?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Some(filled)
}

/// The headers record, read past the probe buffer when it is larger.
fn read_headers_json<'c>(
    file: &mut File,
    chunk: &'c [u8],
    headers_start: usize,
    headers_end: usize,
) -> Option<std::borrow::Cow<'c, [u8]>> {
    if headers_end <= chunk.len() {
        return Some(std::borrow::Cow::Borrowed(&chunk[headers_start..headers_end]));
    }
    let mut rest = vec![0u8; headers_end - chunk.len()];
    file.read_exact(&mut rest).ok()?;
    let mut whole = chunk[headers_start..].to_vec();
    whole.extend_from_slice(&rest);
    Some(std::borrow::Cow::Owned(whole))
}

/// Read just the first line (headers JSON) of a mirror file. The
/// fetcher uses this to issue a conditional GET without paying the
/// full-body parse cost on a warm cache.
///
/// Returns `None` on any failure, missing file, unreadable header
/// line, parse error. The fetcher then proceeds without conditional
/// headers.
#[must_use]
pub fn load_meta_headers(pkg_mirror: &Path) -> Option<MetaHeaders> {
    let mut file = File::open(pkg_mirror).ok()?;
    read_mirror_headers(&mut file)
}

/// Read a mirror file's headers + index and reconstruct a [`Package`]
/// with its etag back-filled from the headers line.
///
/// For the indexed format only the header and index records are read
/// into memory; version fragments stay on disk behind the held-open
/// file handle ([`PackageVersions::from_file_spans`]), so a cache full
/// of multi-megabyte packuments costs their index size in resident
/// memory, not their body size. Past the held-handle budget (sized
/// from the descriptor limit) a load buffers its fragments instead of
/// keeping the file open. The legacy NDJSON format still parses the
/// whole body.
///
/// Returns `None` on missing file / malformed contents: the caller's
/// response to "couldn't read" is the same as "no cache".
#[must_use]
pub fn load_meta(pkg_mirror: &Path) -> Option<Package> {
    load_meta_with_hold_cap(pkg_mirror, held_mirror_file_cap())
}

/// Async sibling of [`load_meta`]. The body is a blocking
/// `fs::read_to_string` plus a `serde_json::from_str` that can chew
/// through a multi-KB to multi-MB packument body; neither yields, so
/// calling [`load_meta`] directly from an async task on the resolve
/// hot path blocks the tokio worker for the duration of the read +
/// parse. With hundreds of unique packuments per install, that
/// serializes the resolve walk against the size of the runtime's
/// worker pool. This wrapper dispatches the work to
/// [`tokio::task::spawn_blocking`] so the async scheduler keeps
/// progressing other resolves and HTTP fetches while one packument's
/// body parses on the blocking pool.
///
/// `JoinError` (panic in the blocking task) and `None` from
/// [`load_meta`] (missing / unreadable file) both collapse to
/// `None`. The caller's response to either is the same (fall
/// through to the network fetch) so distinguishing them is not
/// load-bearing.
///
/// Returns `None` immediately when `pkg_mirror` is `None`, skipping
/// the spawn-blocking dispatch entirely on the no-cache-dir branch.
pub async fn load_meta_async(pkg_mirror: Option<&Path>) -> Option<Package> {
    let pkg_mirror = pkg_mirror?.to_path_buf();
    tokio::task::spawn_blocking(move || load_meta(&pkg_mirror)).await.ok().flatten()
}

/// Async sibling of [`load_meta_headers`]. Same rationale as
/// [`load_meta_async`].
pub async fn load_meta_headers_async(pkg_mirror: Option<&Path>) -> Option<MetaHeaders> {
    let pkg_mirror = pkg_mirror?.to_path_buf();
    tokio::task::spawn_blocking(move || load_meta_headers(&pkg_mirror)).await.ok().flatten()
}

/// Atomic write: serialize to a sibling temp file, then `rename` it
/// over the target.
///
/// The rename is the only atomic step; an observer sees either the
/// old contents or the new ones, never a torn body line.
pub fn save_meta(pkg_mirror: &Path, contents: &[u8]) -> Result<(), SaveMetaError> {
    save_meta_with(pkg_mirror, |file| file.write_all(contents))
}

/// [`save_meta`] with the contents produced by `write` into the temp file.
fn save_meta_with(
    pkg_mirror: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<(), SaveMetaError> {
    #[cfg(test)]
    if let Some(error) = save_fail::forced_mirror_save_error(pkg_mirror) {
        return Err(error);
    }
    let dir = pkg_mirror.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)
        .map_err(|error| SaveMetaError::CreateDir { dir: dir.to_path_buf(), error })?;
    let temp = temp_sibling_path(pkg_mirror);
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|error| SaveMetaError::WriteTemp { temp: temp.clone(), error })?;
        let write_result = write(&mut file);
        drop(file);
        if let Err(error) = write_result {
            // Best-effort cleanup so a failed write (e.g. ENOSPC) does
            // not leave a partial temp file behind.
            let _ = fs::remove_file(&temp);
            return Err(SaveMetaError::WriteTemp { temp, error });
        }
    }
    fs::rename(&temp, pkg_mirror)
        .map_err(|error| {
            // Best-effort cleanup so a stale temp doesn't accumulate on
            // a rename failure (e.g. cross-device move on an unusual mount).
            let _ = fs::remove_file(&temp);
            SaveMetaError::Rename { temp, target: pkg_mirror.to_path_buf(), error }
        })?;
    Ok(())
}

/// Per-process atomic counter used to disambiguate concurrent
/// [`save_meta`] calls writing to sibling temp paths under the same
/// mirror directory. Pid + counter (a `<pid>.<counter>` suffix) is
/// enough to keep concurrent writers from colliding.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_sibling_path(target: &Path) -> PathBuf {
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = crate::process_id();
    let mut name = match target.file_name().and_then(|n| n.to_str()) {
        Some(name) => name.to_string(),
        None => "tmp".to_string(),
    };
    write!(name, ".{pid}.{counter}.tmp").unwrap();
    target.with_file_name(name)
}

#[cfg(test)]
mod tests;

const VERSION_KEYS: &[&str] = &[
    "name",
    "version",
    "bin",
    "directories",
    "devDependencies",
    "optionalDependencies",
    "dependencies",
    "peerDependencies",
    "dist",
    "engines",
    "peerDependenciesMeta",
    "cpu",
    "os",
    "libc",
    "deprecated",
    "bundleDependencies",
    "bundledDependencies",
    "hasInstallScript",
    "_npmUser",
];
