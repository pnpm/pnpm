//! Canonical lockfile map ordering and document rendering.

use serde::{
    Serialize,
    ser::{
        SerializeMap,
        Serializer,
    },
};
use std::{
    collections::HashMap,
    fmt::Display,
};

pub(crate) fn to_string<Document: Serialize>(
    value: &Document,
) -> Result<String, serde_json::Error> {
    let mut document = serde_json::to_value(value)?;
    crate::prune_time(&mut document);
    prune_directory_specifiers(&mut document);
    Ok(crate::yaml_emit::to_string(document))
}

fn prune_directory_specifiers(document: &mut serde_json::Value) {
    let legacy = document
        .get("lockfileVersion")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|version| version.starts_with("9."));
    if !legacy {
        return;
    }
    if let Some(packages) = document.get_mut("packages").and_then(serde_json::Value::as_object_mut)
    {
        for metadata in packages.values_mut().filter_map(serde_json::Value::as_object_mut) {
            metadata.remove("specifiers");
        }
    }
}

/// Serialize a [`HashMap`] with its entries emitted in canonical key order.
///
/// Every lockfile map is ordered by its *rendered* key string under a plain
/// code-unit comparison. Sorting by the rendered string (rather than by the
/// key type's structural `Ord`) is load-bearing: the `@` separating `name`
/// from `version` in a `packages:`/`snapshots:` key, and the leading `@` of a
/// scoped `name`, both order differently under a field-wise comparison than
/// under a comparison of the concatenated string (`react-dom@1.0.0` sorts
/// before `react@17.0.2`; `@types/node` sorts before `node`). [`Display`]
/// renders each key exactly as it is serialized (every key type here
/// serializes `into = "String"` by rendering its [`Display`] form) so
/// the one rendering serves both the sort and the emitted key.
pub(crate) fn sorted_map<Key, Value, Ser>(
    map: &HashMap<Key, Value>,
    serializer: Ser,
) -> Result<Ser::Ok, Ser::Error>
where
    Key: Serialize + Display,
    Value: Serialize + Sync,
    Ser: Serializer,
{
    let mut entries: Vec<(String, &Value)> = map
        .iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect();
    entries.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
    let mut map_serializer = serializer.serialize_map(Some(entries.len()))?;
    for (key, value) in &entries {
        map_serializer.serialize_entry(key.as_str(), value)?;
    }
    map_serializer.end()
}

pub(crate) struct SortedMap<'a, Key, Value>(pub(crate) &'a HashMap<Key, Value>);

impl<Key, Value> SortedMap<'_, Key, Value> {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<Key, Value> Serialize for SortedMap<'_, Key, Value>
where
    Key: Serialize + Display,
    Value: Serialize + Sync,
{
    fn serialize<Ser: Serializer>(&self, serializer: Ser) -> Result<Ser::Ok, Ser::Error> {
        sorted_map(self.0, serializer)
    }
}

/// [`sorted_map`] for an `Option<HashMap<…>>` field. The `None` arm is
/// unreachable in practice; every call site pairs this with
/// `skip_serializing_if = "Option::is_none"`, but is handled so the helper
/// is a drop-in `serialize_with` for optional maps.
#[expect(clippy::ref_option, reason = "serde serialize_with is invoked as f(&field, serializer)")]
pub(crate) fn sorted_map_opt<Key, Value, Ser>(
    map: &Option<HashMap<Key, Value>>,
    serializer: Ser,
) -> Result<Ser::Ok, Ser::Error>
where
    Key: Serialize + Display,
    Value: Serialize + Sync,
    Ser: Serializer,
{
    match map {
        Some(map) => sorted_map(map, serializer),
        None => serializer.serialize_none(),
    }
}

#[cfg(test)]
mod tests;
