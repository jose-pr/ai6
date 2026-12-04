//! A2UI v1.0 messages as the types AI6's catalog (`dev.coqui.ai6/views/1.0`) allows.
//!
//! A payload is checked against the catalog's JSON Schema first and only then read into these
//! types, so a field the catalog does not name cannot be here. What stays untyped is open by
//! definition: the data model (any JSON, typed by the paths that read it), a form's
//! guatiao-intake documents (`schema`, `form`, `value`, `fixed`, which guatiao owns) and a
//! vendor extension's payload.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use serde::de::value::{MapAccessDeserializer, MapDeserializer, SeqDeserializer};
use serde::de::{
    self, DeserializeOwned, Deserializer, IntoDeserializer, MapAccess, SeqAccess, Visitor,
};
use serde::{Deserialize, Serialize, Serializer, forward_to_deserialize_any};
use serde_json::Number;

/// A view: the messages of one surface, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct View {
    pub(crate) messages: Vec<Message>,
}

/// The A2UI protocol version a message names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Version {
    #[serde(rename = "1.0")]
    V1_0,
}

/// One message to the renderer; a view holds the three kinds that build a surface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Message {
    pub(crate) version: Version,
    #[serde(flatten)]
    pub(crate) body: MessageBody,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum MessageBody {
    CreateSurface(CreateSurface),
    UpdateComponents(UpdateComponents),
    UpdateDataModel(UpdateDataModel),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CreateSurface {
    pub(crate) surface_id: String,
    pub(crate) catalog_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) send_data_model: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) components: Option<Vec<Component>>,
    /// The initial data model: any JSON object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) data_model: Option<DataObject>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) metadata: Option<Metadata>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateComponents {
    pub(crate) surface_id: String,
    pub(crate) components: Vec<Component>,
}

/// Sets, or with a `null` value deletes, what a JSON Pointer names in the data model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateDataModel {
    pub(crate) surface_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    /// Any JSON; it is the value of the data model at `path`.
    #[serde(default)]
    pub(crate) value: DataValue,
}

/// Vendor extensions of a surface or a component.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Metadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) extensions: Option<DataObject>,
}

/// Any JSON a view carries and AI6 does not own: the data model an agent's surface binds, a
/// bound value, a form's values and a vendor extension's payload. AI6 bounds it (depth, size,
/// pointers) and reads it through the accessors here, never as a bare JSON value.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) enum DataValue {
    #[default]
    Null,
    Bool(bool),
    Number(Number),
    Text(String),
    List(Vec<DataValue>),
    Object(DataObject),
}

/// A JSON object of [`DataValue`]s, keys in order.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct DataObject(BTreeMap<String, DataValue>);

impl DataValue {
    /// The data a serializable value is, such as a JSON document a reader parsed.
    pub(crate) fn of<T: Serialize + ?Sized>(value: &T) -> Result<Self, serde_json::Error> {
        Self::deserialize(&serde_json::to_value(value)?)
    }

    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn object(&self) -> Option<&DataObject> {
        match self {
            Self::Object(map) => Some(map),
            _ => None,
        }
    }

    pub(crate) fn list(&self) -> Option<&[DataValue]> {
        match self {
            Self::List(items) => Some(items),
            _ => None,
        }
    }

    pub(crate) fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// The value as a `T`, when its shape is `T`'s.
    pub(crate) fn read<T: DeserializeOwned>(&self) -> Result<T, de::value::Error> {
        T::deserialize(self)
    }
}

impl DataObject {
    /// The members a serializable object is.
    #[cfg(test)]
    pub(crate) fn of<T: Serialize + ?Sized>(value: &T) -> Result<Self, serde_json::Error> {
        Self::deserialize(&serde_json::to_value(value)?)
    }

    pub(crate) fn member(&self, key: &str) -> Option<&DataValue> {
        self.0.get(key)
    }

    pub(crate) fn contains(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = &String> {
        self.0.keys()
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &DataValue> {
        self.0.values()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &DataValue)> {
        self.0.iter()
    }

    pub(crate) fn insert(&mut self, key: String, value: DataValue) {
        self.0.insert(key, value);
    }

    pub(crate) fn remove(&mut self, key: &str) {
        self.0.remove(key);
    }

    /// The member at `key`, made `null` first when there is none.
    fn slot(&mut self, key: &str) -> &mut DataValue {
        self.0.entry(key.to_owned()).or_default()
    }
}

impl Serialize for DataValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Bool(value) => serializer.serialize_bool(*value),
            Self::Number(value) => value.serialize(serializer),
            Self::Text(value) => serializer.serialize_str(value),
            Self::List(items) => serializer.collect_seq(items),
            Self::Object(map) => map.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for DataValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Reader;

        impl<'de> Visitor<'de> for Reader {
            type Value = DataValue;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("any JSON value")
            }

            fn visit_unit<E: de::Error>(self) -> Result<DataValue, E> {
                Ok(DataValue::Null)
            }

            fn visit_none<E: de::Error>(self) -> Result<DataValue, E> {
                Ok(DataValue::Null)
            }

            fn visit_some<D: Deserializer<'de>>(self, inner: D) -> Result<DataValue, D::Error> {
                DataValue::deserialize(inner)
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<DataValue, E> {
                Ok(DataValue::Bool(value))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<DataValue, E> {
                Ok(DataValue::Number(Number::from(value)))
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<DataValue, E> {
                Ok(DataValue::Number(Number::from(value)))
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<DataValue, E> {
                Number::from_f64(value)
                    .map(DataValue::Number)
                    .ok_or_else(|| E::custom("a number is finite"))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<DataValue, E> {
                Ok(DataValue::Text(value.to_owned()))
            }

            fn visit_string<E: de::Error>(self, value: String) -> Result<DataValue, E> {
                Ok(DataValue::Text(value))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<DataValue, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(DataValue::List(items))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<DataValue, A::Error> {
                let mut members = BTreeMap::new();
                while let Some((key, value)) = map.next_entry::<String, DataValue>()? {
                    members.insert(key, value);
                }
                Ok(DataValue::Object(DataObject(members)))
            }
        }

        deserializer.deserialize_any(Reader)
    }
}

/// Reads a `T` out of a value already held, as `serde_json::from_value` does out of JSON.
impl<'de> Deserializer<'de> for &'de DataValue {
    type Error = de::value::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self {
            DataValue::Null => visitor.visit_unit(),
            DataValue::Bool(value) => visitor.visit_bool(*value),
            DataValue::Number(number) => {
                if let Some(value) = number.as_u64() {
                    visitor.visit_u64(value)
                } else if let Some(value) = number.as_i64() {
                    visitor.visit_i64(value)
                } else {
                    visitor.visit_f64(number.as_f64().unwrap_or_default())
                }
            }
            DataValue::Text(text) => visitor.visit_borrowed_str(text),
            DataValue::List(items) => {
                let mut seq = SeqDeserializer::<_, de::value::Error>::new(items.iter());
                let read = visitor.visit_seq(&mut seq)?;
                seq.end()?;
                Ok(read)
            }
            DataValue::Object(map) => map.deserialize_any(visitor),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self {
            DataValue::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self {
            DataValue::Text(text) => visitor.visit_enum(text.as_str().into_deserializer()),
            DataValue::Object(map) => map.deserialize_enum(name, variants, visitor),
            _ => Err(de::Error::custom(
                "a string or a one-member object names a variant",
            )),
        }
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf unit
        unit_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}

impl<'de> Deserializer<'de> for &'de DataObject {
    type Error = de::value::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        let mut map = MapDeserializer::<'_, _, de::value::Error>::new(
            self.0.iter().map(|(key, value)| (key.as_str(), value)),
        );
        let read = visitor.visit_map(&mut map)?;
        map.end()?;
        Ok(read)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        if self.0.len() != 1 {
            return Err(de::Error::custom(
                "a variant is named by a one-member object",
            ));
        }
        let members = MapDeserializer::<'_, _, de::value::Error>::new(
            self.0.iter().map(|(key, value)| (key.as_str(), value)),
        );
        visitor.visit_enum(MapAccessDeserializer::new(members))
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf unit
        unit_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}

impl<'de> IntoDeserializer<'de, de::value::Error> for &'de DataValue {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self {
        self
    }
}

/// A form's `schema`: a JSON Schema object of the guatiao-intake kind. It stays a named
/// document here because guatiao's owned schema type (`SchemaDoc`) is not in the pinned
/// revision; the properties are read through [`FormSchema::properties`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct FormSchema(DataObject);

impl FormSchema {
    /// The schema's `properties`, one schema per field.
    pub(crate) fn properties(&self) -> Option<&DataObject> {
        self.0.member("properties")?.object()
    }

    /// The whole document, for guatiao to read.
    pub(crate) fn document(&self) -> &DataObject {
        &self.0
    }
}

/// A component: what every one carries, and what its kind adds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Component {
    pub(crate) id: String,
    #[serde(
        rename = "@catalogId",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) catalog_id: Option<String>,
    #[serde(
        rename = "@accessibility",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) accessibility: Option<Accessibility>,
    #[serde(rename = "@metadata", default, skip_serializing_if = "Option::is_none")]
    pub(crate) metadata: Option<Metadata>,
    #[serde(flatten)]
    pub(crate) kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Accessibility {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) label: Option<Dynamic<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<Dynamic<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) live: Option<Live>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) hidden: Option<Dynamic<bool>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Live {
    Off,
    Polite,
    Assertive,
}

/// What a component is, tagged by its `component` field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "component")]
pub(crate) enum Kind {
    Ai6View(ViewRoot),
    Column(Layout),
    Row(Layout),
    Ai6Text(Text),
    Ai6Table(Table),
    Ai6KeyValues(KeyValues),
    Ai6Chart(Chart),
    Ai6Schedule(Schedule),
    Ai6Graph(Graph),
    Ai6Svg(Svg),
    Ai6Card(Card),
    Ai6Timeline(Timeline),
    Ai6Diff(Diff),
    Ai6Form(Form),
}

impl Kind {
    /// The children a container names, if it is one.
    pub(crate) fn children(&self) -> Option<&Children> {
        match self {
            Self::Ai6View(view) => Some(&view.children),
            Self::Column(layout) | Self::Row(layout) => Some(&layout.children),
            _ => None,
        }
    }

    /// The name the `component` field gives it.
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Ai6View(_) => "Ai6View",
            Self::Column(_) => "Column",
            Self::Row(_) => "Row",
            Self::Ai6Text(_) => "Ai6Text",
            Self::Ai6Table(_) => "Ai6Table",
            Self::Ai6KeyValues(_) => "Ai6KeyValues",
            Self::Ai6Chart(_) => "Ai6Chart",
            Self::Ai6Schedule(_) => "Ai6Schedule",
            Self::Ai6Graph(_) => "Ai6Graph",
            Self::Ai6Svg(_) => "Ai6Svg",
            Self::Ai6Card(_) => "Ai6Card",
            Self::Ai6Timeline(_) => "Ai6Timeline",
            Self::Ai6Diff(_) => "Ai6Diff",
            Self::Ai6Form(_) => "Ai6Form",
        }
    }

    /// Whether this component only arranges others (a Column or a Row) or is the root.
    pub(crate) fn is_container(&self) -> bool {
        matches!(self, Self::Ai6View(_) | Self::Column(_) | Self::Row(_))
    }
}

/// The root of a view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ViewRoot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<Dynamic<String>>,
    pub(crate) children: Children,
}

/// A Column or a Row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Layout {
    pub(crate) children: Children,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) justify: Option<Justify>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) align: Option<Align>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Justify {
    Start,
    Center,
    End,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Align {
    Start,
    Center,
    End,
    Stretch,
}

/// The components a container holds: named ones, or one prototype repeated for each item of a
/// list in the data model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Children {
    List(Vec<String>),
    Template(Template),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Template {
    pub(crate) component_id: String,
    pub(crate) path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Text {
    pub(crate) markdown: Dynamic<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Table {
    /// The column headers; each is plain text.
    pub(crate) columns: Dynamic<Vec<String>>,
    pub(crate) rows: Dynamic<Vec<Vec<Dynamic<Scalar>>>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct KeyValues {
    pub(crate) items: Dynamic<Vec<KeyValue>>,
}

/// A labelled scalar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct KeyValue {
    pub(crate) key: Dynamic<String>,
    pub(crate) value: Dynamic<Scalar>,
}

/// Text, a number, true, false or null.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Scalar {
    Null,
    Bool(bool),
    Number(Number),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Chart {
    pub(crate) chart: ChartKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stacked: Option<Dynamic<bool>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<Dynamic<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) x_label: Option<Dynamic<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) y_label: Option<Dynamic<String>>,
    pub(crate) series: Dynamic<Vec<Series>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ChartKind {
    Bar,
    Line,
    Pie,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Series {
    pub(crate) name: Dynamic<String>,
    pub(crate) points: Vec<Point>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Point {
    pub(crate) x: Dynamic<Scalar>,
    pub(crate) y: Dynamic<Number>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Schedule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<Dynamic<String>>,
    pub(crate) rows: Dynamic<Vec<ScheduleRow>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ScheduleRow {
    pub(crate) label: Dynamic<String>,
    pub(crate) start: Dynamic<ScheduleTime>,
    pub(crate) end: Dynamic<ScheduleTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) state: Option<Dynamic<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) link: Option<Dynamic<String>>,
}

/// An RFC 3339 time or a number on the schedule's axis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum ScheduleTime {
    Text(String),
    Number(Number),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Graph {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<Dynamic<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) layout: Option<GraphLayout>,
    pub(crate) nodes: Dynamic<Vec<GraphNode>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) edges: Option<Dynamic<Vec<GraphEdge>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum GraphLayout {
    Layered,
    Tree,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct GraphNode {
    pub(crate) id: String,
    pub(crate) label: Dynamic<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) kind: Option<NodeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) state: Option<Dynamic<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) link: Option<Dynamic<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum NodeKind {
    Operation,
    Station,
    Theater,
    Mission,
    Run,
    Agent,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct GraphEdge {
    pub(crate) from: String,
    pub(crate) to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) label: Option<Dynamic<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Svg {
    pub(crate) title: Dynamic<String>,
    /// The drawing; the gateway holds it in the canonical form of `svg::sanitize`.
    pub(crate) svg: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Card {
    pub(crate) card: CardKind,
    pub(crate) entity_id: String,
    #[serde(
        rename = "operation_id",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) operation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) state: Option<Dynamic<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) fields: Option<Dynamic<Vec<KeyValue>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CardKind {
    Mission,
    Station,
    Theater,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Timeline {
    pub(crate) items: Dynamic<Vec<TimelineItem>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct TimelineItem {
    /// Unix seconds.
    pub(crate) at: Dynamic<Number>,
    pub(crate) label: Dynamic<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) detail: Option<Dynamic<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Diff {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<Dynamic<String>>,
    pub(crate) before: Dynamic<String>,
    pub(crate) after: Dynamic<String>,
}

/// A draft of one `propose_*` tool's input. `schema`, `form`, `value` and `fixed` are
/// guatiao-intake documents, which guatiao reads and checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Form {
    pub(crate) tool: String,
    pub(crate) title: Dynamic<String>,
    pub(crate) schema: FormSchema,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) form: Option<DataObject>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) value: Option<DataObject>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) fixed: Option<DataObject>,
}

/// A value a field takes: written out, read from the data model at a path, or computed by a
/// pure catalog function.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Dynamic<T> {
    Path(Binding),
    Call(Box<FunctionCall>),
    Literal(T),
}

/// `{"@path": POINTER}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Binding {
    #[serde(rename = "@path")]
    pub(crate) path: String,
}

/// What a [`Dynamic`] comes to at the gateway.
enum Resolved<'a, T: Clone> {
    /// Written out in the view.
    Literal(&'a T),
    /// Read from the data model.
    Bound(T),
    /// Computed by the renderer, or a path with nothing at it: not known here.
    Unknown,
}

impl<'a, T: Clone> Resolved<'a, T> {
    /// The value when it is known.
    pub(crate) fn known(self) -> Option<Cow<'a, T>> {
        match self {
            Self::Literal(value) => Some(Cow::Borrowed(value)),
            Self::Bound(value) => Some(Cow::Owned(value)),
            Self::Unknown => None,
        }
    }
}

impl<T> Dynamic<T> {
    /// Whether this is a function call.
    pub(crate) fn is_call(&self) -> bool {
        matches!(self, Self::Call(_))
    }
}

impl<T: Clone + DeserializeOwned> Dynamic<T> {
    /// The value in `model`, when it is known here. A bound value of the wrong type is an
    /// error: the renderer would refuse it.
    pub(crate) fn get(&self, model: &DataModel) -> Result<Option<Cow<'_, T>>, String> {
        self.resolve(model).map(Resolved::known)
    }

    fn resolve(&self, model: &DataModel) -> Result<Resolved<'_, T>, String> {
        match self {
            Self::Literal(value) => Ok(Resolved::Literal(value)),
            Self::Call(_) => Ok(Resolved::Unknown),
            Self::Path(binding) => match model.lookup(&binding.path)? {
                None => Ok(Resolved::Unknown),
                Some(found) => found.read::<T>().map(Resolved::Bound).map_err(|_| {
                    format!(
                        "the value at {:?} is not what its field takes",
                        binding.path
                    )
                }),
            },
        }
    }
}

/// `{"@call": NAME, "args": {...}, "catalogId"?: ID}`: a pure function of the catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FunctionCall {
    #[serde(rename = "catalogId", default, skip_serializing_if = "Option::is_none")]
    pub(crate) catalog_id: Option<String>,
    #[serde(flatten)]
    pub(crate) function: Function,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "@call")]
pub(crate) enum Function {
    #[serde(rename = "required")]
    Required { args: ValueArg },
    #[serde(rename = "regex")]
    Regex { args: RegexArgs },
    #[serde(rename = "length")]
    Length { args: LengthArgs },
    #[serde(rename = "numeric")]
    Numeric { args: NumericArgs },
    #[serde(rename = "email")]
    Email { args: TextArg },
    #[serde(rename = "formatString")]
    FormatString { args: TextArg },
    #[serde(rename = "formatNumber")]
    FormatNumber { args: FormatNumberArgs },
    #[serde(rename = "formatCurrency")]
    FormatCurrency { args: FormatCurrencyArgs },
    #[serde(rename = "formatDate")]
    FormatDate { args: FormatDateArgs },
    #[serde(rename = "pluralize")]
    Pluralize { args: PluralizeArgs },
    #[serde(rename = "and")]
    And { args: BooleansArg },
    #[serde(rename = "or")]
    Or { args: BooleansArg },
    #[serde(rename = "not")]
    Not { args: BooleanArg },
    /// The index of the current item of a template.
    #[serde(rename = "@index")]
    Index {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        args: Option<IndexArgs>,
    },
}

/// The one argument of a function that takes any value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ValueArg {
    pub(crate) value: Dynamic<DataValue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct TextArg {
    pub(crate) value: Dynamic<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct BooleanArg {
    pub(crate) value: Dynamic<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct BooleansArg {
    pub(crate) values: Vec<Dynamic<bool>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct RegexArgs {
    pub(crate) value: Dynamic<String>,
    pub(crate) pattern: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct LengthArgs {
    pub(crate) value: Dynamic<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) min: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) max: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct NumericArgs {
    pub(crate) value: Dynamic<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) min: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) max: Option<Number>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FormatNumberArgs {
    pub(crate) value: Dynamic<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) decimals: Option<Dynamic<Number>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) grouping: Option<Dynamic<bool>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FormatCurrencyArgs {
    pub(crate) value: Dynamic<Number>,
    pub(crate) currency: Dynamic<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) decimals: Option<Dynamic<Number>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) grouping: Option<Dynamic<bool>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FormatDateArgs {
    pub(crate) value: Dynamic<DataValue>,
    pub(crate) format: Dynamic<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PluralizeArgs {
    pub(crate) value: Dynamic<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) zero: Option<Dynamic<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) one: Option<Dynamic<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) two: Option<Dynamic<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) few: Option<Dynamic<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) many: Option<Dynamic<String>>,
    pub(crate) other: Dynamic<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct IndexArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) offset: Option<Dynamic<Number>>,
}

/// The data model of a surface: a JSON object, changed by `updateDataModel` as the renderer
/// changes its own. An update never goes into a list or makes one, and never makes the root
/// anything but an object; the renderer follows list indexes by its own rules, so a view that
/// needs them is refused here instead of read two ways.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DataModel(DataValue);

/// Keys no pointer may name.
const FORBIDDEN_KEYS: [&str; 3] = ["__proto__", "constructor", "prototype"];

impl DataModel {
    pub(crate) fn new(initial: Option<&DataObject>) -> Self {
        Self(DataValue::Object(initial.cloned().unwrap_or_default()))
    }

    /// Refuses a pointer the renderer would: a `~` not followed by `0` or `1`, or a key that
    /// pollutes a prototype.
    pub(crate) fn check_pointer(pointer: &str) -> Result<(), String> {
        Self::segments(pointer).map(|_| ())
    }

    /// The segments of `pointer`, unescaped. As the renderer reads one, empty segments are
    /// dropped and a `~` not followed by `0` or `1`, or a key that pollutes a prototype, is
    /// refused.
    fn segments(pointer: &str) -> Result<Vec<String>, String> {
        let bytes = pointer.as_bytes();
        for (at, byte) in bytes.iter().enumerate() {
            if *byte == b'~' && !matches!(bytes.get(at + 1), Some(b'0' | b'1')) {
                return Err(format!("Invalid path syntax: '{pointer}'"));
            }
        }
        let segments: Vec<String> = pointer
            .split('/')
            .filter(|segment| !segment.is_empty())
            .map(|segment| segment.replace("~1", "/").replace("~0", "~"))
            .collect();
        if let Some(key) = segments
            .iter()
            .find(|segment| FORBIDDEN_KEYS.contains(&segment.as_str()))
        {
            return Err(format!(
                "Forbidden path segment '{key}' in path '{pointer}'"
            ));
        }
        Ok(segments)
    }

    /// What `pointer` names, when it names something here. A path without its leading `/`
    /// is relative to a template's item, which is not known here.
    pub(crate) fn lookup(&self, pointer: &str) -> Result<Option<&DataValue>, String> {
        let segments = Self::segments(pointer)?;
        if !pointer.is_empty() && !pointer.starts_with('/') {
            return Ok(None);
        }
        Ok(self.at(&segments))
    }

    /// What `segments` name from the root.
    fn at(&self, segments: &[String]) -> Option<&DataValue> {
        let mut at = &self.0;
        for segment in segments {
            at = match at {
                DataValue::Object(map) => map.member(segment)?,
                DataValue::List(list) => list.get(index(segment)?)?,
                _ => return None,
            };
        }
        Some(at)
    }

    /// Applies `updateDataModel`.
    pub(crate) fn apply(&mut self, update: &UpdateDataModel) -> Result<(), String> {
        let path = update.path.as_deref().unwrap_or("/");
        let segments = Self::segments(path)?;
        if segments.is_empty() {
            return match &update.value {
                DataValue::Object(_) => {
                    self.0 = update.value.clone();
                    Ok(())
                }
                _ => Err("the root of the data model is an object".to_owned()),
            };
        }
        if update.value.is_null() && self.at(&segments).is_none() {
            return Ok(());
        }
        // Worked on a copy, so an update that is refused changes nothing.
        let mut next = self.0.clone();
        let mut at = &mut next;
        let (last, parents) = segments.split_last().expect("segments are not empty");
        for (position, segment) in parents.iter().enumerate() {
            let DataValue::Object(map) = at else {
                return Err(in_a_list_or_primitive(at, path));
            };
            let next = &segments[position + 1];
            let slot = map.slot(segment);
            if slot.is_null() {
                if index(next).is_some() {
                    return Err(format!(
                        "an update at {path:?} would make a list; send the list as one value"
                    ));
                }
                *slot = DataValue::Object(DataObject::default());
            }
            at = slot;
        }
        let DataValue::Object(map) = at else {
            return Err(in_a_list_or_primitive(at, path));
        };
        if update.value.is_null() {
            map.remove(last);
        } else {
            map.insert(last.clone(), update.value.clone());
        }
        self.0 = next;
        Ok(())
    }
}

fn in_a_list_or_primitive(at: &DataValue, path: &str) -> String {
    if matches!(at, DataValue::List(_)) {
        format!("an update at {path:?} would go inside a list; send the list as one value")
    } else {
        format!("an update at {path:?} would go inside a value that is not an object")
    }
}

/// The position a list segment names (`0` or digits without a leading zero).
fn index(segment: &str) -> Option<usize> {
    let digits = !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit());
    if digits && (segment == "0" || !segment.starts_with('0')) {
        segment.parse().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn data_of(json: Value) -> DataValue {
        DataValue::of(&json).unwrap()
    }

    fn update(path: Option<&str>, value: Value) -> UpdateDataModel {
        UpdateDataModel {
            surface_id: "s".to_owned(),
            path: path.map(str::to_owned),
            value: data_of(value),
        }
    }

    fn model(initial: Value) -> DataModel {
        DataModel::new(data_of(initial).object())
    }

    #[test]
    fn an_update_sets_and_deletes_by_pointer_as_the_renderer_does() {
        let mut data = model(json!({"a": {"b": 1}}));
        data.apply(&update(Some("/a/c"), json!("x"))).unwrap();
        data.apply(&update(Some("/n/m"), json!(2))).unwrap();
        data.apply(&update(Some("/a/b"), Value::Null)).unwrap();
        data.apply(&update(Some("/missing/deep"), Value::Null))
            .unwrap();
        assert_eq!(data.0, data_of(json!({"a": {"c": "x"}, "n": {"m": 2}})));
        data.apply(&update(Some("/k~1l~0m"), json!(true))).unwrap();
        assert_eq!(
            data.lookup("/k~1l~0m").unwrap(),
            Some(&data_of(json!(true)))
        );
        data.apply(&update(None, json!({"fresh": 1}))).unwrap();
        assert_eq!(data.0, data_of(json!({"fresh": 1})));
    }

    #[test]
    fn an_update_never_goes_inside_a_list_or_makes_one() {
        let mut data = model(json!({"rows": ["a"], "name": "x"}));
        for (path, value) in [
            ("/rows/0", json!("b")),
            ("/rows/1", json!("b")),
            ("/rows/x", json!("b")),
            ("/fresh/0", json!("b")),
            ("/name/part", json!("b")),
        ] {
            let refused = data.apply(&update(Some(path), value)).unwrap_err();
            assert!(
                refused.contains("list") || refused.contains("not an object"),
                "{path}: {refused}"
            );
        }
        assert_eq!(
            data.0,
            data_of(json!({"rows": ["a"], "name": "x"})),
            "nothing changed"
        );
    }

    #[test]
    fn the_root_is_an_object_and_paths_are_the_renderers() {
        let mut data = model(json!({}));
        for value in [json!("text"), json!(1), Value::Null, json!(["a"])] {
            let refused = data.apply(&update(Some("/"), value)).unwrap_err();
            assert!(
                refused.contains("the root of the data model is an object"),
                "{refused}"
            );
        }
        for path in ["/a~2b", "/a~", "/__proto__/x", "/a/constructor"] {
            assert!(data.apply(&update(Some(path), json!(1))).is_err(), "{path}");
            assert!(data.lookup(path).is_err(), "{path}");
        }
        assert_eq!(data.lookup("relative/path").unwrap(), None);
        assert_eq!(data.lookup("/").unwrap(), Some(&data_of(json!({}))));
    }
}
