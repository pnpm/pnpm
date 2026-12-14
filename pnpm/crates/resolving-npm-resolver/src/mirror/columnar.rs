//! The `pnpm-meta-v3` columnar sidecar record (pnpm/tasks#328, option 3).
//!
//! A binary, column-oriented index: one length-prefixed string table
//! holds every version string (lexically sorted), and fixed-width
//! columns carry each version's fragment offset, fragment length and
//! publish time in Unix nanoseconds. A load bounds-checks the bytes
//! instead of deserializing the mirror's v1 JSON index, so a warm
//! mirror never pays the full index parse.
//!
//! Layout (all integers little-endian):
//!
//! ```text
//! 32 bytes sha256 of the mirror's v1 JSON index region
//! 32 bytes sha256 of the payload below
//! u32 name_len | name utf8
//! u32 dist_tags_json_len | dist_tags JSON
//! u32 homepage_json_len (0 = none) | bytes
//! u32 reserved_time_json_len (0 = none) | bytes
//! u32 version_count
//! u32 string_table_len | string_table   # per version: u16 len + utf8
//! version_count * u64 fragment_offset  # relative to the fragment section
//! version_count * u32 fragment_len
//! version_count * i64 time_nanos        # -1 = absent
//! u8 time_complete
//! ```
//!
//! The leading hash ties the sidecar to the exact `.jsonl` index it was
//! written for, and the second hash covers the sidecar's own payload, so
//! a sidecar left behind by an older mirror or edited in place is
//! rejected and the load falls back to the v1 JSON index. Every offset
//! and length is bounds-checked against the blob and the file, so a
//! truncated or damaged mirror reads as a cache miss, never as garbage.

pub(super) use writer::encode_index_from_meta;

use std::collections::HashMap;

use serde_json::Value;
use sha2::{
    Digest,
    Sha256,
};

mod reader;
mod writer;
use reader::Reader;

use super::MirrorIndex;

const ABSENT_TIME: i64 = -1;

/// An index record normalized for reconstruction into a
/// [`pnpm_registry::Package`], whichever format version it was read
/// from. `time` is already normalized: the completeness decision a v1
/// load would re-derive is folded in, and `completeness_checked` tells
/// the loader whether
/// [`pnpm_registry::Package::drop_incomplete_publish_times`] still
/// needs to run.
pub(super) struct IndexRecord {
    pub(super) name: String,
    pub(super) dist_tags: HashMap<String, String>,
    pub(super) time: Option<HashMap<String, Value>>,
    pub(super) homepage: Option<String>,
    pub(super) versions: Vec<(String, u64, u32)>,
    pub(super) completeness_checked: bool,
}

impl IndexRecord {
    pub(super) fn from_v1(index: MirrorIndex) -> Self {
        IndexRecord {
            name: index.name,
            dist_tags: index.dist_tags,
            time: index.time,
            homepage: index.homepage,
            versions: index.versions,
            completeness_checked: false,
        }
    }
}

/// Parse a v1 JSON index record (the `.jsonl` index region). `None` for
/// an undecodable record, which reads as a cache miss.
pub(super) fn parse_v1_index(bytes: &[u8]) -> Option<IndexRecord> {
    serde_json::from_slice::<MirrorIndex>(bytes).ok().map(IndexRecord::from_v1)
}

/// Parse a columnar index blob, requiring `index_region` (the mirror's
/// v1 JSON index record) to hash to the blob's leading digest. `None` on
/// any mismatch, bounds or decode failure, which the loader treats as a
/// fall back to the v1 index, never as garbage.
pub(super) fn parse_columnar_index(bytes: &[u8], index_region: &[u8]) -> Option<IndexRecord> {
    let mut reader = Reader { bytes, pos: 0 };
    let index_hash = reader.take(32)?;
    if index_hash != Sha256::digest(index_region).as_slice() {
        return None;
    }
    let payload_hash = reader.take(32)?;
    if payload_hash != Sha256::digest(&bytes[64..]).as_slice() {
        return None;
    }
    let header = parse_header(&mut reader)?;
    // Every row needs at least its u16 string-table prefix plus its
    // fixed-width column bytes, so a corrupt count is rejected against
    // the blob size before any capacity allocation.
    const MIN_ROW_BYTES: usize = 2 + 8 + 4 + 8;
    if header.version_count.checked_mul(MIN_ROW_BYTES)? > bytes.len() {
        return None;
    }
    let versions = parse_string_table(header.version_count, header.string_table)?;
    let columns = parse_columns(&mut reader, header.version_count)?;
    let time_complete = reader.take_u8()? != 0;
    if reader.pos != bytes.len() {
        return None;
    }
    assemble(&header, versions, columns, time_complete)
}

struct Header<'a> {
    name: &'a str,
    dist_tags_json: &'a [u8],
    homepage_json: Option<&'a [u8]>,
    reserved_time_json: Option<&'a [u8]>,
    version_count: usize,
    string_table: &'a [u8],
}

fn parse_header<'a>(reader: &mut Reader<'a>) -> Option<Header<'a>> {
    let name_len = reader.take_u32()? as usize;
    let name = std::str::from_utf8(reader.take(name_len)?).ok()?;
    let dist_tags_json = reader.take_bytes()?;
    let homepage_json = reader.take_optional_bytes()?;
    let reserved_time_json = reader.take_optional_bytes()?;
    let version_count = reader.take_u32()? as usize;
    let string_table_len = reader.take_u32()? as usize;
    let string_table = reader.take(string_table_len)?;
    Some(Header {
        name,
        dist_tags_json,
        homepage_json,
        reserved_time_json,
        version_count,
        string_table,
    })
}

fn parse_string_table(version_count: usize, string_table: &[u8]) -> Option<Vec<String>> {
    // Every row needs at least its u16 length prefix, so a bogus count
    // cannot drive a huge allocation before the first bounds check.
    if version_count.checked_mul(2)? > string_table.len() {
        return None;
    }
    let mut table = Reader { bytes: string_table, pos: 0 };
    let mut versions = Vec::with_capacity(version_count);
    for _ in 0..version_count {
        versions.push(table.take_str()?.to_string());
    }
    if table.pos != string_table.len() {
        return None;
    }
    Some(versions)
}

struct Columns {
    offsets: Vec<u64>,
    lens: Vec<u32>,
    time_nanos: Vec<i64>,
}

fn parse_columns(reader: &mut Reader<'_>, version_count: usize) -> Option<Columns> {
    // 8 (offset) + 4 (len) + 8 (nanos) bytes per row, plus the trailing
    // completeness flag, must fit in what is left before allocating.
    const ROW_BYTES: usize = 8 + 4 + 8;
    let needed = version_count.checked_mul(ROW_BYTES)?.checked_add(1)?;
    if needed > reader.bytes.len() - reader.pos {
        return None;
    }
    let mut offsets = Vec::with_capacity(version_count);
    let mut lens = Vec::with_capacity(version_count);
    let mut time_nanos = Vec::with_capacity(version_count);
    for _ in 0..version_count {
        offsets.push(reader.take_u64()?);
    }
    for _ in 0..version_count {
        lens.push(reader.take_u32()?);
    }
    for _ in 0..version_count {
        time_nanos.push(reader.take_i64()?);
    }
    Some(Columns { offsets, lens, time_nanos })
}

fn assemble(
    header: &Header<'_>,
    version_strings: Vec<String>,
    columns: Columns,
    time_complete: bool,
) -> Option<IndexRecord> {
    let versions: Vec<(String, u64, u32)> = version_strings
        .into_iter()
        .zip(columns.offsets)
        .zip(columns.lens)
        .map(|((version, offset), len)| (version, offset, len))
        .collect();
    let dist_tags = serde_json::from_slice(header.dist_tags_json).ok()?;
    let homepage = match header.homepage_json {
        Some(bytes) => Some(serde_json::from_slice(bytes).ok()?),
        None => None,
    };
    let time =
        assemble_time(header.reserved_time_json, &versions, &columns.time_nanos, time_complete)
            .ok()?;
    Some(IndexRecord {
        name: header.name.to_string(),
        dist_tags,
        time,
        homepage,
        versions,
        completeness_checked: true,
    })
}

/// A present-but-undecodable JSON record: the whole sidecar is rejected.
struct InvalidRecord;

/// The `time` map of a package with no version rows, where only the
/// reserved (non-version) entries can exist.
fn reserved_time_only(
    reserved_time_json: Option<&[u8]>,
    time_complete: bool,
) -> Result<Option<HashMap<String, Value>>, InvalidRecord> {
    Ok(match reserved_time_json {
        Some(bytes) => Some(serde_json::from_slice(bytes).map_err(|_| InvalidRecord)?),
        // The writer flags a supplied-but-empty map as complete, so
        // restore it as an empty map rather than dropping it.
        None if time_complete => Some(HashMap::new()),
        None => None,
    })
}

/// One version row's publish time: nanoseconds back to the original stamp.
fn version_time(nanos: i64) -> Result<Value, InvalidRecord> {
    // A complete map has a time for every version; an absent entry here
    // means the sidecar was damaged (the writer never emits one), so
    // reject it and let the v1 index keep the original.
    if nanos == ABSENT_TIME {
        return Err(InvalidRecord);
    }
    let timestamp = jiff::Timestamp::from_nanosecond(i128::from(nanos)).map_err(|_| InvalidRecord)?;
    Ok(Value::String(pnpm_time::format_nanos(timestamp)))
}

fn assemble_time(
    reserved_time_json: Option<&[u8]>,
    versions: &[(String, u64, u32)],
    time_nanos: &[i64],
    time_complete: bool,
) -> Result<Option<HashMap<String, Value>>, InvalidRecord> {
    if versions.is_empty() {
        return reserved_time_only(reserved_time_json, time_complete);
    }
    if !time_complete {
        return Ok(None);
    }
    let mut map = HashMap::with_capacity(versions.len());
    for ((version, _, _), nanos) in versions.iter().zip(time_nanos) {
        map.insert(version.clone(), version_time(*nanos)?);
    }
    if let Some(bytes) = reserved_time_json {
        let reserved: HashMap<String, Value> =
            serde_json::from_slice(bytes).map_err(|_| InvalidRecord)?;
        for (key, value) in reserved {
            map.insert(key, value);
        }
    }
    Ok(Some(map))
}
