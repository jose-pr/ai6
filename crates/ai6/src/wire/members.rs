//! Readers for JSON members a stored or external document may spell in more than one way.

use std::fmt;
use std::marker::PhantomData;

#[cfg(feature = "daemon")]
use serde::de::DeserializeOwned;
use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[cfg(feature = "daemon")]
use super::OpaqueJson;

/// Members in the order the document wrote them, so rewriting one leaves the others where they
/// were.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Ordered<T>(Vec<(String, T)>);

impl<T> Default for Ordered<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> Ordered<T> {
    pub(crate) fn get(&self, key: &str) -> Option<&T> {
        self.0
            .iter()
            .find_map(|(name, member)| (name == key).then_some(member))
    }

    /// The member in its place, or at the end when there is none.
    pub(crate) fn set(&mut self, key: &str, member: T) {
        match self.0.iter_mut().find(|(name, _)| name == key) {
            Some((_, held)) => *held = member,
            None => self.0.push((key.to_owned(), member)),
        }
    }

    /// Drops the member and gives it back; the last member takes its place, as in serde_json's own
    /// object.
    pub(crate) fn remove(&mut self, key: &str) -> Option<T> {
        let at = self.0.iter().position(|(name, _)| name == key)?;
        Some(self.0.swap_remove(at).1)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Ordered<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Members<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Members<T> {
            type Value = Ordered<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut members: Ordered<T> = Ordered::default();
                while let Some((key, member)) = map.next_entry::<String, T>()? {
                    members.set(&key, member);
                }
                Ok(members)
            }
        }
        deserializer.deserialize_map(Members(PhantomData))
    }
}

impl<T: Serialize> Serialize for Ordered<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, member) in &self.0 {
            map.serialize_entry(key, member)?;
        }
        map.end()
    }
}

#[cfg(feature = "daemon")]
/// A member read as `T` when it is one, and as the default when it is anything else, so that one
/// member of the wrong type does not spoil the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Soft<T>(pub T);

#[cfg(feature = "daemon")]
impl<T: Default> Default for Soft<T> {
    fn default() -> Self {
        Self(T::default())
    }
}

#[cfg(feature = "daemon")]
impl<'de, T: DeserializeOwned + Default> Deserialize<'de> for Soft<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = OpaqueJson::deserialize(deserializer)?;
        Ok(Self(raw.read().unwrap_or_default()))
    }
}

#[cfg(feature = "daemon")]
/// A list read item by item: an item that is not a `T` is left out, and anything but a list is an
/// empty one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Items<T>(pub Vec<T>);

#[cfg(feature = "daemon")]
impl<T> Default for Items<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

#[cfg(feature = "daemon")]
impl<'de, T: DeserializeOwned> Deserialize<'de> for Items<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = OpaqueJson::deserialize(deserializer)?;
        let items: Vec<OpaqueJson> = raw.read().unwrap_or_default();
        Ok(Self(items.iter().filter_map(OpaqueJson::read).collect()))
    }
}

#[cfg(feature = "cables-mcp")]
impl<T> schemars::JsonSchema for Ordered<T> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Members".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": "object", "additionalProperties": true })
    }
}
