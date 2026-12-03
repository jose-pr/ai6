//! Canonical JSON: compact, with the members of every object in key order, whatever order the
//! value's own serialisation gave them.

use std::collections::BTreeMap;
use std::fmt::Display;

use serde::Serialize;
use serde::ser::{
    self, Impossible, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
    SerializeTuple, SerializeTupleStruct, SerializeTupleVariant,
};

/// The canonical JSON text of `value`.
///
/// # Errors
///
/// What the value's own serialisation refuses, and a map key that is not text or a number.
pub(crate) fn to_string<T: Serialize + ?Sized>(value: &T) -> Result<String, Error> {
    value.serialize(Canonical)
}

/// Why a value has no canonical text.
#[derive(Debug)]
pub(crate) struct Error(String);

impl Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl ser::Error for Error {
    fn custom<T: Display>(message: T) -> Self {
        Self(message.to_string())
    }
}

fn json<T: Serialize + ?Sized>(value: &T) -> Result<String, Error> {
    serde_json::to_string(value).map_err(ser::Error::custom)
}

/// Writes each value as text, the way `serde_json` writes it, but objects in key order.
struct Canonical;

/// The members of an object, by key, each already written.
#[derive(Default)]
struct Members {
    members: BTreeMap<String, String>,
    key: Option<String>,
}

impl Members {
    fn text(self) -> String {
        let members: Vec<String> = self
            .members
            .into_iter()
            .map(|(key, value)| format!("{}:{value}", json(&key).unwrap_or_default()))
            .collect();
        format!("{{{}}}", members.join(","))
    }
}

/// An object under a variant's name, or a plain one.
struct Object {
    members: Members,
    variant: Option<&'static str>,
}

impl Object {
    fn finish(self) -> Result<String, Error> {
        let text = self.members.text();
        match self.variant {
            Some(name) => Ok(format!("{{{}:{text}}}", json(name)?)),
            None => Ok(text),
        }
    }
}

/// A list, or a variant holding one.
struct List {
    items: Vec<String>,
    variant: Option<&'static str>,
}

impl List {
    fn finish(self) -> Result<String, Error> {
        let text = format!("[{}]", self.items.join(","));
        match self.variant {
            Some(name) => Ok(format!("{{{}:{text}}}", json(name)?)),
            None => Ok(text),
        }
    }
}

/// A map key as the text of an object member.
struct Key;

impl ser::Serializer for Key {
    type Ok = String;
    type Error = Error;
    type SerializeSeq = Impossible<String, Error>;
    type SerializeTuple = Impossible<String, Error>;
    type SerializeTupleStruct = Impossible<String, Error>;
    type SerializeTupleVariant = Impossible<String, Error>;
    type SerializeMap = Impossible<String, Error>;
    type SerializeStruct = Impossible<String, Error>;
    type SerializeStructVariant = Impossible<String, Error>;

    fn serialize_str(self, value: &str) -> Result<String, Error> {
        Ok(value.to_owned())
    }
    fn serialize_char(self, value: char) -> Result<String, Error> {
        Ok(value.to_string())
    }
    fn serialize_bool(self, value: bool) -> Result<String, Error> {
        Ok(value.to_string())
    }
    fn serialize_i8(self, value: i8) -> Result<String, Error> {
        Ok(value.to_string())
    }
    fn serialize_i16(self, value: i16) -> Result<String, Error> {
        Ok(value.to_string())
    }
    fn serialize_i32(self, value: i32) -> Result<String, Error> {
        Ok(value.to_string())
    }
    fn serialize_i64(self, value: i64) -> Result<String, Error> {
        Ok(value.to_string())
    }
    fn serialize_u8(self, value: u8) -> Result<String, Error> {
        Ok(value.to_string())
    }
    fn serialize_u16(self, value: u16) -> Result<String, Error> {
        Ok(value.to_string())
    }
    fn serialize_u32(self, value: u32) -> Result<String, Error> {
        Ok(value.to_string())
    }
    fn serialize_u64(self, value: u64) -> Result<String, Error> {
        Ok(value.to_string())
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<String, Error> {
        Ok(variant.to_owned())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<String, Error> {
        value.serialize(Key)
    }
    fn serialize_f32(self, _: f32) -> Result<String, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
    fn serialize_f64(self, _: f64) -> Result<String, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<String, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
    fn serialize_none(self) -> Result<String, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
    fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<String, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
    fn serialize_unit(self) -> Result<String, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<String, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<String, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self::SerializeStruct, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Error> {
        Err(ser::Error::custom("a key is text or a whole number"))
    }
}

impl ser::Serializer for Canonical {
    type Ok = String;
    type Error = Error;
    type SerializeSeq = List;
    type SerializeTuple = List;
    type SerializeTupleStruct = List;
    type SerializeTupleVariant = List;
    type SerializeMap = Object;
    type SerializeStruct = Object;
    type SerializeStructVariant = Object;

    fn serialize_bool(self, value: bool) -> Result<String, Error> {
        json(&value)
    }
    fn serialize_i8(self, value: i8) -> Result<String, Error> {
        json(&value)
    }
    fn serialize_i16(self, value: i16) -> Result<String, Error> {
        json(&value)
    }
    fn serialize_i32(self, value: i32) -> Result<String, Error> {
        json(&value)
    }
    fn serialize_i64(self, value: i64) -> Result<String, Error> {
        json(&value)
    }
    fn serialize_u8(self, value: u8) -> Result<String, Error> {
        json(&value)
    }
    fn serialize_u16(self, value: u16) -> Result<String, Error> {
        json(&value)
    }
    fn serialize_u32(self, value: u32) -> Result<String, Error> {
        json(&value)
    }
    fn serialize_u64(self, value: u64) -> Result<String, Error> {
        json(&value)
    }
    fn serialize_f32(self, value: f32) -> Result<String, Error> {
        json(&value)
    }
    fn serialize_f64(self, value: f64) -> Result<String, Error> {
        json(&value)
    }
    fn serialize_char(self, value: char) -> Result<String, Error> {
        json(&value)
    }
    fn serialize_str(self, value: &str) -> Result<String, Error> {
        json(value)
    }
    fn serialize_bytes(self, value: &[u8]) -> Result<String, Error> {
        json(value)
    }
    fn serialize_none(self) -> Result<String, Error> {
        Ok("null".to_owned())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<String, Error> {
        value.serialize(Canonical)
    }
    fn serialize_unit(self) -> Result<String, Error> {
        Ok("null".to_owned())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<String, Error> {
        Ok("null".to_owned())
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<String, Error> {
        json(variant)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<String, Error> {
        value.serialize(Canonical)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<String, Error> {
        Ok(format!(
            "{{{}:{}}}",
            json(variant)?,
            value.serialize(Canonical)?
        ))
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<List, Error> {
        Ok(List {
            items: Vec::new(),
            variant: None,
        })
    }
    fn serialize_tuple(self, _: usize) -> Result<List, Error> {
        self.serialize_seq(None)
    }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<List, Error> {
        self.serialize_seq(None)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<List, Error> {
        Ok(List {
            items: Vec::new(),
            variant: Some(variant),
        })
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Object, Error> {
        Ok(Object {
            members: Members::default(),
            variant: None,
        })
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Object, Error> {
        self.serialize_map(None)
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Object, Error> {
        Ok(Object {
            members: Members::default(),
            variant: Some(variant),
        })
    }
}

impl SerializeSeq for List {
    type Ok = String;
    type Error = Error;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.items.push(value.serialize(Canonical)?);
        Ok(())
    }
    fn end(self) -> Result<String, Error> {
        self.finish()
    }
}

impl SerializeTuple for List {
    type Ok = String;
    type Error = Error;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> Result<String, Error> {
        self.finish()
    }
}

impl SerializeTupleStruct for List {
    type Ok = String;
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> Result<String, Error> {
        self.finish()
    }
}

impl SerializeTupleVariant for List {
    type Ok = String;
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> Result<String, Error> {
        self.finish()
    }
}

impl SerializeMap for Object {
    type Ok = String;
    type Error = Error;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Error> {
        self.members.key = Some(key.serialize(Key)?);
        Ok(())
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        let key = self
            .members
            .key
            .take()
            .ok_or_else(|| ser::Error::custom("a value with no key"))?;
        self.members
            .members
            .insert(key, value.serialize(Canonical)?);
        Ok(())
    }
    fn end(self) -> Result<String, Error> {
        self.finish()
    }
}

impl SerializeStruct for Object {
    type Ok = String;
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        self.members
            .members
            .insert(key.to_owned(), value.serialize(Canonical)?);
        Ok(())
    }
    fn end(self) -> Result<String, Error> {
        self.finish()
    }
}

impl SerializeStructVariant for Object {
    type Ok = String;
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        SerializeStruct::serialize_field(self, key, value)
    }
    fn end(self) -> Result<String, Error> {
        self.finish()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Serialize;

    use super::to_string;

    #[derive(Serialize)]
    struct Inner {
        z: u8,
        a: Option<&'static str>,
    }

    #[derive(Serialize)]
    enum Shape {
        Unit,
        Tuple(u8, u8),
        Struct { b: u8, a: u8 },
        Newtype(Inner),
    }

    #[test]
    fn objects_are_in_key_order_at_every_depth_and_text_is_written_as_json() {
        let mut map = BTreeMap::new();
        map.insert(2_u8, vec![Inner { z: 1, a: None }]);
        map.insert(
            1,
            vec![Inner {
                z: 2,
                a: Some("q\"\u{e9}\n"),
            }],
        );
        assert_eq!(
            to_string(&map).unwrap(),
            r#"{"1":[{"a":"q\"é\n","z":2}],"2":[{"a":null,"z":1}]}"#
        );
        assert_eq!(
            to_string(&[
                Shape::Unit,
                Shape::Tuple(1, 2),
                Shape::Struct { b: 1, a: 2 },
                Shape::Newtype(Inner { z: 0, a: None })
            ])
            .unwrap(),
            r#"["Unit",{"Tuple":[1,2]},{"Struct":{"a":2,"b":1}},{"Newtype":{"a":null,"z":0}}]"#
        );
        assert!(to_string(&f64::NAN).unwrap() == "null");
    }
}
