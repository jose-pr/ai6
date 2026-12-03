//! What crosses to a provider as its configuration: the record's settings as a Guatiao value,
//! and the check of those settings against the provider's own schema.

use guatiao::schema::read::SchemaRef;
use guatiao::schema::validate::validate_value;
use guatiao::{
    Alloc, FromValue, Map, MapError, Schema, ToValue, TryAsMut, TryAsRef, Value, ValueError,
};
use guatiao_serde::SerdeValue;

/// A JSON object (an Agent's `handler_settings`, a Theater's `access` settings) as a value.
///
/// # Errors
///
/// A message when the object holds a number a value cannot.
pub fn settings_value(
    settings: &serde_json::Map<String, serde_json::Value>,
) -> Result<Value, String> {
    guatiao_serde::from_serde(serde_json::Value::Object(settings.clone()))
        .map_err(|error: serde_json::Error| error.to_string())
}

/// A TOML table (an Operation's source settings) as a value.
///
/// # Errors
///
/// A message when the table holds what a value cannot.
pub fn table_value(table: &toml::Table) -> Result<Value, String> {
    guatiao_serde::from_serde(toml::Value::Table(table.clone()))
        .map_err(|error: toml::de::Error| error.to_string())
}

/// The first key of `settings` that `schema` (a provider's configuration schema) does not
/// declare, or whose value is not what the schema says, as a message naming `provider`. A key the
/// settings leave out is not required here: the Station adds its own defaults before building.
///
/// # Errors
///
/// The message above.
pub fn check_settings(provider: &str, schema: &Value, settings: &Value) -> Result<(), String> {
    let Some(schema) = SchemaRef::new(schema) else {
        return Ok(());
    };
    let Some(map) = TryAsRef::<Map>::try_as_ref(settings) else {
        return Err(format!("provider {provider:?}: settings must be a table"));
    };
    for entry in map {
        let key = entry.key();
        let Some(field) = schema.find(key) else {
            let known: Vec<String> = schema.fields().map(|f| f.key().to_string()).collect();
            return Err(format!(
                "provider {provider:?}: unknown setting {key:?} (it has {})",
                known.join(", ")
            ));
        };
        validate_value(field, entry.value())
            .map_err(|error| format!("provider {provider:?}: setting {key:?}: {error}"))?;
    }
    Ok(())
}

/// A provider's settings type read from a JSON object, as its schema declares it.
///
/// # Errors
///
/// A message naming the first key that is unknown or not acceptable.
pub fn settings_of<T: FromValue>(
    settings: &serde_json::Map<String, serde_json::Value>,
) -> Result<T, String> {
    T::from_value(&settings_value(settings)?).map_err(|error| error.to_string())
}

/// A provider's settings type read from TOML text, for a provider's own tests.
///
/// # Errors
///
/// A message naming the first key that is unknown or not acceptable.
pub fn settings_from_text<T: FromValue>(text: &str) -> Result<T, String> {
    let table: toml::Table = toml::from_str(text).map_err(|error| error.to_string())?;
    T::from_value(&table_value(&table)?).map_err(|error| error.to_string())
}

/// The `x-section` that marks a configuration field an Agent's `handler_settings` may set; every
/// other field belongs to the Station.
pub const AGENT_SECTION: &str = "agent";

/// Refuses a key of an Agent's `handler_settings` that `schema` (a provider's configuration
/// schema as JSON) does not mark [`AGENT_SECTION`], naming the provider and the key: which program
/// or path a Station runs is the Station record's to set, not the roster's.
///
/// # Errors
///
/// A message naming the provider and the key.
pub fn check_agent_settings(
    provider: &str,
    schema: &serde_json::Value,
    settings: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    let properties = schema
        .get("properties")
        .and_then(serde_json::Value::as_object);
    for key in settings.keys() {
        let section = properties
            .and_then(|properties| properties.get(key))
            .map(|property| {
                property
                    .get("x-section")
                    .and_then(serde_json::Value::as_str)
            });
        match section {
            Some(Some(AGENT_SECTION)) => {}
            Some(_) => {
                return Err(format!(
                    "provider {provider:?}: setting {key:?} is a Station setting; set it in the \
                     station record's [providers.{provider}], not in an Agent's handler_settings"
                ));
            }
            None => {
                let known: Vec<&str> = properties
                    .into_iter()
                    .flatten()
                    .filter(|(_, property)| {
                        property
                            .get("x-section")
                            .and_then(serde_json::Value::as_str)
                            == Some(AGENT_SECTION)
                    })
                    .map(|(name, _)| name.as_str())
                    .collect();
                return Err(format!(
                    "provider {provider:?}: unknown setting {key:?} (an Agent may set {})",
                    known.join(", ")
                ));
            }
        }
    }
    Ok(())
}

/// What a record holds for the provider it chose: an object whose keys that provider declares, as
/// guatiao's value.
///
/// AI6 does not know the keys before the provider is chosen, and the provider reads them into its
/// own settings type ([`ChosenSettings::read`]); the object is kept as written, with its keys in the
/// order they were set in and numbers, text and bytes as they came.
/// It serializes as the plain object, so a record's file or API form does not change.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
pub struct ChosenSettings(guatiao_serde::SerdeValue);

/// `value` with the keys of every object sorted.
fn in_key_order(value: &Value) -> Value {
    if let Ok(entries) = <&[guatiao::Entry]>::try_from(value) {
        let mut sorted: Vec<_> = entries.iter().collect();
        sorted.sort_by(|a, b| a.key().cmp(b.key()));
        let mut map = Map::new();
        for entry in sorted {
            map.set(entry.key(), in_key_order(entry.value()));
        }
        return map.into();
    }
    if let Ok(items) = <&[Value]>::try_from(value) {
        let mut list = guatiao::List::new();
        for item in items {
            list.push(in_key_order(item));
        }
        return list.into();
    }
    value.clone()
}

impl ChosenSettings {
    /// No settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// `value` as settings.
    ///
    /// # Errors
    ///
    /// [`MapError`] when `value` is not an object.
    pub fn from_value(value: &Value) -> Result<Self, MapError> {
        if TryAsRef::<Map>::try_as_ref(value).is_none() {
            return Err(MapError::bad_value("a table of settings"));
        }
        Ok(Self(value.clone().into()))
    }

    /// Any serde object (a JSON one, say) as settings: the way in for a provider that still hands
    /// its settings back as serde data (the Theater a Theater provider made).
    ///
    /// # Errors
    ///
    /// A message when `object` is not an object or holds a number a value cannot.
    pub fn from_serde<T: serde::Serialize + ?Sized>(object: &T) -> Result<Self, String> {
        let value = guatiao_serde::adapt::to_value_in(object, Alloc::rust())
            .map_err(|error| error.to_string())?;
        Self::from_value(&value).map_err(|error| error.to_string())
    }

    fn map(&self) -> Option<&Map> {
        TryAsRef::<Map>::try_as_ref(&*self.0)
    }

    /// The settings as the value they are.
    pub fn value(&self) -> &Value {
        &self.0
    }

    /// Whether no key is set.
    pub fn is_empty(&self) -> bool {
        self.map().is_none_or(Map::is_empty)
    }

    /// How many keys are set.
    pub fn len(&self) -> usize {
        self.map().map_or(0, Map::len)
    }

    /// The value of one key.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.map()?.get(key)
    }

    /// The text of one key, when it is text.
    pub fn get_str(&self, key: &str) -> Option<&str> {
        <&str>::try_from(self.get(key)?).ok()
    }

    /// Whether `key` is set.
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Every key with its value, in the order they were set.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.map()
            .into_iter()
            .flat_map(Map::iter)
            .map(|entry| (entry.key(), entry.value()))
    }

    /// Sets one key; a key already set keeps its place.
    pub fn insert(&mut self, key: &str, value: impl Into<Value>) {
        if let Some(map) = TryAsMut::<Map>::try_as_mut(&mut *self.0) {
            map.set(key, value);
        }
    }

    /// The settings with the keys of every object sorted, so the same keys written in another
    /// order are the same settings.
    #[must_use]
    pub fn in_key_order(self) -> Self {
        Self(in_key_order(&self.0).into())
    }

    /// [`insert`](Self::insert) on a value being built.
    #[must_use]
    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.insert(key, value);
        self
    }

    /// The settings read into the chosen provider's own type; the error names the member that
    /// failed.
    ///
    /// # Errors
    ///
    /// [`MapError`] naming the first member the type does not accept.
    pub fn read<T: FromValue>(&self) -> Result<T, MapError> {
        self.0.read()
    }
}

impl<'de> serde::Deserialize<'de> for ChosenSettings {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let held = <SerdeValue as serde::Deserialize>::deserialize(de)?;
        Self::from_value(&held).map_err(serde::de::Error::custom)
    }
}

impl FromValue for ChosenSettings {
    fn from_value(value: &Value) -> Result<Self, MapError> {
        ChosenSettings::from_value(value)
    }
}

impl ToValue for ChosenSettings {
    fn to_value_in(&self, alloc: Alloc) -> Result<Value, ValueError> {
        self.0.clone_in(alloc)
    }
}

impl Schema for ChosenSettings {
    fn kind(alloc: Alloc) -> guatiao::schema::KindBuilder {
        Map::kind(alloc)
    }
}

impl Default for ChosenSettings {
    fn default() -> Self {
        Self(SerdeValue::new(Map::new().into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, FromValue)]
    #[map(deny_unknown_fields)]
    struct Tls {
        verify: bool,
    }

    #[derive(Debug, PartialEq, FromValue)]
    #[map(deny_unknown_fields)]
    struct Chosen {
        host: String,
        port: Option<u16>,
        tls: Option<Tls>,
    }

    fn settings(json: &str) -> ChosenSettings {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn settings_read_into_the_providers_type_naming_the_member_that_fails() {
        let read: Chosen = settings(r#"{"host": "h", "port": 22, "tls": {"verify": true}}"#)
            .read()
            .unwrap();
        assert_eq!(
            read,
            Chosen {
                host: "h".to_owned(),
                port: Some(22),
                tls: Some(Tls { verify: true }),
            }
        );
        let wrong = settings(r#"{"host": "h", "tls": {"verify": "no"}}"#)
            .read::<Chosen>()
            .unwrap_err()
            .to_string();
        assert!(wrong.contains("tls") && wrong.contains("verify"), "{wrong}");
        let unknown = settings(r#"{"host": "h", "bogus": 1}"#)
            .read::<Chosen>()
            .unwrap_err()
            .to_string();
        assert!(unknown.contains("bogus"), "{unknown}");
    }

    #[test]
    fn settings_that_are_not_a_table_are_refused() {
        for text in ["5", "\"x\"", "[1]", "null"] {
            let refused = serde_json::from_str::<ChosenSettings>(text)
                .unwrap_err()
                .to_string();
            assert!(refused.contains("a table of settings"), "{text}: {refused}");
        }
    }

    #[test]
    fn numbers_and_text_keep_their_json_spelling_and_bytes_are_a_data_uri() {
        let text = r#"{"i":-7,"u":18446744073709551615,"f":1.5,"w":2.0,"s":"café","n":null,"l":[1,{"k":[]}]}"#;
        let held = settings(text);
        assert_eq!(
            serde_json::to_string(&held).unwrap(),
            r#"{"i":-7,"u":18446744073709551615,"f":1.5,"w":2.0,"s":"café","n":null,"l":[1,{"k":[]}]}"#
        );
        // A serde_json map had no bytes; a value may, and a text format spells them as a data URI.
        let with_bytes = ChosenSettings::new().with("key", vec![0_u8, 1, 2]);
        let written = serde_json::to_string(&with_bytes).unwrap();
        assert_eq!(written, r#"{"key":"data:;base64,AAEC"}"#);
        // The trade of that spelling: a text that is itself a data URI reads back as bytes.
        let back: ChosenSettings = serde_json::from_str(&written).unwrap();
        assert_eq!(back, with_bytes);
        assert_eq!(back.get_str("key"), None);
    }

    #[test]
    fn insert_keeps_the_place_of_a_key_and_in_key_order_sorts_every_object() {
        let mut held = ChosenSettings::new().with("b", 1).with("a", 2);
        held.insert("b", 3);
        assert_eq!(serde_json::to_string(&held).unwrap(), r#"{"b":3,"a":2}"#);
        let sorted = settings(r#"{"b":{"z":1,"y":[{"d":1,"c":2}]},"a":0}"#).in_key_order();
        assert_eq!(
            serde_json::to_string(&sorted).unwrap(),
            r#"{"a":0,"b":{"y":[{"c":2,"d":1}],"z":1}}"#
        );
    }
}
