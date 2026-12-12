//! The aligned publish-time fields added to the `pnpm-meta-v1` index
//! record (pnpm/tasks#328, option 2).
//!
//! The magic line and the v1 fields stay exactly as pnpm v12 reads them,
//! so the published pnpm keeps using a pacquet-written cache (the
//! `store_usable_by_pnpm_offline` compatibility test). On top of that,
//! pacquet writes the publish times as a `times` array aligned with
//! `versions` (one entry per span, `null` when the registry reported
//! none) plus the completeness check's outcome as `timeComplete`, and
//! keeps non-version `time` entries (`created`, `modified`,
//! `unpublished`) in `reservedTime`. pnpm v12's JSON parser ignores the
//! unknown fields; pacquet's reader prefers them, so a load skips the
//! per-version `time` object build and the completeness re-check.

use std::collections::HashMap;

use serde::{
    Deserialize,
    Serialize,
};
use serde_json::Value;

use pnpm_registry::Package;

use super::EncodeMetaError;

/// The `pnpm-meta-v1` index record, extended with pacquet's aligned
/// publish-time fields. The v1 fields (`name`, `distTags`, `time`,
/// `homepage`, `versions`) are unchanged so pnpm v12 keeps reading the
/// file; `times`, `timeComplete` and `reservedTime` are extra.
/// Wire form of the index record, as written for pnpm v12 plus pacquet's
/// aligned fields.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct MirrorIndex {
    pub(super) name: String,
    #[serde(default, rename = "distTags")]
    pub(super) dist_tags: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) time: Option<HashMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) homepage: Option<String>,
    pub(super) versions: Vec<(String, u64, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    times: Option<Vec<Option<String>>>,
    #[serde(default, rename = "timeComplete", skip_serializing_if = "std::ops::Not::not")]
    time_complete: bool,
    #[serde(default, rename = "reservedTime", skip_serializing_if = "Option::is_none")]
    reserved_time: Option<HashMap<String, Value>>,
}

/// Read-side twin: the legacy `time` object stays raw so an aligned load
/// never builds that map; it is materialized only when `times` is absent.
#[derive(Debug, Deserialize)]
pub(super) struct MirrorIndexRead {
    name: String,
    #[serde(default, rename = "distTags")]
    dist_tags: HashMap<String, String>,
    #[serde(default)]
    time: Option<Box<serde_json::value::RawValue>>,
    #[serde(default)]
    homepage: Option<String>,
    versions: Vec<(String, u64, u32)>,
    #[serde(default)]
    times: Option<Vec<Option<String>>>,
    #[serde(default, rename = "timeComplete")]
    time_complete: bool,
    #[serde(default, rename = "reservedTime")]
    reserved_time: Option<HashMap<String, Value>>,
}

/// An index record normalized for reconstruction into a [`Package`].
/// `time` is already normalized: the completeness decision a v1 load
/// would re-derive is folded in when the aligned fields are present,
/// and `completeness_checked` tells the loader whether
/// [`Package::drop_incomplete_publish_times`] still needs to run.
pub(super) struct IndexRecord {
    pub(super) name: String,
    pub(super) dist_tags: HashMap<String, String>,
    pub(super) time: Option<HashMap<String, Value>>,
    pub(super) homepage: Option<String>,
    pub(super) versions: Vec<(String, u64, u32)>,
    pub(super) completeness_checked: bool,
}

impl IndexRecord {
    pub(super) fn from_index(index: MirrorIndexRead) -> Option<Self> {
        let (time, completeness_checked) = if let Some(times) = &index.times {
            if index.time_complete && times.len() != index.versions.len() {
                return None;
            }
            let time = index.time_complete.then(|| {
                complete_time_map(&index.versions, times, index.reserved_time.as_ref())
            });
            (time, true)
        } else {
            (index.time.as_deref().and_then(parse_legacy_time), false)
        };
        Some(IndexRecord {
            name: index.name,
            dist_tags: index.dist_tags,
            time,
            homepage: index.homepage,
            versions: index.versions,
            completeness_checked,
        })
    }
}

fn parse_legacy_time(raw: &serde_json::value::RawValue) -> Option<HashMap<String, Value>> {
    serde_json::from_str(raw.get()).ok()
}

fn complete_time_map(
    versions: &[(String, u64, u32)],
    times: &[Option<String>],
    reserved_time: Option<&HashMap<String, Value>>,
) -> HashMap<String, Value> {
    let mut map = HashMap::with_capacity(times.len());
    for ((version, _, _), stamp) in versions.iter().zip(times) {
        if let Some(stamp) = stamp {
            map.insert(version.clone(), Value::String(stamp.clone()));
        }
    }
    if let Some(reserved) = reserved_time {
        for (key, value) in reserved {
            map.insert(key.clone(), value.clone());
        }
    }
    map
}

/// Parse an index record. `None` for an undecodable or misaligned
/// record, which reads as a cache miss.
pub(super) fn parse_index_record(bytes: &[u8]) -> Option<IndexRecord> {
    serde_json::from_slice::<MirrorIndexRead>(bytes).ok().and_then(IndexRecord::from_index)
}

/// A packument's fragments as `(version, json)` pairs.
type Fragments<'a> = [(&'a String, std::borrow::Cow<'a, str>)];

/// Build and encode the index record for `meta`, whose fragments are
/// `fragments` with spans `spans` (aligned, same order). The v1 fields
/// are written for pnpm v12; the aligned `times`/`timeComplete`/
/// `reservedTime` fields are written for pacquet's faster load.
pub(super) fn encode_index_from_meta(
    meta: &Package,
    fragments: &Fragments<'_>,
    spans: Vec<(String, u64, u32)>,
) -> Result<String, EncodeMetaError> {
    let time_map = meta.time.as_deref();
    let times = time_map.map(|time| {
        fragments
            .iter()
            .map(|(version, _)| {
                time.get(*version)
                    .and_then(Value::as_str)
                    .filter(|stamp| !stamp.is_empty())
                    .map(str::to_string)
            })
            .collect::<Vec<_>>()
    });
    let time_complete = time_complete(time_map, fragments);
    let span_keys: std::collections::HashSet<&str> = fragments
        .iter()
        .map(|(version, _)| version.as_str())
        .collect();
    let reserved_time = reserved_time(time_map, &span_keys);
    serde_json::to_string(&MirrorIndex {
        name: meta.name.clone(),
        dist_tags: meta.dist_tags.clone(),
        time: meta.time.as_deref().cloned(),
        homepage: meta.homepage.clone(),
        versions: spans,
        times,
        time_complete,
        reserved_time,
    })
    .map_err(EncodeMetaError)
}

fn time_complete(time_map: Option<&HashMap<String, Value>>, fragments: &Fragments<'_>) -> bool {
    time_map.is_some_and(|time| {
        fragments
            .iter()
            .all(|(version, _)| {
                time.get(*version)
                    .and_then(Value::as_str)
                    .is_some_and(|stamp| !stamp.is_empty())
            })
    })
}

/// Non-version `time` entries (`created`, `modified`, `unpublished`).
fn reserved_time(
    time_map: Option<&HashMap<String, Value>>,
    span_keys: &std::collections::HashSet<&str>,
) -> Option<HashMap<String, Value>> {
    let reserved = time_map.map(|time| {
        time.iter()
            .filter(|(key, _)| !span_keys.contains(key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<HashMap<String, Value>>()
    });
    match reserved {
        Some(reserved) if !reserved.is_empty() => Some(reserved),
        _ => None,
    }
}
