use serde::{
    Serialize,
    ser,
};
use serde_json::Error;

use super::CanonicalWriter;

pub(super) struct ArrayWriter<'writer> {
    writer: &'writer mut CanonicalWriter,
    first: bool,
}

impl<'writer> ArrayWriter<'writer> {
    pub(super) fn open(writer: &'writer mut CanonicalWriter) -> Self {
        writer.out.push(b'[');
        ArrayWriter { writer, first: true }
    }

    fn write_element<Value: Serialize + ?Sized>(&mut self, value: &Value) -> Result<(), Error> {
        if !self.first {
            self.writer.out.push(b',');
        }
        self.first = false;
        value.serialize(&mut *self.writer)
    }

    fn close(self) -> &'writer mut CanonicalWriter {
        self.writer.out.push(b']');
        self.writer
    }
}

impl ser::SerializeSeq for ArrayWriter<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_element<Value: Serialize + ?Sized>(&mut self, value: &Value) -> Result<(), Error> {
        self.write_element(value)
    }

    fn end(self) -> Result<(), Error> {
        self.close();
        Ok(())
    }
}

impl ser::SerializeTuple for ArrayWriter<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_element<Value: Serialize + ?Sized>(&mut self, value: &Value) -> Result<(), Error> {
        self.write_element(value)
    }

    fn end(self) -> Result<(), Error> {
        self.close();
        Ok(())
    }
}

impl ser::SerializeTupleStruct for ArrayWriter<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<Value: Serialize + ?Sized>(&mut self, value: &Value) -> Result<(), Error> {
        self.write_element(value)
    }

    fn end(self) -> Result<(), Error> {
        self.close();
        Ok(())
    }
}

impl ser::SerializeTupleVariant for ArrayWriter<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<Value: Serialize + ?Sized>(&mut self, value: &Value) -> Result<(), Error> {
        self.write_element(value)
    }

    fn end(self) -> Result<(), Error> {
        self.close().out.push(b'}');
        Ok(())
    }
}
