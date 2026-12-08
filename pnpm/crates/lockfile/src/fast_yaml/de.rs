//! Driving serde's `Deserialize` from the scanned [`Node`] tree.

use super::scan::Node;
use serde::{
    de::{
        self,
        MapAccess,
        SeqAccess,
        Visitor as DeVisitor,
    },
    forward_to_deserialize_any,
};
use std::{
    borrow::Cow,
    fmt,
};

/// The error the fast path reports; the caller always falls back to
/// `serde_saphyr`, which produces the user-facing error.
#[derive(Debug)]
pub(crate) struct FastError;

impl fmt::Display for FastError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("outside the fast path's YAML subset")
    }
}

impl std::error::Error for FastError {}

impl de::Error for FastError {
    fn custom<Message: fmt::Display>(message: Message) -> Self {
        let _ = message;
        FastError
    }
}

impl<'de> serde::Deserializer<'de> for &'de Node<'de> {
    type Error = FastError;

    fn deserialize_any<Visitor: DeVisitor<'de>>(
        self,
        visitor: Visitor,
    ) -> Result<Visitor::Value, FastError> {
        match self {
            Node::Null => visitor.visit_unit(),
            Node::Bool(value) => visitor.visit_bool(*value),
            Node::Int(value) => visitor.visit_i64(*value),
            Node::UInt(value) => visitor.visit_u64(*value),
            Node::Float(value) => visitor.visit_f64(*value),
            Node::Str(value) => visitor.visit_borrowed_str(value),
            Node::Map(entries) => {
                visitor.visit_map(NodeMapAccess { entries: entries.iter(), value: None })
            }
            Node::Seq(items) => visitor.visit_seq(NodeSeqAccess { items: items.iter() }),
        }
    }

    fn deserialize_option<Visitor: DeVisitor<'de>>(
        self,
        visitor: Visitor,
    ) -> Result<Visitor::Value, FastError> {
        match self {
            Node::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<Visitor: DeVisitor<'de>>(
        self,
        _name: &'static str,
        visitor: Visitor,
    ) -> Result<Visitor::Value, FastError> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<Visitor: DeVisitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        _visitor: Visitor,
    ) -> Result<Visitor::Value, FastError> {
        // Enums in the lockfile types deserialize through strings or
        // structs; a direct enum request means the fast path does not model
        // it, so bail and let `serde_saphyr` parse the chunk.
        Err(FastError)
    }

    fn deserialize_bool<Visitor: DeVisitor<'de>>(
        self,
        visitor: Visitor,
    ) -> Result<Visitor::Value, FastError> {
        match self {
            Node::Bool(value) => visitor.visit_bool(*value),
            Node::Str(value) => match value.as_ref() {
                _ if value.eq_ignore_ascii_case("true")
                    || value.eq_ignore_ascii_case("yes")
                    || value.eq_ignore_ascii_case("y")
                    || value.eq_ignore_ascii_case("on") =>
                {
                    visitor.visit_bool(true)
                }
                _ if value.eq_ignore_ascii_case("false")
                    || value.eq_ignore_ascii_case("no")
                    || value.eq_ignore_ascii_case("n")
                    || value.eq_ignore_ascii_case("off") =>
                {
                    visitor.visit_bool(false)
                }
                _ => Err(FastError),
            },
            _ => Err(FastError),
        }
    }

    fn deserialize_i64<Visitor: DeVisitor<'de>>(
        self,
        visitor: Visitor,
    ) -> Result<Visitor::Value, FastError> {
        match self {
            Node::Int(value) => visitor.visit_i64(*value),
            Node::UInt(value) => visitor.visit_u64(*value),
            Node::Str(value) => value
                .parse()
                .map(|value| visitor.visit_i64(value))
                .map_err(|_| FastError)?,
            _ => Err(FastError),
        }
    }

    fn deserialize_u64<Visitor: DeVisitor<'de>>(
        self,
        visitor: Visitor,
    ) -> Result<Visitor::Value, FastError> {
        match self {
            Node::Int(value) => visitor.visit_i64(*value),
            Node::UInt(value) => visitor.visit_u64(*value),
            Node::Str(value) => value
                .parse()
                .map(|value| visitor.visit_u64(value))
                .map_err(|_| FastError)?,
            _ => Err(FastError),
        }
    }

    fn deserialize_f64<Visitor: DeVisitor<'de>>(
        self,
        visitor: Visitor,
    ) -> Result<Visitor::Value, FastError> {
        match self {
            Node::Int(value) => visitor.visit_i64(*value),
            Node::UInt(value) => visitor.visit_u64(*value),
            Node::Float(value) => visitor.visit_f64(*value),
            Node::Str(value) => value
                .parse()
                .map(|value| visitor.visit_f64(value))
                .map_err(|_| FastError)?,
            _ => Err(FastError),
        }
    }

    fn deserialize_str<Visitor: DeVisitor<'de>>(
        self,
        visitor: Visitor,
    ) -> Result<Visitor::Value, FastError> {
        match self {
            Node::Str(value) => visitor.visit_borrowed_str(value),
            _ => Err(FastError),
        }
    }

    fn deserialize_string<Visitor: DeVisitor<'de>>(
        self,
        visitor: Visitor,
    ) -> Result<Visitor::Value, FastError> {
        self.deserialize_str(visitor)
    }

    fn deserialize_unit<Visitor: DeVisitor<'de>>(
        self,
        visitor: Visitor,
    ) -> Result<Visitor::Value, FastError> {
        match self {
            Node::Null => visitor.visit_unit(),
            _ => Err(FastError),
        }
    }

    forward_to_deserialize_any! {
        char bytes byte_buf map seq struct identifier ignored_any unit_struct
        tuple_struct tuple i8 i16 i32 i128 u8 u16 u32 u128 f32
    }
}

struct NodeMapAccess<'de> {
    entries: std::slice::Iter<'de, (Cow<'de, str>, Node<'de>)>,
    value: Option<&'de Node<'de>>,
}

impl<'de> MapAccess<'de> for NodeMapAccess<'de> {
    type Error = FastError;

    fn next_key_seed<KeySeed: de::DeserializeSeed<'de>>(
        &mut self,
        seed: KeySeed,
    ) -> Result<Option<KeySeed::Value>, FastError> {
        match self.entries.next() {
            Some((key, value)) => {
                self.value = Some(value);
                seed.deserialize(de::value::StrDeserializer::<FastError>::new(key))
                    .map(Some)
            }
            None => Ok(None),
        }
    }

    fn next_value_seed<ValueSeed: de::DeserializeSeed<'de>>(
        &mut self,
        seed: ValueSeed,
    ) -> Result<ValueSeed::Value, FastError> {
        match self.value.take() {
            Some(value) => seed.deserialize(value),
            None => Err(FastError),
        }
    }
}

struct NodeSeqAccess<'de> {
    items: std::slice::Iter<'de, Node<'de>>,
}

impl<'de> SeqAccess<'de> for NodeSeqAccess<'de> {
    type Error = FastError;

    fn next_element_seed<Seed: de::DeserializeSeed<'de>>(
        &mut self,
        seed: Seed,
    ) -> Result<Option<Seed::Value>, FastError> {
        match self.items.next() {
            Some(item) => seed.deserialize(item).map(Some),
            None => Ok(None),
        }
    }
}
