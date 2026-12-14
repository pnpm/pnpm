//! The encode side of the columnar index: build the per-version rows
//! from a fetched packument and serialize them after the layout described
//! in [`super`].

use std::collections::HashMap;

use serde_json::Value;
use sha2::{
    Digest,
    Sha256,
};

use pnpm_registry::Package;

use super::{
    super::EncodeMetaError,
    ABSENT_TIME,
};

/// A packument's fragments as `(version, json)` pairs, borrowed from
/// [`pnpm_registry::PackageVersions::fragments`].
type Fragments<'a> = [(&'a String, std::borrow::Cow<'a, str>)];

/// The small JSON records carried alongside the columns.
struct JsonRecords {
    dist_tags: Vec<u8>,
    homepage: Option<Vec<u8>>,
    reserved_time: Option<Vec<u8>>,
}

/// Build and encode the v3 columnar index for `meta`, whose fragments
/// are `fragments` with spans `spans` (aligned, same order). `index_region`
/// is the mirror's v1 JSON index record; its hash leads the sidecar so a
/// stale sidecar is rejected on load.
pub(crate) fn encode_index_from_meta(
    meta: &Package,
    fragments: &Fragments<'_>,
    spans: &[(String, u64, u32)],
    index_region: &[u8],
) -> Result<Vec<u8>, EncodeMetaError> {
    let input = build_columnar_input(meta, fragments, spans, index_region)?;
    Ok(encode_columnar_index(&input))
}

/// Version rows plus their aligned completeness flag.
struct PreparedEntries {
    rows: Vec<(String, u64, u32, Option<i64>)>,
    time_complete: bool,
}

fn prepare_entries(
    meta: &Package,
    fragments: &Fragments<'_>,
    spans: &[(String, u64, u32)],
) -> PreparedEntries {
    let time_map = meta.time.as_deref();
    let mut rows = collect_entries(time_map, fragments, spans);
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    let time_complete = time_complete(time_map, &rows);
    PreparedEntries { rows, time_complete }
}

fn build_columnar_input(
    meta: &Package,
    fragments: &Fragments<'_>,
    spans: &[(String, u64, u32)],
    index_region: &[u8],
) -> Result<ColumnarInput, EncodeMetaError> {
    let prepared = prepare_entries(meta, fragments, spans);
    if prepared.rows
        .iter()
        .any(|(version, _, _, _)| version.len() > usize::from(u16::MAX))
    {
        return Err(EncodeMetaError(serde::ser::Error::custom(
            "version string longer than the u16 string-table prefix",
        )));
    }
    let span_keys: std::collections::HashSet<&str> = prepared.rows
        .iter()
        .map(|(version, _, _, _)| version.as_str())
        .collect();
    ensure_times_losslessly_encodable(meta.time.as_deref(), &span_keys)?;
    let records = json_records(meta, meta.time.as_deref(), &span_keys)?;
    let versions: Vec<(String, u64, u32)> = prepared.rows
        .iter()
        .map(|(version, offset, len, _)| (version.clone(), *offset, *len))
        .collect();
    let time_nanos: Vec<Option<i64>> = prepared.rows
        .iter()
        .map(|(_, _, _, nanos)| *nanos)
        .collect();
    Ok(ColumnarInput {
        index_hash: Sha256::digest(index_region).into(),
        name: meta.name.clone(),
        dist_tags_json: records.dist_tags,
        homepage_json: records.homepage,
        reserved_time_json: records.reserved_time,
        versions,
        time_nanos,
        time_complete: prepared.time_complete,
    })
}

/// The small JSON records carried alongside the columns: dist-tags,
/// optional homepage and the non-version `time` entries.
fn json_records(
    meta: &Package,
    time_map: Option<&HashMap<String, Value>>,
    span_keys: &std::collections::HashSet<&str>,
) -> Result<JsonRecords, EncodeMetaError> {
    let dist_tags_json = serde_json::to_vec(&meta.dist_tags).map_err(EncodeMetaError)?;
    let homepage_json = match meta.homepage.as_ref() {
        Some(homepage) => Some(serde_json::to_vec(homepage).map_err(EncodeMetaError)?),
        None => None,
    };
    let reserved_time = reserved_time_json(time_map, span_keys)?;
    Ok(JsonRecords { dist_tags: dist_tags_json, homepage: homepage_json, reserved_time })
}

/// `(version, fragment_offset, fragment_len, publish_nanos)` per fragment.
fn collect_entries(
    time_map: Option<&HashMap<String, Value>>,
    fragments: &Fragments<'_>,
    spans: &[(String, u64, u32)],
) -> Vec<(String, u64, u32, Option<i64>)> {
    fragments
        .iter()
        .zip(spans.iter())
        .map(|((version, _), (_, offset, len))| {
            let nanos = time_map.and_then(|time| {
                time.get(*version)
                    .and_then(Value::as_str)
                    .filter(|stamp| !stamp.is_empty())
                    .and_then(pnpm_time::parse_packument_timestamp)
                    .map(jiff::Timestamp::as_nanosecond)
                    .map(i64::try_from)
                    .and_then(Result::ok)
            });
            ((*version).clone(), *offset, *len, nanos)
        })
        .collect()
}

/// A publish timestamp must survive the nanosecond column losslessly:
/// `Package::time` promises timestamps as the registry reported them, so
/// a version's time that fails to parse, falls outside the i64
/// nanosecond range (before ~1677 or after ~2262), or would format back
/// to a different spelling (a noncanonical one the nanosecond column
/// cannot reproduce, like second-only or date-only precision) makes
/// the whole sidecar lossy. Skipping the sidecar keeps the v1 index
/// authoritative, so the exact string survives.
fn ensure_times_losslessly_encodable(
    time_map: Option<&HashMap<String, Value>>,
    span_keys: &std::collections::HashSet<&str>,
) -> Result<(), EncodeMetaError> {
    let Some(time) = time_map else {
        return Ok(());
    };
    for (version, value) in time {
        if !span_keys.contains(version.as_str()) {
            continue;
        }
        let Some(stamp) = value
            .as_str()
            .filter(|stamp| !stamp.is_empty())
        else {
            continue;
        };
        let custom = |reason: &str| {
            EncodeMetaError(serde::ser::Error::custom(format!(
                "publish time of {version} cannot be stored losslessly: {reason}",
            )))
        };
        let Some(timestamp) = pnpm_time::parse_packument_timestamp(stamp) else {
            return Err(custom("not a parseable timestamp"));
        };
        if i64::try_from(timestamp.as_nanosecond()).is_err() {
            return Err(custom("outside the i64 nanosecond range"));
        }
        if pnpm_time::format_nanos(timestamp) != stamp {
            return Err(custom("formatting would change the registry's spelling"));
        }
    }
    Ok(())
}

fn time_complete(
    time_map: Option<&HashMap<String, Value>>,
    entries: &[(String, u64, u32, Option<i64>)],
) -> bool {
    time_map.is_some_and(|time| {
        entries
            .iter()
            .all(|(version, _, _, _)| {
                time.get(version)
                    .and_then(Value::as_str)
                    .is_some_and(|stamp| !stamp.is_empty())
            })
    })
}

fn reserved_time_json(
    time_map: Option<&HashMap<String, Value>>,
    span_keys: &std::collections::HashSet<&str>,
) -> Result<Option<Vec<u8>>, EncodeMetaError> {
    let reserved = time_map.map(|time| {
        time.iter()
            .filter(|(key, _)| !span_keys.contains(key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<HashMap<String, Value>>()
    });
    match reserved {
        Some(reserved) if !reserved.is_empty() => {
            serde_json::to_vec(&reserved).map(Some).map_err(EncodeMetaError)
        }
        _ => Ok(None),
    }
}

/// Inputs for [`encode_columnar_index`]: the version spans plus the
/// aligned per-version columns.
struct ColumnarInput {
    index_hash: [u8; 32],
    name: String,
    dist_tags_json: Vec<u8>,
    homepage_json: Option<Vec<u8>>,
    reserved_time_json: Option<Vec<u8>>,
    versions: Vec<(String, u64, u32)>,
    time_nanos: Vec<Option<i64>>,
    time_complete: bool,
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "every record length is bounded by MAX_INDEX_LEN and every version string was checked against the u16 string-table prefix"
)]
fn encode_columnar_index(input: &ColumnarInput) -> Vec<u8> {
    let version_count = input.versions.len();
    let string_table_len: usize = input.versions
        .iter()
        .map(|(version, _, _)| 2 + version.len())
        .sum();
    let mut payload = Vec::new();
    put_u32(&mut payload, input.name.len() as u32);
    payload.extend_from_slice(input.name.as_bytes());
    put_u32(&mut payload, input.dist_tags_json.len() as u32);
    payload.extend_from_slice(&input.dist_tags_json);
    put_json(&mut payload, input.homepage_json.as_deref());
    put_json(&mut payload, input.reserved_time_json.as_deref());
    put_u32(&mut payload, version_count as u32);
    put_u32(&mut payload, string_table_len as u32);
    for (version, _, _) in &input.versions {
        put_u16(&mut payload, version.len() as u16);
        payload.extend_from_slice(version.as_bytes());
    }
    for (_, offset, _) in &input.versions {
        put_u64(&mut payload, *offset);
    }
    for (_, _, len) in &input.versions {
        put_u32(&mut payload, *len);
    }
    for nanos in &input.time_nanos {
        put_i64(&mut payload, nanos.unwrap_or(ABSENT_TIME));
    }
    payload.push(u8::from(input.time_complete));
    let mut out = Vec::with_capacity(64 + payload.len());
    out.extend_from_slice(&input.index_hash);
    out.extend_from_slice(&Sha256::digest(&payload));
    out.extend_from_slice(&payload);
    out
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn put_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn put_i64(out: &mut Vec<u8>, value: i64) {
    out.extend_from_slice(&value.to_le_bytes());
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "the JSON records are bounded by the index-size limit, well within u32"
)]
fn put_json(out: &mut Vec<u8>, json: Option<&[u8]>) {
    match json {
        Some(bytes) => {
            put_u32(out, bytes.len() as u32);
            out.extend_from_slice(bytes);
        }
        None => put_u32(out, 0),
    }
}
