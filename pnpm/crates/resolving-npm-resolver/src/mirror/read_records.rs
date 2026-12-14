use super::{
    Arc,
    DerivedPackuments,
    File,
    IndexRecord,
    MAX_FRAGMENT_LEN,
    MAX_HEADERS_LEN,
    MAX_INDEX_LEN,
    MAX_SIDECAR_LEN,
    MetaHeaders,
    MirrorFile,
    Package,
    PackageVersions,
    Path,
    Read,
    columnar_sidecar_path,
    fs,
    parse_columnar_index,
    parse_format_line,
    parse_v1_index,
    raise_open_file_limit_once,
};

pub(super) fn load_meta_with_hold_cap(pkg_mirror: &Path, hold_cap: usize) -> Option<Package> {
    raise_open_file_limit_once();
    let mut file = File::open(pkg_mirror).ok()?;
    // The magic line plus the two length fields fit well inside this.
    let mut prefix = [0u8; 256];
    let filled = read_prefix(&mut file, &mut prefix)?;
    let Some(layout) = mirror_layout(&prefix[..filled])? else {
        return load_legacy_ndjson_meta(pkg_mirror);
    };
    let (headers, index, spans) =
        read_indexed_head(pkg_mirror, &mut file, &prefix[..filled], &layout)?;
    let versions = match MirrorFile::try_hold(file, hold_cap) {
        Ok(held) => PackageVersions::from_file_spans(&held, spans),
        Err(file) => buffer_fragments(&file, spans)?,
    };

    let mut meta = Package {
        name: index.name,
        dist_tags: index.dist_tags,
        versions,
        time: index.time.map(Arc::new),
        modified: headers.modified,
        etag: headers.etag,
        homepage: index.homepage,
        mutex: Arc::default(),
        derived: DerivedPackuments::default(),
    };
    // A sidecar record already carries the completeness outcome, so the
    // per-version re-check is skipped; v1 and NDJSON still derive it.
    if !index.completeness_checked {
        meta.drop_incomplete_publish_times();
    }
    Some(meta)
}

/// Headers, chosen index record, absolute fragment spans and file size
/// for an indexed mirror.
fn read_indexed_head(
    pkg_mirror: &Path,
    file: &mut File,
    prefix: &[u8],
    layout: &MirrorLayout,
) -> Option<(MetaHeaders, IndexRecord, Spans)> {
    let (headers, records, file_size) = read_mirror_records(file, prefix, layout)?;
    let v1_index = records.get(layout.index_start..layout.fragment_base)?;
    let (index, spans) = load_index_and_spans(pkg_mirror, v1_index, layout, file_size)?;
    Some((headers, index, spans))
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

/// Read the rest of the headers + index records, requiring the whole
/// region to fit inside the actual file before allocating a buffer for
/// it; the file's fragment section is only buffered on the held-handle
/// fallback.
pub(super) fn read_mirror_records(
    file: &mut File,
    prefix: &[u8],
    layout: &MirrorLayout,
) -> Option<(MetaHeaders, Vec<u8>, u64)> {
    let file_size = file.metadata().ok()?.len();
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
    Some((headers, prefixed, file_size))
}

/// Pick the index record and its absolute spans: the columnar sidecar
/// when it matches this mirror's v1 index and its spans validate, the v1
/// JSON index otherwise. A sidecar whose spans fall outside the file is
/// rejected here, not later, so an intact mirror never becomes a miss
/// because of a damaged sidecar.
type Spans = Vec<(String, u64, u32)>;

fn load_index_and_spans(
    pkg_mirror: &Path,
    v1_index: &[u8],
    layout: &MirrorLayout,
    file_size: u64,
) -> Option<(IndexRecord, Spans)> {
    if let Some(sidecar) = read_sidecar_capped(&columnar_sidecar_path(pkg_mirror))
        && let Some(record) = parse_columnar_index(&sidecar, v1_index)
        && let Some(spans) =
            absolute_spans(record.versions.clone(), layout.fragment_base, file_size, true)
    {
        return Some((record, spans));
    }
    let record = parse_v1_index(v1_index)?;
    let spans = absolute_spans(record.versions.clone(), layout.fragment_base, file_size, false)?;
    Some((record, spans))
}

/// Read the columnar sidecar capped at [`MAX_SIDECAR_LEN`], enforced
/// while reading (not just via a pre-read size check, so a file that
/// grows mid-read is still bounded). An unreadable or over-limit sidecar
/// is treated as absent, so the load falls back to the v1 index.
fn read_sidecar_capped(path: &Path) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(u64::try_from(MAX_SIDECAR_LEN).ok()? + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_SIDECAR_LEN {
        return None;
    }
    Some(bytes)
}

/// Rebase the relative spans and reject any that fall outside the file,
/// a truncated or hand-edited mirror reads as a miss rather than
/// handing out garbage fragments later. In `strict` mode (the columnar
/// sidecar) a row the validation drops rejects the whole index, so a
/// damaged sidecar falls back to the intact v1 index instead of
/// silently serving a reduced version set; the v1 path keeps its
/// skip policy.
pub(super) fn absolute_spans(
    versions: Vec<(String, u64, u32)>,
    fragment_base: usize,
    file_size: u64,
    strict: bool,
) -> Option<Vec<(String, u64, u32)>> {
    let mut spans = Vec::with_capacity(versions.len());
    for (version, offset, len) in versions {
        // A span past the fragment bound reads as an absent version
        // (the same contract as an undecodable fragment) rather than
        // rejecting the whole document: the bound exists to stop a
        // corrupt index from driving huge hydration allocations, and
        // the writer never persists such fragments.
        if len > MAX_FRAGMENT_LEN {
            if strict {
                return None;
            }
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
pub(super) fn load_legacy_ndjson_meta(pkg_mirror: &Path) -> Option<Package> {
    let contents = fs::read(pkg_mirror).ok()?;
    let newline = contents
        .iter()
        .position(|&byte| byte == b'\n')?;
    let headers: MetaHeaders = serde_json::from_slice(&contents[..newline]).ok()?;
    let mut meta: Package = serde_json::from_slice(&contents[newline + 1..]).ok()?;
    meta.etag = headers.etag;
    meta.modified = meta.modified.or(headers.modified);
    meta.drop_incomplete_publish_times();
    Some(meta)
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
