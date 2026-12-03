//! One stored record: the keys of its table in a family file, as guatiao's value.
//!
//! A record keeps its keys in the order they were written in, as the text it is stored and
//! digested as: a document read from a file is put in key order first (`document_records`), and a
//! record a client puts is held as sent. It reads into its family's type with
//! [`StoredRecord::read`], which names the key that is not acceptable, never its value.

use std::fmt;

use guatiao::{Alloc, FromValue, Map, TryAsRef, Value};
use guatiao_serde::{SerdeValue, Serializable, from_serde};

use crate::provider_settings::in_key_order;

/// A record of one family as a provider stores it.
///
/// Two records are equal when they hold the same keys and values, whatever order the keys were
/// written in; a list keeps its order.
#[derive(Debug, Clone)]
pub struct StoredRecord(SerdeValue);

impl PartialEq for StoredRecord {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 || in_key_order(&self.0) == in_key_order(&other.0)
    }
}

impl Eq for StoredRecord {}

impl Default for StoredRecord {
    fn default() -> Self {
        Self(SerdeValue::new(Map::new().into()))
    }
}

impl StoredRecord {
    /// A record with no keys.
    pub fn new() -> Self {
        Self::default()
    }

    /// `value` as a record: what a person's text of it comes to when written and read back.
    ///
    /// # Errors
    ///
    /// A message when `value` holds what no text can spell.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let spelled = guatiao_serde::adapt::to_value_in(&Serializable::from(value), Alloc::rust())
            .map_err(|error| error.to_string())?;
        Ok(Self(spelled.into()))
    }

    /// Any serde object as a record: the way in for a caller that builds a record from its own
    /// typed struct, or reads one from a request body.
    ///
    /// # Errors
    ///
    /// A message when `object` cannot be written as a value.
    pub fn from_serde<T: serde::Serialize + ?Sized>(object: &T) -> Result<Self, String> {
        let value = guatiao_serde::adapt::to_value_in(object, Alloc::rust())
            .map_err(|error| error.to_string())?;
        Ok(Self(value.into()))
    }

    /// A record from a typed struct that derives guatiao's `ToValue`.
    ///
    /// # Errors
    ///
    /// A message when `typed` cannot be written as a value.
    pub fn of<T: guatiao::ToValue>(typed: &T) -> Result<Self, String> {
        let value = typed.to_value().map_err(|error| error.to_string())?;
        Self::from_value(&value)
    }

    /// The record as the value it is.
    pub fn value(&self) -> &Value {
        &self.0
    }

    /// Whether the record is an object, which every stored record is.
    pub fn is_object(&self) -> bool {
        self.map().is_some()
    }

    /// Whether it has no keys, or is not an object.
    pub fn is_empty(&self) -> bool {
        self.map().is_none_or(Map::is_empty)
    }

    /// The record as a value that can be changed in place.
    pub fn value_mut(&mut self) -> &mut Value {
        &mut self.0
    }

    /// The object's members, in the order they are held.
    pub fn map(&self) -> Option<&Map> {
        TryAsRef::<Map>::try_as_ref(&*self.0)
    }

    /// The value of one key.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.map()?.get(key)
    }

    /// The text of one key, when it is text.
    pub fn get_str(&self, key: &str) -> Option<&str> {
        <&str>::try_from(self.get(key)?).ok()
    }

    /// The record read into `T`.
    ///
    /// # Errors
    ///
    /// Names the first key that is not acceptable, never its value.
    pub fn read<T: FromValue>(&self) -> Result<T, String> {
        T::from_value(&self.0).map_err(|error| error.to_string())
    }

    /// The record with `key` set to `value`; a key already there keeps its place.
    #[must_use]
    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.insert(key, value);
        self
    }

    /// Sets `key`; a key already there keeps its place.
    pub fn insert(&mut self, key: &str, value: impl Into<Value>) {
        if let Some(map) = guatiao::TryAsMut::<Map>::try_as_mut(&mut *self.0) {
            map.set(key, value);
        }
    }

    /// Takes `key` out, returning what it held.
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        guatiao::TryAsMut::<Map>::try_as_mut(&mut *self.0)?.remove(key)
    }

    /// The JSON text of the record: what a SQL provider stores, and what a family's digest hashes.
    pub fn text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// A record from its JSON text.
    ///
    /// # Errors
    ///
    /// A message naming the position the text is refused at.
    pub fn from_text(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|error| error.to_string())
    }
}

impl fmt::Display for StoredRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text())
    }
}

impl serde::Serialize for StoredRecord {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serde::Serialize::serialize(&Serializable::from(&*self.0), serializer)
    }
}

impl FromValue for StoredRecord {
    fn from_value(value: &Value) -> Result<Self, guatiao::MapError> {
        StoredRecord::from_value(value).map_err(|_| guatiao::MapError::bad_value("a record"))
    }
}

impl guatiao::ToValue for StoredRecord {
    fn to_value_in(&self, alloc: Alloc) -> Result<Value, guatiao::ValueError> {
        self.0.clone_in(alloc)
    }
}

impl<'de> serde::Deserialize<'de> for StoredRecord {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self(from_serde(deserializer)?.into()))
    }
}

/// A record from a JSON literal, for tests: `json!` as `serde_json` has it, as a [`StoredRecord`].
#[cfg(test)]
macro_rules! json {
    ($($json:tt)+) => {
        $crate::directorates::m::config::stored::rec(serde_json::json!($($json)+))
    };
}
#[cfg(test)]
pub(crate) use json;

/// A record from a JSON value, for tests.
#[cfg(test)]
pub(crate) fn rec(json: serde_json::Value) -> StoredRecord {
    StoredRecord::from_serde(&json).unwrap()
}

/// A document from a JSON literal, for tests.
#[cfg(test)]
pub(crate) fn doc(json: serde_json::Value) -> Value {
    rec(json).value().clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_stay_in_the_order_they_came_in() {
        let record = StoredRecord::from_text(r#"{"b":{"z":1,"y":[{"d":1,"c":2}]},"a":0}"#).unwrap();
        assert_eq!(record.text(), r#"{"b":{"z":1,"y":[{"d":1,"c":2}]},"a":0}"#);
        let set = StoredRecord::new().with("b", 1).with("a", 2).with("b", 3);
        assert_eq!(set.text(), r#"{"b":3,"a":2}"#);
    }

    #[test]
    fn records_are_equal_whatever_order_their_keys_were_written_in() {
        let one = StoredRecord::from_text(r#"{"a":1,"b":{"x":1,"y":[1,2]}}"#).unwrap();
        let other = StoredRecord::from_text(r#"{"b":{"y":[1,2],"x":1},"a":1}"#).unwrap();
        assert_eq!(one, other);
        let reordered_list = StoredRecord::from_text(r#"{"a":1,"b":{"x":1,"y":[2,1]}}"#).unwrap();
        assert_ne!(one, reordered_list, "a list keeps its order");
        assert_ne!(one.text(), other.text(), "the text is as written");
    }

    #[test]
    fn numbers_and_text_keep_their_json_spelling() {
        let text = r#"{"f":1.5,"i":-7,"l":[1,{"k":[]}],"n":null,"s":"café","u":18446744073709551615,"w":2.0}"#;
        assert_eq!(StoredRecord::from_text(text).unwrap().text(), text);
    }

    #[test]
    fn a_text_that_is_a_data_uri_stays_text() {
        let record = StoredRecord::from_text(r#"{"k":"data:;base64,AAEC"}"#).unwrap();
        assert_eq!(record.get_str("k"), Some("data:;base64,AAEC"));
    }

    #[test]
    fn a_record_reads_into_its_type_naming_the_key_that_fails() {
        #[derive(Debug, PartialEq, guatiao::FromValue)]
        #[map(deny_unknown_fields)]
        struct Shape {
            name: String,
        }
        let ok = StoredRecord::from_text(r#"{"name":"x"}"#).unwrap();
        assert_eq!(ok.read::<Shape>().unwrap(), Shape { name: "x".into() });
        let bad = StoredRecord::from_text(r#"{"name":"x","bogus":1}"#).unwrap();
        assert!(bad.read::<Shape>().unwrap_err().contains("bogus"));
    }
}
