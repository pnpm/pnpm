use std::{
    io,
    ops::Range,
};

use serde::{
    Serialize,
    ser,
};
use serde_json::Error;

use super::{
    CanonicalWriter,
    Entry,
    key_writer::KeyWriter,
};

pub(super) struct ObjectWriter<'writer> {
    writer: &'writer mut CanonicalWriter,
    out_start: usize,
    keys_start: usize,
    entries_start: usize,
    pending_key: Range<usize>,
}

impl<'writer> ObjectWriter<'writer> {
    pub(super) fn open(writer: &'writer mut CanonicalWriter) -> Self {
        writer.depth += 1;
        ObjectWriter {
            out_start: writer.out.len(),
            keys_start: writer.keys.len(),
            entries_start: writer.entries.len(),
            pending_key: 0..0,
            writer,
        }
    }

    fn write_key<Key: Serialize + ?Sized>(&mut self, key: &Key) -> Result<(), Error> {
        let start = self.writer.keys.len();
        key.serialize(KeyWriter(&mut self.writer.keys))?;
        self.pending_key = start..self.writer.keys.len();
        Ok(())
    }

    fn write_value<Value: Serialize + ?Sized>(&mut self, value: &Value) -> Result<(), Error> {
        let start = self.writer.out.len();
        match self.take_root_substitute() {
            Some(json) => self.writer.out.extend_from_slice(&json),
            None => value.serialize(&mut *self.writer)?,
        }
        let key = std::mem::replace(&mut self.pending_key, 0..0);
        self.writer.entries.push(Entry { key, value: start..self.writer.out.len() });
        Ok(())
    }

    fn take_root_substitute(&mut self) -> Option<Vec<u8>> {
        let is_root = self.is_root();
        let writer = &mut *self.writer;
        let key = &writer.keys[self.pending_key.clone()];
        let is_target = is_root
            && writer.root_substitute
                .as_ref()
                .is_some_and(|substitute| substitute.key == key);
        if !is_target {
            return None;
        }
        writer.root_substitute.take().map(|substitute| substitute.json)
    }

    /// Whether this is the outermost value, not an object nested in it or in
    /// an array.
    fn is_root(&self) -> bool {
        self.writer.depth == 1 && self.out_start == 0
    }

    /// Rewrites the object's entries, written in arrival order from
    /// `out_start`, as one object in key order. The root object's entries
    /// stay where they are, for [`CanonicalWriter::finish`] to write out.
    fn close(self) -> &'writer mut CanonicalWriter {
        let is_root = self.is_root();
        let writer = self.writer;
        writer.depth -= 1;
        let CanonicalWriter { out, keys, entries, scratch, .. } = &mut *writer;
        let object_entries = &mut entries[self.entries_start..];
        object_entries.sort_by(|left, right| keys[left.key.clone()].cmp(&keys[right.key.clone()]));
        if is_root {
            writer.sorted_root_entries = Some(std::mem::take(entries));
            return writer;
        }
        scratch.clear();
        write_object(scratch, keys, out, object_entries).expect("writing to a Vec cannot fail");
        out.truncate(self.out_start);
        out.extend_from_slice(scratch);
        keys.truncate(self.keys_start);
        entries.truncate(self.entries_start);
        writer
    }
}

/// Writes `sorted_entries` as one object, keeping the last value of a
/// repeated key.
pub(super) fn write_object(
    target: &mut impl io::Write,
    keys: &str,
    out: &[u8],
    sorted_entries: &[Entry],
) -> io::Result<()> {
    let key_of = |entry: &Entry| &keys[entry.key.clone()];
    let last_of_each_key = sorted_entries
        .iter()
        .enumerate()
        .filter(|(index, entry)| {
            sorted_entries
                .get(index + 1)
                .is_none_or(|next| key_of(next) != key_of(entry))
        });
    target.write_all(b"{")?;
    for (position, (_, entry)) in last_of_each_key.enumerate() {
        if position > 0 {
            target.write_all(b",")?;
        }
        serde_json::to_writer(&mut *target, key_of(entry)).map_err(io::Error::from)?;
        target.write_all(b":")?;
        target.write_all(&out[entry.value.clone()])?;
    }
    target.write_all(b"}")
}

impl ser::SerializeMap for ObjectWriter<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_key<Key: Serialize + ?Sized>(&mut self, key: &Key) -> Result<(), Error> {
        self.write_key(key)
    }

    fn serialize_value<Value: Serialize + ?Sized>(&mut self, value: &Value) -> Result<(), Error> {
        self.write_value(value)
    }

    fn end(self) -> Result<(), Error> {
        self.close();
        Ok(())
    }
}

impl ser::SerializeStruct for ObjectWriter<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<Value: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &Value,
    ) -> Result<(), Error> {
        self.write_key(key)?;
        self.write_value(value)
    }

    fn end(self) -> Result<(), Error> {
        self.close();
        Ok(())
    }
}

impl ser::SerializeStructVariant for ObjectWriter<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<Value: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &Value,
    ) -> Result<(), Error> {
        self.write_key(key)?;
        self.write_value(value)
    }

    fn end(self) -> Result<(), Error> {
        self.close().out.push(b'}');
        Ok(())
    }
}
