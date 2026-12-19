//! Decoding of the `overrides:` setting.

use indexmap::IndexMap;
use pnpm_workspace::map_settings::{
    RuleSettings,
    Rules,
    WarningPolicy,
};
use serde::{
    Deserialize,
    de::{
        self,
        IgnoredAny,
        MapAccess,
        SeqAccess,
        Visitor,
        value::{
            MapAccessDeserializer,
            SeqAccessDeserializer,
            StrDeserializer,
        },
    },
};
use std::{
    collections::HashSet,
    fmt,
};

/// An `overrides` value, tolerant of non-string forms (nested parent-scoped
/// objects) so decoding a manifest that uses them doesn't fail. Only the
/// string shape is retained; non-string keys are tracked separately so the
/// writer refuses to clobber them.
#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum OverrideValue {
    String(String),
    Other(IgnoredAny),
}

// Read the `overrides` map without buffering it. An untagged enum over the
// whole map would buffer its keys, turning a selector such as `on` or `true`
// into a boolean that no longer reads as a string.
pub(super) fn deserialize<'de, Deser: serde::Deserializer<'de>>(
    deserializer: Deser,
) -> Result<Option<Rules<IndexMap<String, OverrideValue>>>, Deser::Error> {
    let Some(mut entries) = Option::<IndexMap<String, OverrideEntry>>::deserialize(deserializer)?
    else {
        return Ok(None);
    };
    Ok(Some(match take_rules_section(&mut entries) {
        Some(section) => Rules::Section(section),
        None => Rules::Flat(
            entries
                .into_iter()
                .map(|(key, entry)| (key, entry.into()))
                .collect(),
        ),
    }))
}

/// Take the `rules` section out of `entries`, or `None` when they are the flat
/// shorthand.
fn take_rules_section(
    entries: &mut IndexMap<String, OverrideEntry>,
) -> Option<RuleSettings<IndexMap<String, OverrideValue>>> {
    if entries
        .keys()
        .any(|key| key != "rules" && key != "unused")
    {
        return None;
    }
    let unused = match entries.get("unused") {
        None | Some(OverrideEntry::Null) => None,
        Some(OverrideEntry::Specifier(policy)) => {
            Some(WarningPolicy::deserialize(StrDeserializer::<de::value::Error>::new(policy)).ok()?)
        }
        Some(_) => return None,
    };
    let Some(OverrideEntry::Map(rules)) = entries.get_mut("rules") else {
        return None;
    };
    Some(RuleSettings { rules: std::mem::take(rules), unused })
}

/// A top-level `overrides` value: a specifier, the map of a `rules` section,
/// or any other form.
enum OverrideEntry {
    Specifier(String),
    Map(IndexMap<String, OverrideValue>),
    Null,
    Other,
}

impl From<OverrideEntry> for OverrideValue {
    fn from(entry: OverrideEntry) -> Self {
        match entry {
            OverrideEntry::Specifier(specifier) => Self::String(specifier),
            OverrideEntry::Map(_) | OverrideEntry::Null | OverrideEntry::Other => {
                Self::Other(IgnoredAny)
            }
        }
    }
}

impl<'de> Deserialize<'de> for OverrideEntry {
    fn deserialize<Deser: serde::Deserializer<'de>>(
        deserializer: Deser,
    ) -> Result<Self, Deser::Error> {
        deserializer.deserialize_any(OverrideEntryVisitor)
    }
}

struct OverrideEntryVisitor;

impl<'de> Visitor<'de> for OverrideEntryVisitor {
    type Value = OverrideEntry;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an override")
    }

    fn visit_str<Err: de::Error>(self, specifier: &str) -> Result<Self::Value, Err> {
        Ok(OverrideEntry::Specifier(specifier.to_owned()))
    }

    fn visit_map<Access: MapAccess<'de>>(self, map: Access) -> Result<Self::Value, Access::Error> {
        IndexMap::deserialize(MapAccessDeserializer::new(map)).map(OverrideEntry::Map)
    }

    fn visit_seq<Access: SeqAccess<'de>>(self, seq: Access) -> Result<Self::Value, Access::Error> {
        IgnoredAny::deserialize(SeqAccessDeserializer::new(seq)).map(|_| OverrideEntry::Other)
    }

    fn visit_bool<Err: de::Error>(self, _: bool) -> Result<Self::Value, Err> {
        Ok(OverrideEntry::Other)
    }

    fn visit_i64<Err: de::Error>(self, _: i64) -> Result<Self::Value, Err> {
        Ok(OverrideEntry::Other)
    }

    fn visit_u64<Err: de::Error>(self, _: u64) -> Result<Self::Value, Err> {
        Ok(OverrideEntry::Other)
    }

    fn visit_f64<Err: de::Error>(self, _: f64) -> Result<Self::Value, Err> {
        Ok(OverrideEntry::Other)
    }

    fn visit_unit<Err: de::Error>(self) -> Result<Self::Value, Err> {
        Ok(OverrideEntry::Null)
    }

    fn visit_none<Err: de::Error>(self) -> Result<Self::Value, Err> {
        Ok(OverrideEntry::Null)
    }
}

/// The clean string overrides, and the names of the ones written in a
/// non-scalar form.
pub(super) fn split_overrides(
    entries: Option<IndexMap<String, OverrideValue>>,
) -> (Option<IndexMap<String, String>>, HashSet<String>) {
    let mut non_scalar_overrides = HashSet::new();
    let overrides = entries.map(|entries| {
        entries
            .into_iter()
            .filter_map(|(name, value)| match value {
                OverrideValue::String(specifier) => Some((name, specifier)),
                OverrideValue::Other(_) => {
                    non_scalar_overrides.insert(name);
                    None
                }
            })
            .collect()
    });
    (overrides, non_scalar_overrides)
}
