//! Compact JSON with every object's keys in sorted order, written straight
//! from a [`Serialize`] value.
//!
//! For a value whose object keys all serialize as strings, the bytes equal
//! `serde_json::to_value`, then
//! [`serde_json::Value::sort_all_objects`], then `serde_json::to_writer`,
//! without building the [`serde_json::Value`] tree. Each object's entries are
//! written to the output as they arrive and reordered in place once the object
//! ends. A repeated key keeps its last value, as a [`serde_json::Map`] insert
//! does.

use std::{
    io,
    ops::Range,
};

use array_writer::ArrayWriter;
use object_writer::ObjectWriter;
use serde::{
    Serialize,
    Serializer,
};
use serde_json::Error;

mod array_writer;
mod key_writer;
mod object_writer;

/// A root object entry whose value is written as `json` in place of the
/// serialized one.
pub struct RootEntrySubstitute {
    pub key: &'static str,
    pub json: Vec<u8>,
}

/// Writes the canonical JSON of `value` to `sink`.
///
/// Everything but the root object's punctuation and keys is buffered: the
/// root's entries can be written only once its last key is known.
pub fn write_canonical_json<Value: Serialize + ?Sized>(
    value: &Value,
    root_substitute: Option<RootEntrySubstitute>,
    sink: &mut impl io::Write,
) -> Result<(), Error> {
    let mut writer = CanonicalWriter {
        out: Vec::new(),
        keys: String::new(),
        entries: Vec::new(),
        scratch: Vec::new(),
        depth: 0,
        root_substitute,
        sorted_root_entries: None,
    };
    value.serialize(&mut writer)?;
    writer.finish(sink).map_err(Error::io)
}

/// The canonical JSON of `value`.
pub fn to_canonical_json<Value: Serialize + ?Sized>(
    value: &Value,
    root_substitute: Option<RootEntrySubstitute>,
) -> Result<Vec<u8>, Error> {
    let mut json = Vec::new();
    write_canonical_json(value, root_substitute, &mut json)?;
    Ok(json)
}

struct CanonicalWriter {
    out: Vec<u8>,
    /// The keys of every object still open, outermost first.
    keys: String,
    /// The entries of every object still open, outermost first.
    entries: Vec<Entry>,
    scratch: Vec<u8>,
    /// How many objects are open.
    depth: usize,
    root_substitute: Option<RootEntrySubstitute>,
    /// The root object's entries in key order, once it has ended. `None` for
    /// a root that is not an object.
    sorted_root_entries: Option<Vec<Entry>>,
}

/// An object entry: its key in [`CanonicalWriter::keys`] and its value in
/// [`CanonicalWriter::out`].
struct Entry {
    key: Range<usize>,
    value: Range<usize>,
}

impl CanonicalWriter {
    fn finish(self, sink: &mut impl io::Write) -> io::Result<()> {
        match &self.sorted_root_entries {
            Some(entries) => object_writer::write_object(sink, &self.keys, &self.out, entries),
            None => sink.write_all(&self.out),
        }
    }

    fn json(&mut self) -> serde_json::Serializer<&mut Vec<u8>> {
        serde_json::Serializer::new(&mut self.out)
    }

    /// Opens `{"<variant>":`, which the caller closes with `}`.
    fn open_variant(&mut self, variant: &str) -> Result<(), Error> {
        self.out.push(b'{');
        variant.serialize(&mut self.json())?;
        self.out.push(b':');
        Ok(())
    }
}

macro_rules! write_with_serde_json {
    ($($method:ident($ty:ty)),* $(,)?) => {$(
        fn $method(self, value: $ty) -> Result<(), Error> {
            self.json().$method(value)
        }
    )*};
}

impl<'writer> Serializer for &'writer mut CanonicalWriter {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = ArrayWriter<'writer>;
    type SerializeTuple = ArrayWriter<'writer>;
    type SerializeTupleStruct = ArrayWriter<'writer>;
    type SerializeTupleVariant = ArrayWriter<'writer>;
    type SerializeMap = ObjectWriter<'writer>;
    type SerializeStruct = ObjectWriter<'writer>;
    type SerializeStructVariant = ObjectWriter<'writer>;

    write_with_serde_json! {
        serialize_bool(bool),
        serialize_i8(i8),
        serialize_i16(i16),
        serialize_i32(i32),
        serialize_i64(i64),
        serialize_i128(i128),
        serialize_u8(u8),
        serialize_u16(u16),
        serialize_u32(u32),
        serialize_u64(u64),
        serialize_u128(u128),
        serialize_f64(f64),
        serialize_char(char),
        serialize_str(&str),
        serialize_bytes(&[u8]),
    }

    /// A [`serde_json::Value`] holds an `f32` widened to `f64`.
    fn serialize_f32(self, value: f32) -> Result<(), Error> {
        self.serialize_f64(f64::from(value))
    }

    fn serialize_none(self) -> Result<(), Error> {
        self.serialize_unit()
    }

    fn serialize_some<Value: Serialize + ?Sized>(self, value: &Value) -> Result<(), Error> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), Error> {
        self.json().serialize_unit()
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<(), Error> {
        self.serialize_unit()
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<(), Error> {
        self.serialize_str(variant)
    }

    fn serialize_newtype_struct<Value: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &Value,
    ) -> Result<(), Error> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<Value: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &Value,
    ) -> Result<(), Error> {
        self.open_variant(variant)?;
        value.serialize(&mut *self)?;
        self.out.push(b'}');
        Ok(())
    }

    fn serialize_seq(self, _len: Option<usize>) -> Result<ArrayWriter<'writer>, Error> {
        Ok(ArrayWriter::open(self))
    }

    fn serialize_tuple(self, _len: usize) -> Result<ArrayWriter<'writer>, Error> {
        Ok(ArrayWriter::open(self))
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<ArrayWriter<'writer>, Error> {
        Ok(ArrayWriter::open(self))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<ArrayWriter<'writer>, Error> {
        self.open_variant(variant)?;
        Ok(ArrayWriter::open(self))
    }

    fn serialize_map(self, _len: Option<usize>) -> Result<ObjectWriter<'writer>, Error> {
        Ok(ObjectWriter::open(self))
    }

    fn serialize_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<ObjectWriter<'writer>, Error> {
        Ok(ObjectWriter::open(self))
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<ObjectWriter<'writer>, Error> {
        self.open_variant(variant)?;
        Ok(ObjectWriter::open(self))
    }
}

#[cfg(test)]
mod tests;
