//! JSON carried in an external protocol or tool payload.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value::{Array, Object, String as JsonString};

/// An external payload carried through an AI6 envelope.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
// typed-boundary: free-form External protocol and tool content
pub struct OpaqueJson(serde_json::Value);

impl OpaqueJson {
    /// Captures a payload at its source.
    pub fn capture(input: impl Serialize) -> serde_json::Result<Self> {
        serde_json::to_value(input).map(Self)
    }

    /// Decodes the payload when its owner supplies the type.
    pub fn decode<T: DeserializeOwned>(self) -> serde_json::Result<T> {
        serde_json::from_value(self.0)
    }

    pub(crate) fn read<T: DeserializeOwned>(&self) -> Option<T> {
        T::deserialize(&self.0).ok()
    }

    pub(crate) fn as_deserializer(
        &self,
    ) -> impl serde::de::IntoDeserializer<'_, serde_json::Error> {
        &self.0
    }

    /// The payload as compact JSON with every object's keys in sorted order, so equal payloads
    /// digest alike.
    #[must_use]
    pub fn canonical(&self) -> String {
        canonical(&self.0)
    }

    /// Whether the external payload was JSON null.
    pub fn is_null(&self) -> bool {
        self.0.is_null()
    }

    /// Whether the external payload is an object.
    pub fn is_object(&self) -> bool {
        self.0.is_object()
    }

    /// Whether this payload has no fixed object fields.
    pub fn is_empty_object(&self) -> bool {
        self.0.is_null() || self.0.as_object().is_some_and(serde_json::Map::is_empty)
    }

    /// Rewrites every string value, leaving object keys as they are.
    pub fn rewrite_values(&mut self, rewrite: &impl Fn(&str) -> String) {
        let mut pending = vec![&mut self.0];
        while let Some(value) = pending.pop() {
            match value {
                JsonString(text) => *text = rewrite(text),
                Array(items) => pending.extend(items),
                Object(fields) => pending.extend(fields.values_mut()),
                _ => {}
            }
        }
    }

    /// Rewrites every string, including object keys, before carrying it into a log.
    pub fn rewrite_strings(&mut self, rewrite: &impl Fn(&str) -> String) {
        let mut pending = vec![&mut self.0];
        while let Some(value) = pending.pop() {
            match value {
                JsonString(text) => *text = rewrite(text),
                Array(items) => pending.extend(items),
                Object(fields) => {
                    *fields = std::mem::take(fields)
                        .into_iter()
                        .map(|(key, item)| (rewrite(&key), item))
                        .collect();
                    pending.extend(fields.values_mut());
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
impl OpaqueJson {
    /// `value` as a payload, for a test that writes JSON by hand.
    pub(crate) fn of(value: serde_json::Value) -> Self {
        Self(value)
    }

    /// The payload as a JSON value, for a test to index.
    pub(crate) fn json(&self) -> serde_json::Value {
        self.0.clone()
    }
}

impl guatiao::Schema for OpaqueJson {
    fn kind(alloc: guatiao::Alloc) -> guatiao::schema::KindBuilder {
        guatiao::schema::KindBuilder::any_in(alloc)
    }
}

// typed-boundary: free-form External protocol and tool content
fn canonical(value: &serde_json::Value) -> String {
    match value {
        Object(fields) => {
            let mut keys: Vec<&String> = fields.keys().collect();
            keys.sort();
            let members: Vec<String> = keys
                .into_iter()
                .map(|key| {
                    format!(
                        "{}:{}",
                        JsonString(key.clone()),
                        canonical(&fields[key.as_str()])
                    )
                })
                .collect();
            format!("{{{}}}", members.join(","))
        }
        Array(items) => {
            let items: Vec<String> = items.iter().map(canonical).collect();
            format!("[{}]", items.join(","))
        }
        other => other.to_string(),
    }
}
