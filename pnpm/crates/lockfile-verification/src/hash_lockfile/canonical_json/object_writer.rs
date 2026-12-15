use std::ops::Range;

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
        let writer = &mut *self.writer;
        let key = &writer.keys[self.pending_key.clone()];
        let is_root = writer.depth == 1 && self.out_start == 0;
        let is_target = is_root
            && writer.root_substitute
                .as_ref()
                .is_some_and(|substitute| substitute.key == key);
        if !is_target {
            return None;
        }
        writer.root_substitute.take().map(|substitute| substitute.json)
    }

    /// Rewrites the object's entries, written in arrival order from
    /// `out_start`, as one object in key order.
    fn close(self) -> &'writer mut CanonicalWriter {
        let writer = self.writer;
        render_in_key_order(writer, self.entries_start);
        let CanonicalWriter {
            out, keys, entries, scratch, depth, ..
        } = &mut *writer;
        out.truncate(self.out_start);
        out.extend_from_slice(scratch);
        keys.truncate(self.keys_start);
        entries.truncate(self.entries_start);
        *depth -= 1;
        writer
    }
}

/// Renders the entries from `entries_start` on into `scratch` as one object,
/// keeping the last value of a repeated key.
fn render_in_key_order(writer: &mut CanonicalWriter, entries_start: usize) {
    let CanonicalWriter { out, keys, entries, scratch, .. } = writer;
    let entries = &mut entries[entries_start..];
    entries.sort_by(|left, right| keys[left.key.clone()].cmp(&keys[right.key.clone()]));
    let key_of = |entry: &Entry| &keys[entry.key.clone()];
    let last_of_each_key = entries
        .iter()
        .enumerate()
        .filter(|(index, entry)| {
            entries
                .get(index + 1)
                .is_none_or(|next| key_of(next) != key_of(entry))
        });
    scratch.clear();
    scratch.push(b'{');
    for (position, (_, entry)) in last_of_each_key.enumerate() {
        if position > 0 {
            scratch.push(b',');
        }
        serde_json::to_writer(&mut *scratch, key_of(entry))
            .expect("writing a string to a Vec cannot fail");
        scratch.push(b':');
        scratch.extend_from_slice(&out[entry.value.clone()]);
    }
    scratch.push(b'}');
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
