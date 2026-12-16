use super::Error;
use serde::de::{
    self,
    Deserialize,
    DeserializeSeed,
    Deserializer,
    MapAccess,
    SeqAccess,
    Visitor,
};
use serde_json::{
    Map,
    Number,
    Value,
};
use std::{
    borrow::Cow,
    cell::Cell,
    collections::HashSet,
    fmt,
};

/// Decode a YAML document into a JSON-compatible value with YAML 1.2 booleans.
pub(crate) fn parse(text: &str) -> Result<Value, Box<Error>> {
    #[cfg(test)]
    crate::counters::inc_parse();
    let options = serde_saphyr::options! { strict_booleans: true };
    serde_saphyr::from_str_with_options::<Option<ManifestValue>>(text, options)
        .map(|value| value.map_or(Value::Null, |manifest| manifest.0))
        .map_err(|error| error.to_string())
        .map_err(Error::InvalidOperation)
        .map_err(Box::new)
}

/// Decode a single YAML scalar literal with YAML 1.2 booleans.
pub(crate) fn decode_scalar(text: &str) -> Result<yaml_serde::Value, String> {
    let options = serde_saphyr::options! { strict_booleans: true };
    serde_saphyr::from_str_with_options::<Option<yaml_serde::Value>>(text, options)
        .map(|value| value.unwrap_or(yaml_serde::Value::Null))
        .map_err(|error| error.to_string())
}

/// Verify that `text` decodes to `expected` without allocating an intermediate
/// value tree.
pub(crate) fn verify_matches(text: &str, expected: &Value) -> Result<bool, Box<Error>> {
    verify_with(text, VerifyTarget::Document(expected))
}

/// Verify that `text` decodes to a single-entry mapping `{ expected_key: expected_value }`
/// without cloning `expected_value` or allocating an intermediate value tree.
pub(crate) fn verify_single_entry_matches(
    text: &str,
    expected_key: &str,
    expected_value: &Value,
) -> Result<bool, Box<Error>> {
    verify_with(text, VerifyTarget::SingleEntry { key: expected_key, value: expected_value })
}

#[derive(Clone, Copy)]
enum VerifyTarget<'data> {
    Document(&'data Value),
    SingleEntry { key: &'data str, value: &'data Value },
}

fn verify_with(text: &str, target: VerifyTarget<'_>) -> Result<bool, Box<Error>> {
    let options = serde_saphyr::options! { strict_booleans: true };
    let mismatch = Cell::new(false);
    let result =
        serde_saphyr::with_deserializer_from_str_with_options(text, options, |deserializer| {
            match target {
                VerifyTarget::Document(expected) => {
                    OptionValueMatcher { expected, mismatch: &mismatch }.deserialize(deserializer)
                }
                VerifyTarget::SingleEntry { key, value } => SingleEntryMatcher {
                    expected_key: key,
                    expected_value: value,
                    mismatch: &mismatch,
                }
                .deserialize(deserializer),
            }
        });
    match result {
        Ok(matched) => Ok(matched),
        Err(_) if mismatch.get() => Ok(false),
        Err(error) => Err(Box::new(Error::InvalidOperation(error.to_string()))),
    }
}

struct ManifestValue(Value);

impl<'de> Deserialize<'de> for ManifestValue {
    fn deserialize<Deser: Deserializer<'de>>(deserializer: Deser) -> Result<Self, Deser::Error> {
        deserializer.deserialize_any(ManifestValueVisitor)
    }
}

struct ManifestValueVisitor;

impl<'de> Visitor<'de> for ManifestValueVisitor {
    type Value = ManifestValue;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any YAML value")
    }

    fn visit_unit<Err: de::Error>(self) -> Result<Self::Value, Err> {
        Ok(ManifestValue(Value::Null))
    }

    fn visit_none<Err: de::Error>(self) -> Result<Self::Value, Err> {
        Ok(ManifestValue(Value::Null))
    }

    fn visit_some<Deser: Deserializer<'de>>(
        self,
        deserializer: Deser,
    ) -> Result<Self::Value, Deser::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_bool<Err: de::Error>(self, value: bool) -> Result<Self::Value, Err> {
        Ok(ManifestValue(Value::Bool(value)))
    }

    fn visit_i64<Err: de::Error>(self, value: i64) -> Result<Self::Value, Err> {
        Ok(ManifestValue(Value::Number(value.into())))
    }

    fn visit_u64<Err: de::Error>(self, value: u64) -> Result<Self::Value, Err> {
        Ok(ManifestValue(Value::Number(value.into())))
    }

    fn visit_f64<Err: de::Error>(self, value: f64) -> Result<Self::Value, Err> {
        Number::from_f64(value)
            .map(Value::Number)
            .map(ManifestValue)
            .ok_or_else(|| de::Error::custom("Manifest float values must be finite"))
    }

    fn visit_str<Err: de::Error>(self, value: &str) -> Result<Self::Value, Err> {
        Ok(ManifestValue(Value::String(value.to_owned())))
    }

    fn visit_string<Err: de::Error>(self, value: String) -> Result<Self::Value, Err> {
        Ok(ManifestValue(Value::String(value)))
    }

    fn visit_seq<Access: SeqAccess<'de>>(
        self,
        mut seq: Access,
    ) -> Result<Self::Value, Access::Error> {
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0));
        while let Some(item) = seq.next_element::<ManifestValue>()? {
            items.push(item.0);
        }
        Ok(ManifestValue(Value::Array(items)))
    }

    fn visit_map<Access: MapAccess<'de>>(
        self,
        mut map: Access,
    ) -> Result<Self::Value, Access::Error> {
        let mut result = Map::with_capacity(map.size_hint().unwrap_or(0));
        while let Some(key) = map.next_key_seed(ScalarKeySeed)? {
            let key = key.into_owned();
            if result.contains_key(&key) {
                return Err(de::Error::custom(format!("Duplicate manifest key {key:?}")));
            }
            let value = map.next_value::<ManifestValue>()?.0;
            result.insert(key, value);
        }
        Ok(ManifestValue(Value::Object(result)))
    }
}

struct ScalarKeySeed;

impl<'de> DeserializeSeed<'de> for ScalarKeySeed {
    type Value = Cow<'de, str>;

    fn deserialize<Deser: Deserializer<'de>>(
        self,
        deserializer: Deser,
    ) -> Result<Self::Value, Deser::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for ScalarKeySeed {
    type Value = Cow<'de, str>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a scalar YAML mapping key")
    }

    fn visit_unit<Err: de::Error>(self) -> Result<Self::Value, Err> {
        Ok(Cow::Borrowed("null"))
    }

    fn visit_none<Err: de::Error>(self) -> Result<Self::Value, Err> {
        Ok(Cow::Borrowed("null"))
    }

    fn visit_bool<Err: de::Error>(self, value: bool) -> Result<Self::Value, Err> {
        Ok(Cow::Borrowed(if value { "true" } else { "false" }))
    }

    fn visit_i64<Err: de::Error>(self, value: i64) -> Result<Self::Value, Err> {
        Ok(Cow::Owned(value.to_string()))
    }

    fn visit_u64<Err: de::Error>(self, value: u64) -> Result<Self::Value, Err> {
        Ok(Cow::Owned(value.to_string()))
    }

    fn visit_f64<Err: de::Error>(self, value: f64) -> Result<Self::Value, Err> {
        Number::from_f64(value)
            .map(|number| number.to_string())
            .map(Cow::Owned)
            .ok_or_else(|| de::Error::custom("Manifest float keys must be finite"))
    }

    fn visit_borrowed_str<Err: de::Error>(self, value: &'de str) -> Result<Self::Value, Err> {
        Ok(Cow::Borrowed(value))
    }

    fn visit_str<Err: de::Error>(self, value: &str) -> Result<Self::Value, Err> {
        Ok(Cow::Owned(value.to_owned()))
    }

    fn visit_string<Err: de::Error>(self, value: String) -> Result<Self::Value, Err> {
        Ok(Cow::Owned(value))
    }

    fn visit_seq<Access: SeqAccess<'de>>(self, _seq: Access) -> Result<Self::Value, Access::Error> {
        Err(de::Error::custom("Manifest mapping keys must be scalars"))
    }

    fn visit_map<Access: MapAccess<'de>>(self, _map: Access) -> Result<Self::Value, Access::Error> {
        Err(de::Error::custom("Manifest mapping keys must be scalars"))
    }
}

struct OptionValueMatcher<'val, 'flag> {
    expected: &'val Value,
    mismatch: &'flag Cell<bool>,
}

impl<'de> DeserializeSeed<'de> for OptionValueMatcher<'_, '_> {
    type Value = bool;

    fn deserialize<Deser: Deserializer<'de>>(
        self,
        deserializer: Deser,
    ) -> Result<Self::Value, Deser::Error> {
        deserializer.deserialize_option(self)
    }
}

impl<'de> Visitor<'de> for OptionValueMatcher<'_, '_> {
    type Value = bool;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an optional YAML value")
    }

    fn visit_none<Err: de::Error>(self) -> Result<Self::Value, Err> {
        Ok(self.expected.is_null())
    }

    fn visit_some<Deser: Deserializer<'de>>(
        self,
        deserializer: Deser,
    ) -> Result<Self::Value, Deser::Error> {
        ValueMatcher { expected: self.expected, mismatch: self.mismatch }.deserialize(
            deserializer,
        )?;
        Ok(true)
    }
}

struct SingleEntryMatcher<'key, 'val, 'flag> {
    expected_key: &'key str,
    expected_value: &'val Value,
    mismatch: &'flag Cell<bool>,
}

impl<'de> DeserializeSeed<'de> for SingleEntryMatcher<'_, '_, '_> {
    type Value = bool;

    fn deserialize<Deser: Deserializer<'de>>(
        self,
        deserializer: Deser,
    ) -> Result<Self::Value, Deser::Error> {
        deserializer.deserialize_option(self)
    }
}

impl<'de> Visitor<'de> for SingleEntryMatcher<'_, '_, '_> {
    type Value = bool;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an optional single-entry YAML mapping")
    }

    fn visit_none<Err: de::Error>(self) -> Result<Self::Value, Err> {
        Ok(false)
    }

    fn visit_some<Deser: Deserializer<'de>>(
        self,
        deserializer: Deser,
    ) -> Result<Self::Value, Deser::Error> {
        deserializer.deserialize_map(SingleEntryMapVisitor {
            expected_key: self.expected_key,
            expected_value: self.expected_value,
            mismatch: self.mismatch,
        })
    }
}

struct SingleEntryMapVisitor<'key, 'val, 'flag> {
    expected_key: &'key str,
    expected_value: &'val Value,
    mismatch: &'flag Cell<bool>,
}

impl<'de> Visitor<'de> for SingleEntryMapVisitor<'_, '_, '_> {
    type Value = bool;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a single-entry YAML mapping")
    }

    fn visit_map<Access: MapAccess<'de>>(
        self,
        mut map: Access,
    ) -> Result<Self::Value, Access::Error> {
        let Some(key) = map.next_key_seed(ScalarKeySeed)? else {
            return Ok(false);
        };
        if key != self.expected_key {
            return Err(mismatch_error(self.mismatch));
        }
        map.next_value_seed(ValueMatcher {
            expected: self.expected_value,
            mismatch: self.mismatch,
        })?;
        if let Some(extra_key) = map.next_key_seed(ScalarKeySeed)? {
            if extra_key == self.expected_key {
                return Err(de::Error::custom(format!("Duplicate manifest key {extra_key:?}")));
            }
            return Err(mismatch_error(self.mismatch));
        }
        Ok(true)
    }
}

fn mismatch_error<Err: de::Error>(mismatch: &Cell<bool>) -> Err {
    mismatch.set(true);
    Err::custom("YAML value mismatch")
}

struct ValueMatcher<'val, 'flag> {
    expected: &'val Value,
    mismatch: &'flag Cell<bool>,
}

impl ValueMatcher<'_, '_> {
    fn fail<Err: de::Error>(&self) -> Err {
        mismatch_error(self.mismatch)
    }
}

impl<'de> DeserializeSeed<'de> for ValueMatcher<'_, '_> {
    type Value = ();

    fn deserialize<Deser: Deserializer<'de>>(
        self,
        deserializer: Deser,
    ) -> Result<Self::Value, Deser::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for ValueMatcher<'_, '_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any YAML value")
    }

    fn visit_unit<Err: de::Error>(self) -> Result<Self::Value, Err> {
        if self.expected.is_null() { Ok(()) } else { Err(self.fail()) }
    }

    fn visit_none<Err: de::Error>(self) -> Result<Self::Value, Err> {
        if self.expected.is_null() { Ok(()) } else { Err(self.fail()) }
    }

    fn visit_bool<Err: de::Error>(self, value: bool) -> Result<Self::Value, Err> {
        if self.expected.as_bool() == Some(value) { Ok(()) } else { Err(self.fail()) }
    }

    fn visit_i64<Err: de::Error>(self, value: i64) -> Result<Self::Value, Err> {
        if self.expected.as_i64() == Some(value) { Ok(()) } else { Err(self.fail()) }
    }

    fn visit_u64<Err: de::Error>(self, value: u64) -> Result<Self::Value, Err> {
        if self.expected.as_u64() == Some(value) { Ok(()) } else { Err(self.fail()) }
    }

    fn visit_f64<Err: de::Error>(self, value: f64) -> Result<Self::Value, Err> {
        let Some(number) = Number::from_f64(value) else {
            return Err(de::Error::custom("Manifest float values must be finite"));
        };
        if matches!(self.expected, Value::Number(expected) if *expected == number) {
            Ok(())
        } else {
            Err(self.fail())
        }
    }

    fn visit_str<Err: de::Error>(self, value: &str) -> Result<Self::Value, Err> {
        if self.expected.as_str() == Some(value) { Ok(()) } else { Err(self.fail()) }
    }

    fn visit_seq<Access: SeqAccess<'de>>(
        self,
        mut seq: Access,
    ) -> Result<Self::Value, Access::Error> {
        let Some(expected) = self.expected.as_array() else {
            return Err(self.fail());
        };
        for item in expected {
            let next =
                seq.next_element_seed(ValueMatcher { expected: item, mismatch: self.mismatch })?;
            if next.is_none() {
                return Err(self.fail());
            }
        }
        if seq.next_element::<de::IgnoredAny>()?.is_some() {
            return Err(self.fail());
        }
        Ok(())
    }

    fn visit_map<Access: MapAccess<'de>>(
        self,
        mut map: Access,
    ) -> Result<Self::Value, Access::Error> {
        let Some(expected) = self.expected.as_object() else {
            return Err(self.fail());
        };
        let mut seen = HashSet::with_capacity(expected.len());
        while let Some(key) = map.next_key_seed(ScalarKeySeed)? {
            let Some((expected_key, expected_value)) = expected.get_key_value(key.as_ref()) else {
                return Err(self.fail());
            };
            if !seen.insert(std::ptr::from_ref(expected_key) as usize) {
                return Err(de::Error::custom(format!("Duplicate manifest key {key:?}")));
            }
            map.next_value_seed(ValueMatcher {
                expected: expected_value,
                mismatch: self.mismatch,
            })?;
        }
        if seen.len() != expected.len() {
            return Err(self.fail());
        }
        Ok(())
    }
}
