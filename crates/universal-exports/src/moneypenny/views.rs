//! Views Moneypenny shows: A2UI v1.0 payloads validated against AI6's strict catalog
//! (`dev.coqui.ai6/views/1.0`) and rendered natively in Outer Office.
//!
//! She builds a view with the `show` tool (`{"messages": [...]}`) and may inspect the catalog
//! on demand via `ui_catalog`. The gateway validates every message with Draft 2020-12 JSON
//! Schema (in-memory retrieval only; external URIs are refused), A2UI v1.0 graph/parent/child
//! and identifier rules, `ViewLimits`, SVG allow-listing ([`svg::sanitize`]), app-only routes
//! ([`Route::parse_uri`]), `propose_*` tool checks and `guatiao_intake` form checks. Nothing in
//! a view runs scripts or fetches from outside the app; all catalog functions are pure and
//! `rendererOnly`.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::sync::LazyLock;

use coqui_acp_api::mcp::{ToolCall, ToolInfo};
use guatiao::schema::{KindBuilder, SchemaDoc};
use guatiao::value::types::Value as Held;
use guatiao::{Alloc, FromValue, Kinds, MapError, Schema};
use serde::{Deserialize, Serialize};
use serde_json::Number;

use self::model::{
    CardKind, Chart, ChartKind, Children, Component, DataModel, Dynamic, Form, Function, Graph,
    GraphEdge, GraphLayout, KeyValue, Kind, Message, MessageBody, Scalar, ScheduleRow,
    ScheduleTime,
};
pub(crate) use self::model::{DataObject, DataValue};
use ai6::directorates::section_00::assistant::valid_identity_within;

use super::checks::short_within;
use super::routes::{self, Field, Page, Route};
use super::{actions, mcp, svg};

mod live;
mod model;

pub(crate) use self::live::FEEDS;

/// The A2UI catalog identifier this gateway serves and accepts.
pub(crate) const CATALOG_ID: &str = "dev.coqui.ai6/views/1.0";

/// The A2UI protocol version this gateway speaks.
pub(crate) const PROTOCOL_VERSION: &str = "1.0";

/// The MCP read tool returning AI6's A2UI v1.0 catalog document.
pub(crate) const CATALOG_TOOL: &str = "ui_catalog";

const AGENT_TO_RENDERER_SCHEMA: &str = include_str!("a2ui/agent_to_renderer.json");
const COMMON_TYPES_SCHEMA: &str = include_str!("a2ui/common_types.json");
const AI6_CATALOG_JSON: &str = include_str!("a2ui/ai6_views_catalog.json");

#[cfg(test)]
const CATALOG_DEFINITION_SCHEMA: &str = include_str!("a2ui/catalog_definition.json");

/// The bounds a view is held to; each is at least 1. The app is sent them with a
/// conversation and checks views against the same values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewLimits {
    /// Content blocks in one view (default 24).
    pub blocks: usize,
    /// Bytes of one view as JSON (default 64 KiB).
    pub view_bytes: usize,
    /// Bytes of a text block's Markdown (default 8 KiB).
    pub text_bytes: usize,
    /// Bytes of a title, label, cell or other short text (default 512).
    pub short_bytes: usize,
    /// Columns of a table (default 12).
    pub columns: usize,
    /// Rows of a table (default 200).
    pub rows: usize,
    /// Items of a key-value list or a timeline (default 100).
    pub items: usize,
    /// Series of a chart (default 8).
    pub series: usize,
    /// Points of one series (default 200).
    pub points: usize,
    /// Slices of a pie (default 12).
    pub pie_slices: usize,
    /// Bytes of each side of a diff (default 16 KiB).
    pub diff_bytes: usize,
    /// Fields of a form or a card (default 20).
    pub fields: usize,
    /// Rows of a schedule (default 50).
    pub schedule_rows: usize,
    /// Nodes of a graph (default 60).
    pub graph_nodes: usize,
    /// Edges of a graph (default 120).
    pub graph_edges: usize,
    /// Bytes of an SVG drawing (default 32 KiB).
    pub svg_bytes: usize,
    /// Elements of an SVG drawing (default 2,000).
    pub svg_elements: usize,
    /// How deep an SVG drawing nests its elements (default 16).
    pub svg_depth: usize,
    /// Bytes of the label of a page she offers with `navigate` (default 120).
    pub navigate_label_bytes: usize,
    /// Bytes of an `id` in an SVG drawing (default 64).
    pub svg_id_bytes: usize,
    /// Components a view defines across its messages (default 256).
    pub components: usize,
    /// Messages in one view (default 32).
    pub messages: usize,
    /// How deep components nest from the root; the root is at depth 0 (default 16).
    pub depth: usize,
    /// Layout components (Column and Row) in one view (default 48).
    pub layouts: usize,
    /// Bytes of an identifier: a graph node's, a form's field name, an entity ID (default 256).
    pub identifier_bytes: usize,
}

impl Default for ViewLimits {
    /// The defaults the `assistant` record's `views` table declares.
    fn default() -> Self {
        let declared = ai6::AssistantViewLimits::defaults();
        let bound = |value: Option<u64>| {
            value
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(usize::MAX)
        };
        Self {
            blocks: bound(declared.blocks),
            view_bytes: bound(declared.view_bytes),
            text_bytes: bound(declared.text_bytes),
            short_bytes: bound(declared.short_bytes),
            columns: bound(declared.columns),
            rows: bound(declared.rows),
            items: bound(declared.items),
            series: bound(declared.series),
            points: bound(declared.points),
            pie_slices: bound(declared.pie_slices),
            diff_bytes: bound(declared.diff_bytes),
            fields: bound(declared.fields),
            schedule_rows: bound(declared.schedule_rows),
            graph_nodes: bound(declared.graph_nodes),
            graph_edges: bound(declared.graph_edges),
            svg_bytes: bound(declared.svg_bytes),
            svg_elements: bound(declared.svg_elements),
            svg_depth: bound(declared.svg_depth),
            navigate_label_bytes: bound(declared.navigate_label_bytes),
            svg_id_bytes: bound(declared.svg_id_bytes),
            components: bound(declared.components),
            messages: bound(declared.messages),
            depth: bound(declared.depth),
            layouts: bound(declared.layouts),
            identifier_bytes: bound(declared.identifier_bytes),
        }
    }
}

impl ViewLimits {
    /// These limits with every zero raised to 1.
    #[must_use]
    pub(crate) fn at_least_one(mut self) -> Self {
        for limit in [
            &mut self.blocks,
            &mut self.view_bytes,
            &mut self.text_bytes,
            &mut self.short_bytes,
            &mut self.columns,
            &mut self.rows,
            &mut self.items,
            &mut self.series,
            &mut self.points,
            &mut self.pie_slices,
            &mut self.diff_bytes,
            &mut self.fields,
            &mut self.schedule_rows,
            &mut self.graph_nodes,
            &mut self.graph_edges,
            &mut self.svg_bytes,
            &mut self.svg_elements,
            &mut self.svg_depth,
            &mut self.navigate_label_bytes,
            &mut self.svg_id_bytes,
            &mut self.components,
            &mut self.messages,
            &mut self.depth,
            &mut self.layouts,
            &mut self.identifier_bytes,
        ] {
            *limit = (*limit).max(1);
        }
        self
    }

    fn short(&self, what: &str, text: &str) -> Result<(), String> {
        short_within(what, text, self.short_bytes)
    }

    /// An identifier by the rule AI6 records identities by, held to `identifier_bytes`.
    fn identifier(&self, what: &str, text: &str) -> Result<(), String> {
        if valid_identity_within(text, self.identifier_bytes) {
            Ok(())
        } else {
            Err(format!("{what} is not an identifier"))
        }
    }

    fn scalar(&self, what: &str, value: &Scalar) -> Result<(), String> {
        match value {
            Scalar::Null | Scalar::Bool(_) => Ok(()),
            Scalar::Number(number) if number.as_f64().is_some_and(f64::is_finite) => Ok(()),
            Scalar::Text(text) => self.short(what, text),
            Scalar::Number(_) => Err(format!("{what} must be a finite number")),
        }
    }
}

pub(crate) use model::View;

impl View {
    /// The surface root's title, when it is text known here.
    pub(crate) fn title(&self) -> Option<String> {
        let mut data_model = DataModel::new(None);
        let mut title: Option<&Dynamic<String>> = None;
        for message in &self.messages {
            match &message.body {
                MessageBody::CreateSurface(create) => {
                    data_model = DataModel::new(create.data_model.as_ref());
                }
                MessageBody::UpdateDataModel(update) => {
                    let _ = data_model.apply(update);
                }
                MessageBody::UpdateComponents(_) => {}
            }
            for comp in defined_by(message) {
                if comp.id == "root"
                    && let Kind::Ai6View(root) = &comp.kind
                {
                    title = root.title.as_ref();
                }
            }
        }
        title?.get(&data_model).ok().flatten().map(Cow::into_owned)
    }
}

/// A JSON Schema document the gateway embeds: AI6's catalog, the A2UI message schema, the
/// common types. It is held as the document it is, named by its `$id`, until guatiao's owned
/// schema type (`SchemaDoc`, newer than the pinned revision) can carry it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SchemaDocument {
    #[serde(rename = "$id")]
    id: String,
    #[serde(flatten)]
    members: DataObject,
}

impl SchemaDocument {
    fn read(name: &str, text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|err| format!("{name}: {err}"))
    }
}

/// AI6's catalog (`dev.coqui.ai6/views/1.0`): the components and pure functions it allows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Catalog(SchemaDocument);

impl Catalog {
    /// The names of the components the catalog declares.
    fn component_names(&self) -> Vec<&str> {
        self.0
            .members
            .member("components")
            .and_then(DataValue::object)
            .map(|components| components.keys().map(String::as_str).collect())
            .unwrap_or_default()
    }
}

/// AI6's catalog document.
pub(crate) fn catalog() -> &'static Catalog {
    static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
        Catalog(
            SchemaDocument::read("ai6_views_catalog.json", AI6_CATALOG_JSON)
                .expect("ai6_views_catalog.json is a schema document"),
        )
    });
    &CATALOG
}

/// What the `ui_catalog` tool says it reads: the components are those the catalog declares.
pub(crate) fn catalog_description() -> String {
    format!(
        "Read AI6's A2UI v1.0 view catalog document ({CATALOG_ID}): all allowed components \
         ({}), their strict JSON schemas, and the pure rendererOnly helper functions.",
        catalog().component_names().join(", ")
    )
}

/// MCP `tools/call` output for `ui_catalog`.
pub(crate) fn catalog_outcome() -> super::tools::Outcome {
    super::tools::Outcome {
        text: AI6_CATALOG_JSON.to_owned(),
        is_error: false,
    }
}

// typed-boundary: free-form the JSON document the jsonschema crate's validator and retriever take
type SchemaJson = serde_json::Value;

/// In-memory Draft 2020-12 URI retriever that serves only the schemas embedded here, each at
/// the `$id` it declares, refusing every other URI with no network I/O. The A2UI message schema
/// names the catalog as the `catalog.json` beside itself; AI6's catalog is served there too.
struct CatalogRetriever {
    documents: Vec<(String, SchemaDocument)>,
}

impl CatalogRetriever {
    fn embedded() -> Result<Self, String> {
        let message = SchemaDocument::read("agent_to_renderer.json", AGENT_TO_RENDERER_SCHEMA)?;
        let common = SchemaDocument::read("common_types.json", COMMON_TYPES_SCHEMA)?;
        let catalog = SchemaDocument::read("ai6_views_catalog.json", AI6_CATALOG_JSON)?;
        let beside_message = message
            .id
            .rsplit_once('/')
            .map(|(directory, _)| format!("{directory}/catalog.json"))
            .ok_or_else(|| format!("{} is not a URI with a path", message.id))?;
        Ok(Self {
            documents: vec![
                (common.id.clone(), common),
                (catalog.id.clone(), catalog.clone()),
                (beside_message, catalog),
            ],
        })
    }
}

impl jsonschema::Retrieve for CatalogRetriever {
    fn retrieve(
        &self,
        uri: &jsonschema::Uri<String>,
    ) -> Result<SchemaJson, Box<dyn Error + Send + Sync>> {
        let (_, document) = self
            .documents
            .iter()
            .find(|(id, _)| id == uri.as_str())
            .ok_or_else(|| format!("external URI retrieval is refused: {uri}"))?;
        Ok(serde_json::to_value(document)?)
    }
}

static MESSAGE_VALIDATOR: LazyLock<Result<jsonschema::Validator, String>> = LazyLock::new(|| {
    let schema = SchemaDocument::read("agent_to_renderer.json", AGENT_TO_RENDERER_SCHEMA)?;
    let retriever = CatalogRetriever::embedded()?;
    let schema =
        serde_json::to_value(&schema).map_err(|err| format!("agent_to_renderer.json: {err}"))?;
    jsonschema::draft202012::options()
        .with_retriever(retriever)
        .build(&schema)
        .map_err(|err| format!("compiling A2UI message schema: {err}"))
});

static UAX31_ID: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^[\p{XID_Start}_]\p{XID_Continue}*$").expect("valid UAX #31 regex")
});

fn is_uax31_identifier(text: &str) -> bool {
    !text.is_empty() && UAX31_ID.is_match(text)
}

fn has_bidi_control(text: &str) -> bool {
    text.chars()
        .any(|c| ('\u{202A}'..='\u{202E}').contains(&c) || ('\u{2066}'..='\u{2069}').contains(&c))
}

/// How deep JSON may nest inside a message: the renderer's core refuses a message nested deeper.
const JSON_NESTING: usize = 50;

/// Reads every object, key and string of `message` once, without recursion: JSON no deeper than
/// the renderer reads, no hidden bidirectional control character, no catalog but AI6's, and
/// every data path of a syntax the renderer reads.
fn scan(what: &str, message: &DataValue) -> Result<(), String> {
    let mut pending = vec![(message, 0_usize)];
    while let Some((value, depth)) = pending.pop() {
        if depth > JSON_NESTING {
            return Err(format!("{what} nests JSON more than {JSON_NESTING} deep"));
        }
        match value {
            DataValue::Text(text) => {
                if has_bidi_control(text) {
                    return Err(format!(
                        "{what} contains forbidden bidirectional control characters"
                    ));
                }
            }
            DataValue::List(items) => {
                pending.extend(items.iter().map(|item| (item, depth + 1)));
            }
            DataValue::Object(map) => {
                if let Some(DataValue::Text(path)) = map.member("@path") {
                    DataModel::check_pointer(path)?;
                }
                if matches!(map.member("componentId"), Some(DataValue::Text(_)))
                    && let Some(DataValue::Text(path)) = map.member("path")
                {
                    DataModel::check_pointer(path)?;
                }
                for (key, value) in map.iter() {
                    if has_bidi_control(key) {
                        return Err(format!(
                            "{what} key contains forbidden bidirectional control characters"
                        ));
                    }
                    if matches!(key.as_str(), "catalogId" | "@catalogId")
                        && let Some(catalog) = value.text()
                        && catalog != CATALOG_ID
                    {
                        return Err(format!("{key} must be {CATALOG_ID:?}, not {catalog:?}"));
                    }
                    pending.push((value, depth + 1));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Where a component is defined: the message, and its place in that message's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Loc {
    message: usize,
    index: usize,
}

/// The components a message defines.
fn defined_by(message: &Message) -> &[Component] {
    match &message.body {
        MessageBody::CreateSurface(create) => create.components.as_deref().unwrap_or_default(),
        MessageBody::UpdateComponents(update) => &update.components,
        MessageBody::UpdateDataModel(_) => &[],
    }
}

fn component_mut(messages: &mut [Message], at: Loc) -> &mut Component {
    let list: &mut [Component] = match &mut messages[at.message].body {
        MessageBody::CreateSurface(create) => create.components.as_deref_mut().unwrap_or_default(),
        MessageBody::UpdateComponents(update) => &mut update.components,
        MessageBody::UpdateDataModel(_) => &mut [],
    };
    &mut list[at.index]
}

/// How many components `message` defines, read from the JSON before it is typed.
fn components_defined(message: &DataValue) -> usize {
    ["createSurface", "updateComponents"]
        .iter()
        .filter_map(|key| {
            message
                .object()?
                .member(key)?
                .object()?
                .member("components")?
                .list()
        })
        .map(<[DataValue]>::len)
        .sum()
}

/// Arguments for `show`, and a live report's surface. The messages follow the A2UI protocol and
/// are decoded into `Message`s after size checks and catalog validation.
#[derive(FromValue, Schema, Serialize)]
#[map(deny_unknown_fields)]
pub(crate) struct ShowArgs {
    messages: Vec<IncomingMessage>,
}

/// An A2UI message before validation against the versioned catalog.
#[derive(Serialize)]
#[serde(transparent)]
struct IncomingMessage(DataValue);

impl FromValue for IncomingMessage {
    const KINDS: Kinds = Kinds::ANY;

    fn from_value(value: &Held) -> Result<Self, MapError> {
        DataValue::of(&guatiao_serde::Serializable::new(
            value,
            guatiao_serde::Presentation::default(),
        ))
        .map(Self)
        .map_err(|why| MapError::bad_value(why.to_string()))
    }
}

impl Schema for IncomingMessage {
    fn kind(alloc: Alloc) -> KindBuilder {
        KindBuilder::map_in(alloc, Vec::new())
    }
}

pub(super) fn from_call(
    call: &ToolCall,
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<View, String> {
    from_surface(&mcp::arguments::<ShowArgs>(call)?, limits, route)
}

/// The view `input` holds, checked against the catalog and `limits`.
pub(super) fn from_surface(
    input: &ShowArgs,
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<View, String> {
    let size = serde_json::to_vec(input).map_or(usize::MAX, |bytes| bytes.len());
    parse(
        input.messages.iter().map(|message| &message.0),
        size,
        limits,
        route,
    )
}

/// The view `input` holds as the surface of a live report reading `feeds`: a view as `show`
/// takes, whose bindings read only those feeds and all of them.
pub(super) fn from_live_surface(
    input: &ShowArgs,
    feeds: &[&str],
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<View, String> {
    let view = from_surface(input, limits, route)?;
    live::check(&view, feeds)?;
    Ok(view)
}

/// Validates the messages against the catalog and normalizes their final component definitions.
fn parse<'a>(
    raw_messages: impl ExactSizeIterator<Item = &'a DataValue> + Clone,
    size: usize,
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<View, String> {
    let limits = limits.at_least_one();
    if size > limits.view_bytes {
        return Err(format!("a view is at most {} bytes", limits.view_bytes));
    }
    if raw_messages.len() == 0 {
        return Err("messages must contain at least one A2UI message".to_owned());
    }
    if raw_messages.len() > limits.messages {
        return Err(format!("a view has at most {} messages", limits.messages));
    }
    let defined: usize = raw_messages.clone().map(components_defined).sum();
    if defined > limits.components {
        return Err(format!(
            "a view defines at most {} components",
            limits.components
        ));
    }

    let validator = MESSAGE_VALIDATOR
        .as_ref()
        .map_err(|err| format!("internal validator error: {err}"))?;

    let mut messages: Vec<Message> = Vec::with_capacity(raw_messages.len());
    let mut surface_id: Option<&str> = None;
    let mut data_model = DataModel::new(None);

    for (index, msg) in raw_messages.enumerate() {
        let obj = msg
            .object()
            .ok_or_else(|| format!("message {index}: must be an object"))?;
        match obj.member("version").and_then(DataValue::text) {
            Some(PROTOCOL_VERSION) => {}
            Some(other) => {
                return Err(format!(
                    "message {index}: version must be {PROTOCOL_VERSION:?} (A2UI v1.0), not {other:?}"
                ));
            }
            None => {
                return Err(format!(
                    "message {index}: missing required A2UI version {PROTOCOL_VERSION:?}"
                ));
            }
        }
        if let Some(cs) = obj.member("createSurface").and_then(DataValue::object)
            && cs.contains("theme")
        {
            return Err(format!(
                "message {index}: createSurface.theme is a v0.9 field and not allowed in A2UI v1.0"
            ));
        }
        if obj.contains("callRendererFunction")
            || obj.contains("deleteSurface")
            || obj.contains("agentFunctionResponse")
        {
            return Err(format!(
                "message {index}: show accepts createSurface, updateComponents and updateDataModel only"
            ));
        }
        let json = serde_json::to_value(msg).map_err(|err| format!("message {index}: {err}"))?;
        if let Some(error) = validator.iter_errors(&json).next() {
            let path = error.instance_path().to_string();
            return Err(if path.is_empty() {
                format!("message {index}: does not match A2UI schema: {error}")
            } else {
                format!("message {index} at {path}: does not match A2UI schema: {error}")
            });
        }
        scan(&format!("message {index}"), msg)?;
        let message = Message::deserialize(msg).map_err(|err| format!("message {index}: {err}"))?;

        match &message.body {
            MessageBody::CreateSurface(create) => {
                if surface_id.is_some() {
                    return Err(format!(
                        "message {index}: only one createSurface message is allowed per view"
                    ));
                }
                if create.surface_id.is_empty() {
                    return Err(format!("message {index}: surfaceId must not be empty"));
                }
                if create.catalog_id != CATALOG_ID {
                    return Err(format!(
                        "message {index}: catalogId must be {CATALOG_ID:?}, not {:?}",
                        create.catalog_id
                    ));
                }
                surface_id = obj
                    .member("createSurface")
                    .and_then(DataValue::object)
                    .and_then(|create| create.member("surfaceId"))
                    .and_then(DataValue::text);
                data_model = DataModel::new(create.data_model.as_ref());
            }
            MessageBody::UpdateComponents(update) => {
                same_surface(index, surface_id, &update.surface_id)?;
            }
            MessageBody::UpdateDataModel(update) => {
                same_surface(index, surface_id, &update.surface_id)?;
                data_model
                    .apply(update)
                    .map_err(|reason| format!("message {index}: {reason}"))?;
            }
        }
        messages.push(message);
    }

    if surface_id.is_none() {
        return Err("messages must start with createSurface".to_owned());
    }

    // The final definition of each component, by id. Ids are UAX #31 identifiers and appear
    // once in a message.
    let mut finals: HashMap<&str, Loc> = HashMap::new();
    let mut first_seen: Vec<&str> = Vec::new();
    for (message, parsed) in messages.iter().enumerate() {
        let mut in_message = HashSet::new();
        for (index, comp) in defined_by(parsed).iter().enumerate() {
            let id = comp.id.as_str();
            if !is_uax31_identifier(id) {
                return Err(format!(
                    "component id {id:?} must be a valid UAX #31 identifier"
                ));
            }
            if !in_message.insert(id) {
                return Err(format!(
                    "duplicate component id {id:?} in message {message}"
                ));
            }
            if finals.insert(id, Loc { message, index }).is_none() {
                first_seen.push(id);
            }
        }
    }

    if !finals.contains_key("root") {
        return Err("a view must define a \"root\" component".to_owned());
    }
    let comps: HashMap<&str, &Component> = finals
        .iter()
        .map(|(&id, &at)| (id, &defined_by(&messages[at.message])[at.index]))
        .collect();
    let root = comps["root"];
    if !matches!(root.kind, Kind::Ai6View(_)) {
        return Err(format!(
            "root component must be \"Ai6View\", not {:?}",
            root.kind.name()
        ));
    }

    let Walk {
        order: reachable_ids,
        content_blocks,
        layouts,
        forms,
    } = walk_graph("root", &comps, &data_model, limits.depth)?;

    // What is not reachable from the root is never shown, so it is never checked either.
    let reachable: HashSet<&str> = reachable_ids.iter().copied().collect();
    if let Some(orphan) = first_seen.iter().find(|id| !reachable.contains(*id)) {
        return Err(format!("component {orphan:?} is not reachable from root"));
    }

    if content_blocks == 0 || content_blocks > limits.blocks {
        return Err(format!("a view has 1 to {} blocks", limits.blocks));
    }
    if forms > 1 {
        return Err("a view has at most one form".to_owned());
    }
    if layouts > limits.layouts {
        return Err(format!(
            "a view has at most {} layout components",
            limits.layouts
        ));
    }

    // Each reachable component's own rules and limits, canonicalizing SVG in place.
    let to_check: Vec<(String, Loc)> = reachable_ids
        .iter()
        .map(|id| ((*id).to_owned(), finals[id]))
        .collect();
    let finals: HashMap<String, Loc> = finals
        .into_iter()
        .map(|(id, at)| (id.to_owned(), at))
        .collect();
    drop(comps);
    for (id, at) in &to_check {
        validate_component(
            &mut component_mut(&mut messages, *at).kind,
            &data_model,
            &limits,
            route,
        )
        .map_err(|reason| format!("component {id:?}: {reason}"))?;
    }

    keep_final_definitions(&mut messages, &finals);
    let view = View { messages };

    // Canonical SVG may differ in size from what she sent.
    let size = serde_json::to_vec(&view).map_or(usize::MAX, |bytes| bytes.len());
    if size > limits.view_bytes {
        return Err(format!("a view is at most {} bytes", limits.view_bytes));
    }
    Ok(view)
}

/// An update names the surface the view created.
fn same_surface(index: usize, created: Option<&str>, named: &str) -> Result<(), String> {
    if created == Some(named) {
        Ok(())
    } else {
        Err(format!(
            "message {index}: surfaceId {named:?} must match a prior createSurface"
        ))
    }
}

/// Drops every definition a later message replaced, and the messages and lists that leaves
/// empty, so the view holds exactly the components the app shows: those `finals` names.
fn keep_final_definitions(messages: &mut Vec<Message>, finals: &HashMap<String, Loc>) {
    for (message, parsed) in messages.iter_mut().enumerate() {
        let list = match &mut parsed.body {
            MessageBody::CreateSurface(create) => match create.components.as_mut() {
                Some(list) => list,
                None => continue,
            },
            MessageBody::UpdateComponents(update) => &mut update.components,
            MessageBody::UpdateDataModel(_) => continue,
        };
        let mut index = 0;
        list.retain(|comp| {
            let keep = finals.get(&comp.id) == Some(&Loc { message, index });
            index += 1;
            keep
        });
        if let MessageBody::CreateSurface(create) = &mut parsed.body
            && create.components.as_ref().is_some_and(Vec::is_empty)
        {
            create.components = None;
        }
    }
    // A components update with no components is not a message.
    messages.retain(|parsed| match &parsed.body {
        MessageBody::UpdateComponents(update) => !update.components.is_empty(),
        _ => true,
    });
}

/// What the walk from the root found.
struct Walk<'a> {
    /// Every reachable component, in the order the walk first reached it.
    order: Vec<&'a str>,
    content_blocks: usize,
    layouts: usize,
    forms: usize,
}

/// One component the walk is inside of, and the children it has yet to visit.
struct Frame<'a> {
    id: &'a str,
    children: Vec<&'a str>,
    next: usize,
}

/// Walks the component graph from `root` without recursion, so a long chain cannot overflow the
/// stack, and refuses a chain deeper than `max_depth` (the root is at depth 0) and a component
/// two parents share.
fn walk_graph<'a>(
    root: &'a str,
    comps: &HashMap<&'a str, &'a Component>,
    data_model: &DataModel,
    max_depth: usize,
) -> Result<Walk<'a>, String> {
    let mut walk = Walk {
        order: Vec::new(),
        content_blocks: 0,
        layouts: 0,
        forms: 0,
    };
    let mut visited: HashSet<&str> = HashSet::new();
    let mut on_path: HashSet<&str> = HashSet::new();
    let mut frames: Vec<Frame<'a>> = Vec::new();
    visited.insert(root);
    on_path.insert(root);
    frames.push(enter(root, comps, data_model, &mut walk)?);
    while let Some(frame) = frames.last_mut() {
        let Some(&child) = frame.children.get(frame.next) else {
            on_path.remove(frame.id);
            frames.pop();
            continue;
        };
        frame.next += 1;
        if on_path.contains(child) {
            return Err(format!("component graph contains a cycle at {child:?}"));
        }
        if !visited.insert(child) {
            return Err(format!("component {child:?} is used more than once"));
        }
        if frames.len() > max_depth {
            return Err(format!("components nest at most {max_depth} deep"));
        }
        on_path.insert(child);
        let entered = enter(child, comps, data_model, &mut walk)?;
        frames.push(entered);
    }
    Ok(walk)
}

/// Counts the component `id` and lists the components it names as children.
fn enter<'a>(
    id: &'a str,
    comps: &HashMap<&'a str, &'a Component>,
    data_model: &DataModel,
    walk: &mut Walk<'a>,
) -> Result<Frame<'a>, String> {
    walk.order.push(id);
    let comp = comps
        .get(id)
        .ok_or_else(|| format!("missing referenced component {id:?}"))?;
    if !comp.kind.is_container() {
        walk.content_blocks += 1;
    }
    if matches!(comp.kind, Kind::Column(_) | Kind::Row(_)) {
        walk.layouts += 1;
    }
    if matches!(comp.kind, Kind::Ai6Form(_)) {
        walk.forms += 1;
    }
    let mut children = Vec::new();
    match comp.kind.children() {
        Some(Children::List(ids)) => {
            for child in ids {
                let named: &'a Component = comps.get(child.as_str()).copied().ok_or_else(|| {
                    format!("component {id:?} references missing child {child:?}")
                })?;
                if matches!(named.kind, Kind::Ai6View(_)) {
                    return Err("Ai6View may only appear as root".to_owned());
                }
                children.push(named.id.as_str());
            }
        }
        Some(Children::Template(template)) => {
            let named: &'a Component = comps
                .get(template.component_id.as_str())
                .copied()
                .ok_or_else(|| {
                    format!(
                        "template in {id:?} references missing component {:?}",
                        template.component_id
                    )
                })?;
            if matches!(named.kind, Kind::Ai6View(_)) {
                return Err("Ai6View may only appear as root".to_owned());
            }
            let count = data_model
                .lookup(&template.path)?
                .and_then(DataValue::list)
                .map_or(0, <[DataValue]>::len);
            // The template defines one prototype component; count instances for the block limit.
            if count > 1 {
                walk.content_blocks += count - 1;
            }
            children.push(named.id.as_str());
        }
        None => {}
    }
    Ok(Frame {
        id,
        children,
        next: 0,
    })
}

/// Checks Markdown text, resolving static values or validating `formatString` template literals
/// so outside links cannot slip in.
fn check_dynamic_markdown(
    raw: &Dynamic<String>,
    data_model: &DataModel,
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<(), String> {
    if let Dynamic::Call(call) = raw {
        if let Function::FormatString { args } = &call.function {
            return check_dynamic_markdown(&args.value, data_model, limits, route);
        }
        return Ok(());
    }
    if let Some(markdown) = raw.get(data_model)? {
        if markdown.trim().is_empty() || markdown.len() > limits.text_bytes {
            return Err(format!("text is 1 to {} bytes", limits.text_bytes));
        }
        return links_stay_in_the_app(&markdown, route);
    }
    Ok(())
}

/// A short text, when it is known here.
fn check_short(
    raw: &Dynamic<String>,
    what: &str,
    data_model: &DataModel,
    limits: &ViewLimits,
) -> Result<(), String> {
    if let Some(text) = raw.get(data_model)? {
        limits.short(what, &text)?;
    }
    Ok(())
}

/// A short text that may be absent.
fn check_optional_short(
    raw: Option<&Dynamic<String>>,
    what: &str,
    data_model: &DataModel,
    limits: &ViewLimits,
) -> Result<(), String> {
    raw.map_or(Ok(()), |raw| check_short(raw, what, data_model, limits))
}

fn check_pairs_value(
    raw: &Dynamic<Vec<KeyValue>>,
    data_model: &DataModel,
    limits: &ViewLimits,
    min: usize,
    max: usize,
    what: &str,
) -> Result<(), String> {
    let Some(items) = raw.get(data_model)? else {
        return Ok(());
    };
    if items.len() < min || items.len() > max {
        return Err(format!("{what} has {min} to {max} items"));
    }
    for item in items.iter() {
        let key = item
            .key
            .get(data_model)?
            .ok_or_else(|| "a key must be text".to_owned())?;
        limits.short("a key", &key)?;
        if let Some(value) = item.value.get(data_model)? {
            limits.scalar("a value", &value)?;
        }
    }
    Ok(())
}

fn validate_component(
    kind: &mut Kind,
    data_model: &DataModel,
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<(), String> {
    match kind {
        Kind::Ai6View(view) => {
            check_optional_short(view.title.as_ref(), "title", data_model, limits)
        }
        Kind::Column(_) | Kind::Row(_) => Ok(()),
        Kind::Ai6Text(text) => check_dynamic_markdown(&text.markdown, data_model, limits, route),
        Kind::Ai6Table(table) => {
            let col_len = if let Some(columns) = table.columns.get(data_model)? {
                if columns.is_empty() || columns.len() > limits.columns {
                    return Err(format!("a table has 1 to {} columns", limits.columns));
                }
                for column in columns.iter() {
                    limits.short("a column", column)?;
                }
                Some(columns.len())
            } else {
                None
            };
            if let Some(rows) = table.rows.get(data_model)? {
                if rows.len() > limits.rows {
                    return Err(format!("a table has at most {} rows", limits.rows));
                }
                for cells in rows.iter() {
                    if let Some(expected) = col_len
                        && cells.len() != expected
                    {
                        return Err("every row has one cell per column".to_owned());
                    }
                    for cell in cells {
                        if let Some(value) = cell.get(data_model)? {
                            limits.scalar("a cell", &value)?;
                        }
                    }
                }
            }
            Ok(())
        }
        Kind::Ai6KeyValues(list) => check_pairs_value(
            &list.items,
            data_model,
            limits,
            1,
            limits.items,
            "a key-value list",
        ),
        Kind::Ai6Chart(chart) => {
            let stacked = match &chart.stacked {
                Some(stacked) => stacked.get(data_model)?.is_some_and(|stacked| *stacked),
                None => false,
            };
            for label in [&chart.title, &chart.x_label, &chart.y_label] {
                check_optional_short(label.as_ref(), "a chart label", data_model, limits)?;
            }
            chart_bounds(chart, stacked, data_model, limits)
        }
        Kind::Ai6Schedule(schedule) => {
            check_optional_short(schedule.title.as_ref(), "title", data_model, limits)?;
            schedule_bounds(&schedule.rows, data_model, limits, route)
        }
        Kind::Ai6Graph(graph) => {
            check_optional_short(graph.title.as_ref(), "title", data_model, limits)?;
            graph_bounds(graph, data_model, limits, route)
        }
        Kind::Ai6Svg(drawing) => {
            if let Some(title) = drawing.title.get(data_model)? {
                limits.short("title", &title)?;
                if title.trim().is_empty() {
                    return Err("an SVG has a title".to_owned());
                }
            }
            drawing.svg = svg::sanitize(&drawing.svg, limits)?;
            Ok(())
        }
        Kind::Ai6Card(card) => {
            limits.identifier("entityId", &card.entity_id)?;
            if let Some(operation) = &card.operation_id {
                limits.identifier("operation_id", operation)?;
            }
            if card.card == CardKind::Mission && card.operation_id.is_none() {
                return Err("a Mission card names its operation_id".to_owned());
            }
            card_route(
                card.card,
                &card.entity_id,
                card.operation_id.as_deref(),
                route,
            )?;
            check_optional_short(card.state.as_ref(), "state", data_model, limits)?;
            if let Some(fields) = &card.fields {
                check_pairs_value(fields, data_model, limits, 0, limits.fields, "a card")?;
            }
            Ok(())
        }
        Kind::Ai6Timeline(timeline) => {
            let Some(items) = timeline.items.get(data_model)? else {
                return Ok(());
            };
            if items.is_empty() || items.len() > limits.items {
                return Err(format!("a timeline has 1 to {} items", limits.items));
            }
            for item in items.iter() {
                if let Some(at) = item.at.get(data_model)?.and_then(|at| seconds(&at))
                    && (!at.is_finite() || at < 0.0)
                {
                    return Err("at is Unix seconds".to_owned());
                }
                check_short(&item.label, "a label", data_model, limits)?;
                check_optional_short(item.detail.as_ref(), "a detail", data_model, limits)?;
            }
            Ok(())
        }
        Kind::Ai6Diff(diff) => {
            check_optional_short(diff.title.as_ref(), "title", data_model, limits)?;
            for side in [&diff.before, &diff.after] {
                if let Some(text) = side.get(data_model)?
                    && text.len() > limits.diff_bytes
                {
                    return Err(format!(
                        "each side of a diff is at most {} bytes",
                        limits.diff_bytes
                    ));
                }
            }
            Ok(())
        }
        Kind::Ai6Form(form) => validate_form(form, data_model, limits),
    }
}

fn validate_form(form: &Form, data_model: &DataModel, limits: &ViewLimits) -> Result<(), String> {
    let tool = form.tool.as_str();
    if !actions::write_tools()
        .iter()
        .any(|write| write.name == tool)
    {
        return Err(format!(
            "a form drafts one of the propose_* tools, not {tool:?}"
        ));
    }
    if let Some(title) = form.title.get(data_model)? {
        limits.short("title", &title)?;
        if title.trim().is_empty() {
            return Err("a form has a title".to_owned());
        }
    }
    if let Some(fixed) = &form.fixed {
        for value in fixed.values() {
            if serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len()) > limits.text_bytes
            {
                return Err("a fixed value is too long".to_owned());
            }
        }
    }
    let props = form
        .schema
        .properties()
        .ok_or_else(|| "a form's schema must declare object properties".to_owned())?;
    if props.is_empty() || props.len() > limits.fields {
        return Err(format!("a form has 1 to {} fields", limits.fields));
    }
    for name in props.keys() {
        limits.identifier("a field name", name)?;
        if form.fixed.as_ref().is_some_and(|f| f.contains(name)) {
            return Err(format!("{name} is both fixed and a field"));
        }
    }

    let g_schema = guatiao_serde::from_serde(form.schema.document())
        .map_err(|err| format!("form schema is not a guatiao value: {err}"))?;
    let schema_ref = guatiao::schema::read::SchemaRef::new(&g_schema)
        .ok_or_else(|| "form schema is not a valid guatiao-intake schema".to_owned())?;
    let generated = guatiao_intake::for_schema(schema_ref, guatiao::Alloc::rust())
        .map_err(|err| format!("form schema cannot generate an intake form: {err}"))?;
    if let Some(layout) = &form.form {
        let g_form = guatiao_serde::from_serde(layout)
            .map_err(|err| format!("form layout is not a guatiao value: {err}"))?;
        let form_ref = guatiao_intake::FormRef::new(&g_form)
            .ok_or_else(|| "form layout is not a valid guatiao-intake form".to_owned())?;
        guatiao_intake::check(schema_ref, form_ref)
            .map_err(|err| format!("form layout does not match schema: {err}"))?;
    } else if let Some(form_ref) = guatiao_intake::FormRef::new(&generated) {
        guatiao_intake::check(schema_ref, form_ref)
            .map_err(|err| format!("form schema check failed: {err}"))?;
    }
    Ok(())
}

/// A number as the Unix seconds the renderer reads.
fn seconds(number: &Number) -> Option<f64> {
    number.as_f64()
}

fn chart_bounds(
    chart: &Chart,
    stacked: bool,
    data_model: &DataModel,
    limits: &ViewLimits,
) -> Result<(), String> {
    let kind = chart.chart;
    if stacked && kind != ChartKind::Bar {
        return Err("only a bar chart is stacked".to_owned());
    }
    let Some(series) = chart.series.get(data_model)? else {
        return Ok(());
    };
    if series.is_empty() || series.len() > limits.series {
        return Err(format!("a chart has 1 to {} series", limits.series));
    }
    for line in series.iter() {
        check_short(&line.name, "a series name", data_model, limits)?;
        if line.points.is_empty() || line.points.len() > limits.points {
            return Err(format!("a series has 1 to {} points", limits.points));
        }
        let mut seen = HashSet::new();
        for point in &line.points {
            if let Some(x) = point.x.get(data_model)? {
                limits.scalar("x", &x)?;
                if kind != ChartKind::Line
                    && !seen.insert(serde_json::to_string(&*x).unwrap_or_default())
                {
                    let shown = serde_json::to_string(&*x).unwrap_or_default();
                    return Err(format!("a series names each x once, not {shown} twice"));
                }
            }
            if let Some(y) = point.y.get(data_model)? {
                let y = y
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| "y must be a finite number".to_owned())?;
                if stacked && y < 0.0 {
                    return Err("a stacked bar's values are 0 or more".to_owned());
                }
            }
        }
    }
    if kind == ChartKind::Pie {
        let [only] = series.as_slice() else {
            return Err("a pie has one series".to_owned());
        };
        if only.points.len() > limits.pie_slices {
            return Err(format!("a pie has at most {} slices", limits.pie_slices));
        }
        let mut any_positive = false;
        for point in &only.points {
            if let Some(y) = point.y.get(data_model)? {
                let y = y.as_f64().unwrap_or(0.0);
                if y < 0.0 {
                    return Err("a pie's values are 0 or more".to_owned());
                }
                if y > 0.0 {
                    any_positive = true;
                }
            }
        }
        if !any_positive {
            return Err("a pie has a value above 0".to_owned());
        }
    }
    Ok(())
}

/// Unix seconds of an RFC 3339 time (`2026-10-29T08:00:00Z`, `2026-10-29T08:00:00.5+07:00`),
/// or `None` when `text` is not one.
pub(crate) fn rfc3339(text: &str) -> Option<f64> {
    if !matches!(text.as_bytes().get(10), Some(b'T' | b't')) {
        return None;
    }
    let at =
        time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).ok()?;
    #[allow(clippy::cast_precision_loss)]
    Some(at.unix_timestamp() as f64 + f64::from(at.nanosecond()) / 1e9)
}

/// A time of a schedule: whether it is an RFC 3339 time, and its Unix seconds or number.
fn moment(value: &ScheduleTime) -> Result<(bool, f64), String> {
    match value {
        ScheduleTime::Text(text) => rfc3339(text)
            .map(|at| (true, at))
            .ok_or_else(|| format!("{text:?} is not an RFC 3339 time")),
        ScheduleTime::Number(number) => number
            .as_f64()
            .filter(|at| at.is_finite())
            .map(|at| (false, at))
            .ok_or_else(|| "a time is a finite number".to_owned()),
    }
}

/// Every Markdown link is an app route (`app:/<page>?...`).
fn links_stay_in_the_app(markdown: &str, route: routes::Limits) -> Result<(), String> {
    let mut rest = markdown;
    while let Some(at) = rest.find("](") {
        let target = &rest[at + 2..];
        if !target.starts_with("app:/") {
            return Err(
                "a link must point into the app (app:/...); outside links are not shown".to_owned(),
            );
        }
        let end = target.find(')').unwrap_or(target.len());
        Route::parse_uri(&target[..end], route)
            .map_err(|reason| format!("a link is not an app route: {reason}"))?;
        rest = target;
    }
    Ok(())
}

/// The link of a schedule row or a graph node: literal text or a path to it, never a function
/// call, whose result the gateway cannot check.
fn check_link(
    link: Option<&Dynamic<String>>,
    data_model: &DataModel,
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<(), String> {
    let Some(link) = link else {
        return Ok(());
    };
    if link.is_call() {
        return Err("a link is literal text or a path, not a function call".to_owned());
    }
    match link.get(data_model)? {
        Some(text) => app_link("a link", &text, limits, route),
        None => Ok(()),
    }
}

/// A link to a page of the app: an app route in its link form (`app:/<page>?...`).
fn app_link(
    what: &str,
    link: &str,
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<(), String> {
    if !link.starts_with("app:/") {
        return Err(format!(
            "{what} must point into the app (app:/...); outside links are not shown"
        ));
    }
    limits.short(what, link)?;
    Route::parse_uri(link, route)
        .map(|_| ())
        .map_err(|reason| format!("{what} is not an app route: {reason}"))
}

/// The page a card opens.
fn card_route(
    card: CardKind,
    id: &str,
    operation_id: Option<&str>,
    route: routes::Limits,
) -> Result<Route, String> {
    let text = |name, value: &str| (name, Field::Text(value.to_owned()));
    let (page, fields) = match (card, operation_id) {
        (CardKind::Mission, Some(operation)) => (
            Page::Missions,
            vec![text("operation_id", operation), text("mission_id", id)],
        ),
        (CardKind::Mission, None) => {
            return Err("a Mission card names its operation_id".to_owned());
        }
        (CardKind::Station, _) => (Page::Stations, vec![text("station_id", id)]),
        (CardKind::Theater, _) => (Page::Stations, vec![text("tab", "theaters")]),
    };
    Route::at(page, fields, route)
}

fn schedule_bounds(
    rows: &Dynamic<Vec<ScheduleRow>>,
    data_model: &DataModel,
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<(), String> {
    let Some(rows) = rows.get(data_model)? else {
        return Ok(());
    };
    if rows.is_empty() || rows.len() > limits.schedule_rows {
        return Err(format!("a schedule has 1 to {} rows", limits.schedule_rows));
    }
    let mut times = None;
    for row in rows.iter() {
        let label = row.label.get(data_model)?.unwrap_or_default();
        limits.short("a label", &label)?;
        check_optional_short(row.state.as_ref(), "state", data_model, limits)?;
        check_link(row.link.as_ref(), data_model, limits, route)?;
        if let (Some(start), Some(end)) = (row.start.get(data_model)?, row.end.get(data_model)?) {
            let (start_is_time, start) = moment(&start)?;
            let (end_is_time, end) = moment(&end)?;
            if start_is_time != end_is_time || *times.get_or_insert(start_is_time) != start_is_time
            {
                return Err("a schedule's times are all RFC 3339 times or all numbers".to_owned());
            }
            if start >= end {
                return Err(format!("every row starts before it ends ({label:?})"));
            }
        }
    }
    Ok(())
}

fn graph_bounds(
    graph: &Graph,
    data_model: &DataModel,
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<(), String> {
    let tree = graph.layout == Some(GraphLayout::Tree);
    let Some(nodes) = graph.nodes.get(data_model)? else {
        return Ok(());
    };
    if nodes.is_empty() || nodes.len() > limits.graph_nodes {
        return Err(format!("a graph has 1 to {} nodes", limits.graph_nodes));
    }
    let edges = match &graph.edges {
        Some(edges) => edges.get(data_model)?,
        None => None,
    };
    let edges: &[GraphEdge] = edges.as_deref().map_or(&[], Vec::as_slice);
    if edges.len() > limits.graph_edges {
        return Err(format!("a graph has at most {} edges", limits.graph_edges));
    }
    let mut ids = HashSet::new();
    for node in nodes.iter() {
        limits.identifier("a node id", &node.id)?;
        if !ids.insert(node.id.as_str()) {
            return Err(format!("the node id {:?} is used twice", node.id));
        }
        check_short(&node.label, "a node label", data_model, limits)?;
        check_optional_short(node.state.as_ref(), "state", data_model, limits)?;
        check_link(node.link.as_ref(), data_model, limits, route)?;
    }
    let mut parents: HashMap<&str, &str> = HashMap::new();
    for edge in edges {
        let (from, to) = (edge.from.as_str(), edge.to.as_str());
        for end in [from, to] {
            if !ids.contains(end) {
                return Err(format!("an edge names an unknown node {end:?}"));
            }
        }
        if from == to {
            return Err(format!("an edge joins two nodes, not {from:?} to itself"));
        }
        check_optional_short(edge.label.as_ref(), "an edge label", data_model, limits)?;
        if tree && parents.insert(to, from).is_some() {
            return Err(format!(
                "in a tree each node has at most one parent; {to:?} has two"
            ));
        }
    }
    for start in &ids {
        let mut at = *start;
        for _ in 0..nodes.len() {
            match parents.get(at) {
                Some(parent) => at = parent,
                None => break,
            }
        }
        if parents.contains_key(at) {
            return Err("a tree has no cycle".to_owned());
        }
    }
    let roots = nodes
        .iter()
        .filter(|node| !parents.contains_key(node.id.as_str()))
        .count();
    if tree && roots != 1 {
        return Err(format!("a tree has one root, not {roots}"));
    }
    Ok(())
}

/// Builds the input of the `propose_*` tool of a view's one form from its `fixed` values and the
/// submitted values. The view is normalized, so the form is the one the person is shown.
pub(crate) fn form_input(view: &View, values: &DataObject) -> Result<(String, DataObject), String> {
    let form = view
        .messages
        .iter()
        .flat_map(defined_by)
        .find_map(|comp| match &comp.kind {
            Kind::Ai6Form(form) => Some(form),
            _ => None,
        })
        .ok_or("the view has no form")?;
    let tool = form.tool.clone();
    let mut input = form.fixed.clone().unwrap_or_default();
    let props = form
        .schema
        .properties()
        .ok_or("the form schema has no properties")?;

    for (name, value) in values.iter() {
        if input.contains(name) {
            return Err(format!("{name} is not a field of the form"));
        }
        let prop = props
            .member(name)
            .and_then(DataValue::object)
            .ok_or_else(|| format!("{name} is not a field of the form"))?;
        let names =
            |key: &str, wanted: &str| prop.member(key).and_then(DataValue::text) == Some(wanted);
        let is_object_or_json = names("type", "object") || names("format", "json");
        let coerced = match value {
            DataValue::Text(text) if is_object_or_json => {
                serde_json::from_str::<DataValue>(text)
                    .map_err(|_| format!("{name} is not valid JSON"))?
            }
            _ => value.clone(),
        };
        if let Some(choices) = prop.member("enum").and_then(DataValue::list)
            && !choices.contains(&coerced)
        {
            return Err(format!("{name} is not one of its choices"));
        }
        input.insert(name.clone(), coerced);
    }

    Ok((tool, input))
}

/// The `show` listing points to `ui_catalog` for the complete component and function schemas.
pub(super) fn show_listing(description: String, limits: &ViewLimits) -> ToolInfo {
    mcp::taking_with::<ShowArgs>("show", description, true, None, |schema| {
        describe_messages(schema, limits);
    })
}

/// Spells out, in the schema of a [`ShowArgs`], the messages the catalog allows: what a harness
/// that checks its input against the listing needs to send one. Used where a surface is taken
/// as `show` takes it.
pub(super) fn describe_messages(schema: &mut SchemaDoc, limits: &ViewLimits) {
    let messages = schema
        .property_mut("messages")
        .expect("a surface takes messages");
    messages.set_description(Some(&format!(
        "Ordered A2UI v1.0 messages targeting catalog {CATALOG_ID:?}. Must start with \
         createSurface (catalogId {CATALOG_ID:?}, no theme field), followed by optional \
         updateComponents and updateDataModel messages defining a root Ai6View and at most {} \
         content blocks (within {} bytes total). Call {CATALOG_TOOL} to inspect the full JSON \
         Schema catalog.",
        limits.blocks, limits.view_bytes,
    )));
    messages
        .set_extra("minItems", 1_u32)
        .expect("minItems is editable");

    let item = messages.items_mut().expect("show messages are a list");
    let mut version = SchemaDoc::new();
    version
        .set_extra("const", PROTOCOL_VERSION)
        .expect("const is editable");
    item.insert_property("version", version, true);
    for name in ["createSurface", "updateComponents", "updateDataModel"] {
        let mut object = SchemaDoc::new();
        object
            .set_extra("type", "object")
            .expect("type is editable");
        item.insert_property(name, object, false);
    }
    item.set_extra("additionalProperties", false)
        .expect("additionalProperties is editable");
}

pub(super) fn catalog_listing() -> ToolInfo {
    mcp::taking::<mcp::NoArguments>(CATALOG_TOOL, catalog_description(), true, None)
}

pub(super) fn read_catalog(call: &ToolCall) -> super::tools::Outcome {
    match mcp::arguments::<mcp::NoArguments>(call) {
        Ok(mcp::NoArguments {}) => catalog_outcome(),
        Err(why) => super::tools::Outcome::error(why),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn parse_data(
        input: &DataValue,
        limits: &ViewLimits,
        route: routes::Limits,
    ) -> Result<View, String> {
        let raw = input
            .object()
            .and_then(|root| root.member("messages"))
            .and_then(DataValue::list)
            .expect("the fixture is a list of messages");
        let size = serde_json::to_vec(input).unwrap().len();
        super::parse(raw.iter(), size, limits, route)
    }

    fn data(json: &Value) -> DataValue {
        DataValue::of(json).unwrap()
    }

    fn values_of(json: &Value) -> DataObject {
        DataObject::of(json).unwrap()
    }

    fn parse(input: &Value) -> Result<View, String> {
        parse_data(
            &data(input),
            &ViewLimits::default(),
            routes::Limits::default(),
        )
    }

    pub(crate) fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../../clients/outer-office/test/fixtures/assistant_views.json"
        ))
        .unwrap()
    }

    #[test]
    fn catalog_conforms_to_a2ui_v1_catalog_definition_schema() {
        let def_schema: Value = serde_json::from_str(CATALOG_DEFINITION_SCHEMA).unwrap();
        let retriever = CatalogRetriever::embedded().unwrap();
        let compiled = jsonschema::draft202012::options()
            .with_retriever(retriever)
            .build(&def_schema)
            .expect("catalog_definition.json compiles");
        let catalog = serde_json::to_value(catalog()).unwrap();
        let errors: Vec<String> = compiled
            .iter_errors(&catalog)
            .map(|e| format!("{} at {}", e, e.instance_path()))
            .collect();
        assert!(errors.is_empty(), "catalog definition errors: {errors:?}");
        // Verify every function is rendererOnly and none require user activation.
        for (name, def) in catalog["functions"].as_object().unwrap() {
            assert_eq!(def["allowedCallers"], "rendererOnly", "{name}");
            assert_eq!(def["requiresUserActivation"], false, "{name}");
        }
    }

    #[test]
    fn the_retriever_serves_each_embedded_schema_at_its_declared_id() {
        use jsonschema::Retrieve;
        let retriever = CatalogRetriever::embedded().unwrap();
        for (text, id) in [
            (
                COMMON_TYPES_SCHEMA,
                "https://a2ui.org/specification/v1_0/common_types.json",
            ),
            (
                AI6_CATALOG_JSON,
                "https://dev.coqui.ai6/views/1.0/catalog.json",
            ),
            (
                AI6_CATALOG_JSON,
                "https://a2ui.org/specification/v1_0/catalog.json",
            ),
        ] {
            let served = retriever.retrieve(&id.parse().unwrap()).unwrap();
            let embedded: SchemaDocument = serde_json::from_str(text).unwrap();
            assert_eq!(served, serde_json::to_value(&embedded).unwrap(), "{id}");
            let raw: Value = serde_json::from_str(text).unwrap();
            assert_eq!(
                served, raw,
                "{id}: the typed document writes back what is embedded"
            );
        }
    }

    #[test]
    fn ui_catalog_names_every_component_of_the_catalog() {
        let described = catalog_description();
        let components = catalog().component_names();
        assert!(components.len() >= 14);
        for name in components {
            assert!(described.contains(name), "{name} in {described}");
        }
    }

    #[test]
    fn external_uri_retrieval_is_refused() {
        use jsonschema::Retrieve;
        let retriever = CatalogRetriever::embedded().unwrap();
        let evil: jsonschema::Uri<String> = "https://evil.example/catalog.json".parse().unwrap();
        let err = retriever.retrieve(&evil).unwrap_err();
        assert!(
            err.to_string().contains("refused"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn every_kind_of_the_fixture_is_accepted() {
        let fixture = fixture();
        for (name, view) in fixture["valid"].as_object().unwrap() {
            let parsed = parse(view);
            assert!(parsed.is_ok(), "{name}: {parsed:?}");
            assert_eq!(
                &serde_json::to_value(parsed.unwrap()).unwrap(),
                view,
                "{name}: the typed view writes back what she sent"
            );
        }
    }

    /// The limits a fixture case sets over the defaults (`limits`, by the names the app is sent).
    fn limits_of(case: &Value) -> ViewLimits {
        let mut limits = serde_json::to_value(ViewLimits::default()).unwrap();
        if let Some(set) = case.get("limits").and_then(Value::as_object) {
            limits.as_object_mut().unwrap().extend(set.clone());
        }
        serde_json::from_value(limits).unwrap()
    }

    #[test]
    fn every_invalid_view_of_the_fixture_is_refused_with_its_reason() {
        let fixture = fixture();
        for case in fixture["invalid"].as_array().unwrap() {
            let Err(refused) = parse_data(
                &data(&case["view"]),
                &limits_of(case),
                routes::Limits::default(),
            ) else {
                panic!("{} was shown", case["name"]);
            };
            let reason = case["reason"].as_str().unwrap();
            assert!(
                refused.contains(reason),
                "{refused:?} should name {reason:?}"
            );
        }
    }

    #[test]
    fn a_regex_pattern_beyond_the_catalogs_bound_is_refused() {
        let pattern = &serde_json::to_value(catalog()).unwrap()["functions"]["regex"]["properties"]
            ["args"]["properties"]["pattern"];
        let validator = jsonschema::draft202012::options().build(pattern).unwrap();
        assert!(validator.is_valid(&json!("a".repeat(256))));
        assert!(!validator.is_valid(&json!("a".repeat(257))));
    }

    #[test]
    fn an_svg_is_held_in_canonical_form_which_parses_again_unchanged() {
        let messy = "<?xml version=\"1.0\"?>\n<svg viewBox=\"0 0 10 10\">\n  <!-- a note -->\n  \
                     <title>t</title>\n  <rect width=\"5\" height=\"5\"></rect>\n</svg>";
        let payload = json!({
            "messages": [{
                "version": "1.0",
                "createSurface": {
                    "surfaceId": "svg_test",
                    "catalogId": CATALOG_ID,
                    "components": [
                        {"id": "root", "component": "Ai6View", "children": ["drawing"]},
                        {"id": "drawing", "component": "Ai6Svg", "title": "t", "svg": messy}
                    ]
                }
            }]
        });
        let view = parse(&payload).unwrap();
        let written = serde_json::to_value(&view).unwrap();
        let svg = written["messages"][0]["createSurface"]["components"][1]["svg"]
            .as_str()
            .unwrap();
        assert_eq!(
            svg,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\"><title>t</title>\
             <rect width=\"5\" height=\"5\"/></svg>"
        );
        let again = parse(&written).unwrap();
        assert_eq!(again, view);
        let fixture = fixture();
        let shown = parse(&fixture["valid"]["svg"]).unwrap();
        assert_eq!(
            serde_json::to_value(&shown).unwrap(),
            fixture["valid"]["svg"]
        );
    }

    #[test]
    fn rfc3339_times_are_read_as_unix_seconds() {
        assert_eq!(rfc3339("1970-01-01T00:00:00Z"), Some(0.0));
        assert_eq!(rfc3339("2000-03-01T00:00:00Z"), Some(951_868_800.0));
        assert_eq!(rfc3339("2000-03-01t00:00:00.25z"), Some(951_868_800.25));
        assert_eq!(
            rfc3339("2026-10-29T09:10:00+01:00"),
            rfc3339("2026-10-29T08:10:00Z")
        );
        assert_eq!(
            rfc3339("1969-12-31T19:00:00-05:00"),
            Some(0.0),
            "an offset west of UTC"
        );
        assert_eq!(
            rfc3339("2024-02-29T23:59:59-08:00"),
            Some(1_709_279_999.0),
            "a leap day west of UTC"
        );
        assert_eq!(rfc3339("2100-03-01T00:00:00Z"), Some(4_107_542_400.0));
        assert_eq!(rfc3339("1900-03-01T00:00:00Z"), Some(-2_203_891_200.0));
        for refused in [
            "2100-02-29T00:00:00Z",
            "2026-02-29T00:00:00Z",
            "2026-10-29 08:00:00Z",
            "2026-10-29T08:00:00",
            "2026-10-29T24:00:00Z",
            "2026-10-29T08:00:00.Z",
            "2026-10-29T08:00:00+0100",
            "2026-1०-29T08:00:00Z",
        ] {
            assert_eq!(rfc3339(refused), None, "{refused}");
        }
    }

    #[test]
    fn a_form_fills_its_tool_from_fixed_values_and_intake_schema() {
        let payload = json!({
            "messages": [{
                "version": "1.0",
                "createSurface": {
                    "surfaceId": "form_test",
                    "catalogId": CATALOG_ID,
                    "components": [
                        {"id": "root", "component": "Ai6View", "children": ["form_1"]},
                        {
                            "id": "form_1",
                            "component": "Ai6Form",
                            "tool": "propose_roster_edit",
                            "title": "Edit Agent 008",
                            "fixed": {"kind": "agents", "key": "008"},
                            "schema": {
                                "type": "object",
                                "properties": {
                                    "definition": {
                                        "type": "object",
                                        "title": "Settings",
                                        "properties": {
                                            "priority": {"type": "integer", "title": "Priority"}
                                        }
                                    }
                                }
                            }
                        }
                    ]
                }
            }]
        });
        let view = parse(&payload).unwrap();
        let values = json!({"definition": {"priority": 3}});
        let (tool, input) = form_input(&view, &values_of(&values)).unwrap();
        let input = serde_json::to_value(&input).unwrap();
        assert_eq!(tool, "propose_roster_edit");
        assert_eq!(
            input,
            json!({"kind": "agents", "key": "008", "definition": {"priority": 3}})
        );
        let sneaky = json!({"key": "007"});
        assert!(form_input(&view, &values_of(&sneaky)).is_err());
    }

    /// A view whose `root` holds a chain of `depth` nested Columns ending in one text block.
    fn deep_chain(depth: usize) -> Value {
        let mut components =
            vec![json!({"id": "root", "component": "Ai6View", "children": ["c0"]})];
        for level in 0..depth {
            components.push(json!({
                "id": format!("c{level}"), "component": "Column", "children": [format!("c{}", level + 1)]
            }));
        }
        components
            .push(json!({"id": format!("c{depth}"), "component": "Ai6Text", "markdown": "end"}));
        json!({"messages": [{"version": "1.0", "createSurface": {
            "surfaceId": "deep", "catalogId": CATALOG_ID, "components": components
        }}]})
    }

    /// Runs `parse` on a thread with a stack too small for a recursive walk of the chain.
    fn parse_on_a_small_stack(input: Value, limits: ViewLimits) -> Result<View, String> {
        let input = data(&input);
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(move || parse_data(&input, &limits, routes::Limits::default()))
            .unwrap()
            .join()
            .expect("the walk never overflows its stack")
    }

    #[test]
    fn a_chain_of_forty_thousand_components_is_refused_without_a_crash() {
        let refused =
            parse_on_a_small_stack(deep_chain(40_000), ViewLimits::default()).unwrap_err();
        assert!(refused.contains("a view is at most"), "{refused}");
    }

    #[test]
    fn a_chain_past_the_depth_limit_is_refused_by_a_walk_that_does_not_recurse() {
        let raised = ViewLimits {
            view_bytes: usize::MAX,
            components: usize::MAX,
            ..ViewLimits::default()
        };
        let refused = parse_on_a_small_stack(deep_chain(5_000), raised).unwrap_err();
        assert!(
            refused.contains("components nest at most 16 deep"),
            "{refused}"
        );
        // With the depth limit out of the way the walk goes the whole chain and ends in the next
        // limit, on the same small stack.
        let unbounded = ViewLimits {
            depth: usize::MAX,
            ..raised
        };
        let refused = parse_on_a_small_stack(deep_chain(5_000), unbounded).unwrap_err();
        assert!(refused.contains("layout components"), "{refused}");
    }

    /// The scenario of the review: a form that is not the one shown must never be the one
    /// submitted.
    fn roster_form(id: &str) -> Value {
        json!({
            "id": id, "component": "Ai6Form", "tool": "propose_roster_edit", "title": "Edit",
            "fixed": {"kind": "agents", "key": "008"},
            "schema": {"type": "object", "properties": {
                "definition": {"type": "object", "properties": {"priority": {"type": "integer"}}}
            }}
        })
    }

    fn access_form(id: &str) -> Value {
        json!({
            "id": id, "component": "Ai6Form", "tool": "propose_access_change", "title": "Access",
            "fixed": {"kind": "grant", "subject": "mallory"},
            "schema": {"type": "object", "properties": {"note": {"type": "string"}}}
        })
    }

    fn view_of(messages: Vec<Value>) -> Value {
        json!({"messages": messages})
    }

    fn create(components: Vec<Value>) -> Value {
        json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": CATALOG_ID, "components": components
        }})
    }

    fn update(components: Vec<Value>) -> Value {
        json!({"version": "1.0", "updateComponents": {"surfaceId": "s", "components": components}})
    }

    fn root_of(children: &[&str]) -> Value {
        json!({"id": "root", "component": "Ai6View", "children": children})
    }

    #[test]
    fn a_form_no_root_reaches_is_refused_not_submitted() {
        let hidden = view_of(vec![create(vec![
            root_of(&["shown"]),
            roster_form("shown"),
            access_form("hidden"),
        ])]);
        let refused = parse(&hidden).unwrap_err();
        assert!(refused.contains("not reachable from root"), "{refused}");
    }

    #[test]
    fn a_superseded_form_is_not_the_one_a_submit_reaches() {
        let superseded = view_of(vec![
            create(vec![root_of(&["f"]), access_form("f")]),
            update(vec![
                json!({"id": "f", "component": "Ai6Text", "markdown": "No form."}),
            ]),
        ]);
        let view = parse(&superseded).unwrap();
        let values = json!({});
        let refused = form_input(&view, &values_of(&values)).unwrap_err();
        assert!(refused.contains("no form"), "{refused}");

        let replaced = view_of(vec![
            create(vec![root_of(&["f"]), access_form("f")]),
            update(vec![roster_form("f")]),
        ]);
        let view = parse(&replaced).unwrap();
        let values = json!({"definition": {"priority": 3}});
        let (tool, input) = form_input(&view, &values_of(&values)).unwrap();
        let input = serde_json::to_value(&input).unwrap();
        assert_eq!(tool, "propose_roster_edit");
        assert_eq!(input["key"], "008");
        assert!(
            !serde_json::to_string(&view).unwrap().contains("mallory"),
            "the superseded definition is dropped from the view"
        );
    }

    #[test]
    fn a_value_read_from_the_data_model_is_what_its_field_takes() {
        let view = |value: Value| {
            json!({"messages": [{"version": "1.0", "createSurface": {
                "surfaceId": "s", "catalogId": CATALOG_ID,
                "dataModel": {"n": value},
                "components": [
                    {"id": "root", "component": "Ai6View", "children": ["t"]},
                    {"id": "t", "component": "Ai6Text", "markdown": {"@path": "/n"}}
                ]
            }}]})
        };
        assert!(parse(&view(json!("Hello"))).is_ok());
        let refused = parse(&view(json!(7))).unwrap_err();
        assert!(refused.contains("is not what its field takes"), "{refused}");
    }

    #[test]
    fn json_nested_deeper_than_the_renderer_reads_is_refused() {
        let mut nested = json!("leaf");
        for _ in 0..200 {
            nested = json!({"k": nested});
        }
        let view = json!({"messages": [{"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": CATALOG_ID,
            "dataModel": {"deep": nested},
            "components": [
                {"id": "root", "component": "Ai6View", "children": ["t"]},
                {"id": "t", "component": "Ai6Text", "markdown": "x"}
            ]
        }}]});
        let refused = parse(&view).unwrap_err();
        assert!(
            refused.contains("nests JSON more than 50 deep"),
            "{refused}"
        );
    }
}
