use super::{
    MAX_FRAGMENT_LEN,
    MAX_HEADERS_LEN,
    MAX_INDEX_LEN,
    MetaHeaders,
    MirrorIndex,
    parse_format_line,
    raise_open_file_limit_once,
    read_mirror_headers,
};
use pnpm_registry::{
    DerivedPackuments,
    MirrorFile,
    Package,
    PackageVersions,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    fs::File,
    io::Read,
    path::Path,
    sync::Arc,
};

/// Result of probing a package mirror file's existence and headers.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) enum MirrorProbe {
    /// The mirror file has not been checked on disk yet.
    #[default]
    Unprobed,
    /// No mirror path is configured, or the mirror file does not exist.
    Missing,
    /// The mirror file exists on disk; `headers` is `Some` when its header line parsed.
    Present { headers: Option<MetaHeaders>, mtime: Option<jiff::Timestamp> },
}

impl MirrorProbe {
    pub(crate) fn headers(&self) -> Option<&MetaHeaders> {
        match self {
            MirrorProbe::Present { headers, .. } => headers.as_ref(),
            MirrorProbe::Unprobed | MirrorProbe::Missing => None,
        }
    }

    pub(crate) fn into_headers(self) -> Option<MetaHeaders> {
        match self {
            MirrorProbe::Present { headers, .. } => headers,
            MirrorProbe::Unprobed | MirrorProbe::Missing => None,
        }
    }

    pub(crate) fn is_missing(&self) -> bool {
        matches!(self, MirrorProbe::Missing)
    }
}

pub(super) fn probe_meta_headers(pkg_mirror: &Path) -> MirrorProbe {
    let opened = File::open(pkg_mirror);
    #[cfg(test)]
    super::test_stats::record_header_probe(pkg_mirror);
    let mut file = match opened {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return MirrorProbe::Missing,
        Err(_) => return MirrorProbe::Present { headers: None, mtime: None },
    };
    let headers = read_mirror_headers(&mut file);
    MirrorProbe::Present { headers, mtime: None }
}

pub(super) fn load_meta_with_hold_cap(pkg_mirror: &Path, hold_cap: usize) -> Option<Package> {
    load_meta_with_probe_with_hold_cap(pkg_mirror, hold_cap).0
}

pub(super) fn load_meta_with_probe_with_hold_cap(
    pkg_mirror: &Path,
    hold_cap: usize,
) -> (Option<Package>, MirrorProbe) {
    raise_open_file_limit_once();
    let opened = File::open(pkg_mirror);
    #[cfg(test)]
    super::test_stats::record_meta_load(pkg_mirror);
    let mut file = match opened {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (None, MirrorProbe::Missing);
        }
        Err(_) => return (None, MirrorProbe::Present { headers: None, mtime: None }),
    };
    // The magic line plus the two length fields fit well inside this.
    let mut prefix = [0u8; 256];
    let Some(filled) = read_prefix(&mut file, &mut prefix) else {
        return (None, MirrorProbe::Present { headers: None, mtime: None });
    };
    let Some(layout) = mirror_layout(&prefix[..filled]) else {
        return (None, MirrorProbe::Present { headers: None, mtime: None });
    };
    let Some(layout) = layout else {
        let (meta, headers) = match load_legacy_ndjson_meta_with_headers(pkg_mirror) {
            Some((meta, headers)) => (Some(meta), Some(headers)),
            None => (None, None),
        };
        return (meta, MirrorProbe::Present { headers, mtime: None });
    };
    load_indexed_meta_with_probe(file, &prefix[..filled], &layout, hold_cap)
}

fn load_indexed_meta_with_probe(
    mut file: File,
    prefix: &[u8],
    layout: &MirrorLayout,
    hold_cap: usize,
) -> (Option<Package>, MirrorProbe) {
    let Some(records) = read_mirror_records(&mut file, prefix, layout) else {
        return (None, MirrorProbe::Present { headers: None, mtime: None });
    };
    let probe =
        MirrorProbe::Present { headers: Some(records.headers.clone()), mtime: records.mtime };
    let Some(spans) =
        absolute_spans(records.index.versions, layout.fragment_base, records.file_size)
    else {
        return (None, probe);
    };
    let versions = match MirrorFile::try_hold(file, hold_cap) {
        Ok(held) => PackageVersions::from_file_spans(&held, spans),
        Err(file) => match buffer_fragments(&file, spans) {
            Some(versions) => versions,
            None => return (None, probe),
        },
    };
    let meta = build_loaded_package(
        records.index.name,
        records.index.dist_tags,
        versions,
        records.index.time.map(Arc::new),
        records.headers,
        records.index.homepage,
    );
    (Some(meta), probe)
}

pub(super) fn build_loaded_package(
    name: String,
    dist_tags: HashMap<String, String>,
    versions: PackageVersions,
    time: Option<Arc<HashMap<String, Value>>>,
    headers: MetaHeaders,
    homepage: Option<String>,
) -> Package {
    Package {
        name,
        dist_tags,
        versions,
        time,
        modified: headers.modified,
        etag: headers.etag,
        homepage,
        mutex: Arc::default(),
        derived: DerivedPackuments::default(),
    }
}

/// Where the headers and index records sit in a mirror file, per its
/// magic line.
pub(super) struct MirrorLayout {
    pub(super) headers_start: usize,
    pub(super) index_start: usize,
    pub(super) fragment_base: usize,
}

/// `None` for an unreadable prefix, `Some(None)` for the legacy NDJSON
/// format. Each declared length is bounded before the layout is
/// trusted.
#[expect(
    clippy::option_option,
    reason = "outer `None` is an unreadable prefix, inner `None` the legacy NDJSON format"
)]
pub(super) fn mirror_layout(prefix: &[u8]) -> Option<Option<MirrorLayout>> {
    let newline = prefix
        .iter()
        .position(|&byte| byte == b'\n')?;
    let line = std::str::from_utf8(&prefix[..newline]).ok()?;
    let Some((headers_len, index_len)) = parse_format_line(line) else {
        return Some(None);
    };
    if headers_len > MAX_HEADERS_LEN || index_len > MAX_INDEX_LEN {
        return None;
    }
    let headers_start = newline + 1;
    let index_start = headers_start.checked_add(headers_len)?;
    Some(Some(MirrorLayout {
        headers_start,
        index_start,
        fragment_base: index_start.checked_add(index_len)?,
    }))
}

struct MirrorRecords {
    headers: MetaHeaders,
    index: MirrorIndex,
    file_size: u64,
    mtime: Option<jiff::Timestamp>,
}

/// Read the rest of the headers + index records, requiring the whole
/// region to fit inside the actual file before allocating a buffer for
/// it; the file's fragment section is only buffered on the held-handle
/// fallback.
fn read_mirror_records(
    file: &mut File,
    prefix: &[u8],
    layout: &MirrorLayout,
) -> Option<MirrorRecords> {
    let file_meta = file.metadata().ok()?;
    let file_size = file_meta.len();
    let mtime = file_meta
        .modified()
        .ok()
        .map(jiff::Timestamp::try_from)
        .and_then(Result::ok);
    if u64::try_from(layout.fragment_base).ok()? > file_size {
        return None;
    }
    let mut records =
        vec![0u8; layout.fragment_base.checked_sub(prefix.len().min(layout.fragment_base))?];
    file.read_exact(&mut records).ok()?;
    let mut prefixed = Vec::with_capacity(layout.fragment_base);
    prefixed.extend_from_slice(&prefix[..prefix.len().min(layout.fragment_base)]);
    prefixed.extend_from_slice(&records);
    let headers: MetaHeaders =
        serde_json::from_slice(prefixed.get(layout.headers_start..layout.index_start)?).ok()?;
    let index: MirrorIndex =
        serde_json::from_slice(prefixed.get(layout.index_start..layout.fragment_base)?).ok()?;
    Some(MirrorRecords { headers, index, file_size, mtime })
}

/// Rebase the relative spans and reject any that fall outside the file,
/// a truncated or hand-edited mirror reads as a miss rather than
/// handing out garbage fragments later.
pub(super) fn absolute_spans(
    versions: Vec<(String, u64, u32)>,
    fragment_base: usize,
    file_size: u64,
) -> Option<Vec<(String, u64, u32)>> {
    let mut spans = Vec::with_capacity(versions.len());
    for (version, offset, len) in versions {
        // A span past the fragment bound reads as an absent version
        // (the same contract as an undecodable fragment) rather than
        // rejecting the whole document: the bound exists to stop a
        // corrupt index from driving huge hydration allocations, and
        // the writer never persists such fragments.
        if len > MAX_FRAGMENT_LEN {
            continue;
        }
        let absolute = (fragment_base as u64).checked_add(offset)?;
        if absolute.checked_add(u64::from(len))? > file_size {
            return None;
        }
        spans.push((version, absolute, len));
    }
    Some(spans)
}

/// Held-handle budget exhausted (an unusually low descriptor limit, or an
/// install consulting more packuments than the cap): buffer this mirror's
/// fragments and close the file, so a full cache can never make `File::open`
/// fail elsewhere and turn present mirrors into cache misses.
///
/// A span that cannot be read or is not JSON makes the whole mirror a cache
/// miss, as it would through the held handle once the version hydrates.
///
/// Each validated span is read with its own positioned read: reading the
/// contiguous fragment region would let a corrupt index's sparse gaps
/// inflate the buffer far past the real fragment bytes. The budget bounds
/// the total even against an index whose spans overlap or repeat.
pub(super) fn buffer_fragments(
    file: &File,
    spans: Vec<(String, u64, u32)>,
) -> Option<PackageVersions> {
    const MAX_EAGER_FRAGMENT_TOTAL: u64 = 1 << 30;
    let mut budget = MAX_EAGER_FRAGMENT_TOTAL;
    let mut raw_fragments = Vec::with_capacity(spans.len());
    for (version, absolute, len) in spans {
        budget = budget.checked_sub(u64::from(len))?;
        let mut bytes = vec![0u8; len as usize];
        pnpm_registry::read_exact_at(file, &mut bytes, absolute).ok()?;
        let json = String::from_utf8(bytes).ok()?;
        let raw = serde_json::from_str::<Box<serde_json::value::RawValue>>(&json).ok()?;
        raw_fragments.push((version, raw));
    }
    Some(PackageVersions::from_buffered_mirror_fragments(raw_fragments))
}

/// A legacy NDJSON mirror: the whole body after the header line is the
/// packument.
pub(super) fn load_legacy_ndjson_meta_with_headers(
    pkg_mirror: &Path,
) -> Option<(Package, MetaHeaders)> {
    let contents = fs::read(pkg_mirror).ok()?;
    let newline = contents
        .iter()
        .position(|&byte| byte == b'\n')?;
    let headers: MetaHeaders = serde_json::from_slice(&contents[..newline]).ok()?;
    let mut meta: Package = serde_json::from_slice(&contents[newline + 1..]).ok()?;
    meta.etag.clone_from(&headers.etag);
    meta.modified = meta.modified.or_else(|| headers.modified.clone());
    Some((meta, headers))
}

/// Fill `prefix` from the head of the file, returning how many bytes
/// arrived before EOF.
pub(super) fn read_prefix(file: &mut File, prefix: &mut [u8]) -> Option<usize> {
    let mut filled = 0usize;
    while filled < prefix.len() {
        let read = file.read(&mut prefix[filled..]).ok()?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Some(filled)
}

/// How many mirror files [`load_meta`](super::load_meta) may keep open at once. Sized
/// from the post-raise soft descriptor limit with headroom for the
/// rest of the install (sockets, tarball extraction, store writes);
/// loads beyond the cap buffer their fragments instead of holding a
/// handle.
pub(super) fn held_mirror_file_cap() -> usize {
    static CAP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        raise_open_file_limit_once();
        soft_open_file_limit()
            .map(|soft| (soft / 2).min(1 << 19))
            .unwrap_or(1 << 19)
    })
}

#[cfg(unix)]
pub(super) fn soft_open_file_limit() -> Option<usize> {
    pnpm_ffi_process::soft_open_file_limit()
}

/// Windows has no `RLIMIT_NOFILE`; the per-process handle capacity is
/// far above the cap's upper clamp.
#[cfg(not(unix))]
pub(super) fn soft_open_file_limit() -> Option<usize> {
    None
}
