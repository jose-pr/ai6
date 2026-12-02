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

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::checks::{identifier, short_within};
use super::routes::{self, Route};
use super::{actions, svg};

/// The A2UI catalog identifier this gateway serves and accepts.
pub(crate) const CATALOG_ID: &str = "dev.coqui.ai6/views/1.0";

/// The A2UI protocol version this gateway speaks.
pub(crate) const PROTOCOL_VERSION: &str = "1.0";

/// The MCP read tool returning AI6's A2UI v1.0 catalog document.
pub(crate) const CATALOG_TOOL: &str = "ui_catalog";

pub(crate) const CATALOG_DESCRIPTION: &str = "Read AI6's A2UI v1.0 view catalog document (dev.coqui.ai6/views/1.0): all allowed \
     components (Ai6View root, Column, Row, Ai6Text, Ai6Table, Ai6KeyValues, Ai6Chart, \
     Ai6Schedule, Ai6Graph, Ai6Svg, Ai6Card, Ai6Timeline, Ai6Diff, Ai6Form), their strict \
     JSON schemas, and the pure rendererOnly helper functions.";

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

    fn scalar(&self, what: &str, value: &Value) -> Result<(), String> {
        match value {
            Value::Null | Value::Bool(_) => Ok(()),
            Value::Number(number) if number.as_f64().is_some_and(f64::is_finite) => Ok(()),
            Value::String(text) => self.short(what, text),
            _ => Err(format!(
                "{what} must be text, a number, true, false or null"
            )),
        }
    }
}

/// A validated A2UI v1.0 view payload (`{"messages": [...]}`), stored verbatim as
/// `entry.data["view"]` with any SVG canonicalized in place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct View(pub(crate) Value);

impl View {
    /// The surface root's literal title, if `Ai6View.title` is a string.
    pub(crate) fn title(&self) -> Option<String> {
        let messages = self.0.get("messages")?.as_array()?;
        let mut data_model = Value::Object(Map::new());
        let mut root_title: Option<&Value> = None;
        for msg in messages {
            if let Some(cs) = msg.get("createSurface").and_then(Value::as_object) {
                if let Some(dm) = cs.get("dataModel") {
                    data_model = dm.clone();
                }
                if let Some(comps) = cs.get("components").and_then(Value::as_array) {
                    for comp in comps {
                        if comp.get("id").and_then(Value::as_str) == Some("root") {
                            root_title = comp.get("title");
                        }
                    }
                }
            }
            if let Some(uc) = msg.get("updateComponents").and_then(Value::as_object)
                && let Some(comps) = uc.get("components").and_then(Value::as_array)
            {
                for comp in comps {
                    if comp.get("id").and_then(Value::as_str) == Some("root") {
                        root_title = comp.get("title");
                    }
                }
            }
            if let Some(udm) = msg.get("updateDataModel").and_then(Value::as_object) {
                apply_data_model_update(&mut data_model, udm);
            }
        }
        root_title
            .and_then(|v| resolve_value(v, &data_model))
            .and_then(|v| v.as_str().map(str::to_owned))
    }
}

/// AI6's catalog document as JSON.
#[cfg(test)]
pub(crate) fn catalog_json() -> Value {
    serde_json::from_str(AI6_CATALOG_JSON).expect("ai6_views_catalog.json parses as JSON")
}

/// MCP `tools/call` output for `ui_catalog`.
pub(crate) fn catalog_outcome() -> super::tools::Outcome {
    super::tools::Outcome {
        text: AI6_CATALOG_JSON.to_owned(),
        is_error: false,
    }
}

/// In-memory Draft 2020-12 URI retriever that serves only `common_types.json` and AI6's
/// catalog (`catalog.json`), refusing every external URI with no network I/O.
struct CatalogRetriever {
    common_types: Value,
    catalog: Value,
}

impl CatalogRetriever {
    fn embedded() -> Result<Self, String> {
        let common_types: Value = serde_json::from_str(COMMON_TYPES_SCHEMA)
            .map_err(|err| format!("common_types.json: {err}"))?;
        let catalog: Value = serde_json::from_str(AI6_CATALOG_JSON)
            .map_err(|err| format!("ai6_views_catalog.json: {err}"))?;
        Ok(Self {
            common_types,
            catalog,
        })
    }
}

impl jsonschema::Retrieve for CatalogRetriever {
    fn retrieve(
        &self,
        uri: &jsonschema::Uri<String>,
    ) -> Result<Value, Box<dyn Error + Send + Sync>> {
        match uri.as_str() {
            "https://a2ui.org/specification/v1_0/common_types.json" | "common_types.json" => {
                Ok(self.common_types.clone())
            }
            "https://a2ui.org/specification/v1_0/catalog.json"
            | "https://dev.coqui.ai6/views/1.0/catalog.json"
            | "catalog.json" => Ok(self.catalog.clone()),
            other => Err(format!("external URI retrieval is refused: {other}").into()),
        }
    }
}

static MESSAGE_VALIDATOR: LazyLock<Result<jsonschema::Validator, String>> = LazyLock::new(|| {
    let schema: Value = serde_json::from_str(AGENT_TO_RENDERER_SCHEMA)
        .map_err(|err| format!("agent_to_renderer.json: {err}"))?;
    let retriever = CatalogRetriever::embedded()?;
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

/// Checks hidden Unicode characters recursively in any JSON string values.
fn check_no_control_or_bidi(what: &str, value: &Value) -> Result<(), String> {
    match value {
        Value::String(s) => {
            if s.chars().any(|c| {
                ('\u{202A}'..='\u{202E}').contains(&c) || ('\u{2066}'..='\u{2069}').contains(&c)
            }) {
                return Err(format!(
                    "{what} contains forbidden bidirectional control characters"
                ));
            }
            Ok(())
        }
        Value::Array(items) => {
            for item in items {
                check_no_control_or_bidi(what, item)?;
            }
            Ok(())
        }
        Value::Object(map) => {
            for (k, v) in map {
                if k.chars().any(|c| {
                    ('\u{202A}'..='\u{202E}').contains(&c) || ('\u{2066}'..='\u{2069}').contains(&c)
                }) {
                    return Err(format!(
                        "{what} key contains forbidden bidirectional control characters"
                    ));
                }
                check_no_control_or_bidi(what, v)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Applies an RFC 6901 pointer from `updateDataModel` onto `root`.
fn apply_data_model_update(root: &mut Value, update: &Map<String, Value>) {
    let path = update.get("path").and_then(Value::as_str).unwrap_or("/");
    let val = update.get("value").cloned().unwrap_or(Value::Null);
    if path.is_empty() || path == "/" {
        if val.is_object() {
            *root = val;
        }
        return;
    }
    let Some(rest) = path.strip_prefix('/') else {
        return;
    };
    let segments: Vec<String> = rest
        .split('/')
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect();
    if segments.is_empty() {
        return;
    }
    let mut current = root;
    for seg in &segments[..segments.len() - 1] {
        if !current.is_object() {
            *current = Value::Object(Map::new());
        }
        let map = current.as_object_mut().expect("object just ensured");
        current = map
            .entry(seg.clone())
            .or_insert_with(|| Value::Object(Map::new()));
    }
    let last = &segments[segments.len() - 1];
    if let Some(map) = current.as_object_mut() {
        if val.is_null() {
            map.remove(last);
        } else {
            map.insert(last.clone(), val);
        }
    }
}

fn pointer_lookup<'a>(root: &'a Value, pointer: &str) -> Option<&'a Value> {
    if pointer.is_empty() || pointer == "/" {
        return Some(root);
    }
    let rest = pointer.strip_prefix('/')?;
    let mut cur = root;
    for raw in rest.split('/') {
        let seg = raw.replace("~1", "/").replace("~0", "~");
        match cur {
            Value::Object(map) => cur = map.get(&seg)?,
            Value::Array(list) => {
                let idx: usize = seg.parse().ok()?;
                cur = list.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(cur)
}

/// Resolves a literal or `{"@path": ...}` against `data_model`. Returns `None` for `@call`
/// expressions (which evaluate dynamically on the renderer).
fn resolve_value(raw: &Value, data_model: &Value) -> Option<Value> {
    let Some(obj) = raw.as_object() else {
        return Some(raw.clone());
    };
    if let Some(path) = obj.get("@path").and_then(Value::as_str) {
        return pointer_lookup(data_model, path).cloned();
    }
    if obj.contains_key("@call") {
        return None;
    }
    Some(raw.clone())
}

/// Walks every nested JSON object validating catalogId constraints and function call rules.
fn check_catalog_refs_and_calls(value: &Value) -> Result<(), String> {
    match value {
        Value::Array(items) => {
            for item in items {
                check_catalog_refs_and_calls(item)?;
            }
            Ok(())
        }
        Value::Object(map) => {
            if let Some(cat) = map.get("catalogId").and_then(Value::as_str)
                && cat != CATALOG_ID
            {
                return Err(format!("catalogId must be {CATALOG_ID:?}, not {cat:?}"));
            }
            if let Some(cat) = map.get("@catalogId").and_then(Value::as_str)
                && cat != CATALOG_ID
            {
                return Err(format!("@catalogId must be {CATALOG_ID:?}, not {cat:?}"));
            }
            for v in map.values() {
                check_catalog_refs_and_calls(v)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Parses and validates an A2UI v1.0 view payload (`{"messages": [...]}`). Links and cards are
/// checked against `route`; any SVG is sanitized and canonicalized in place.
pub(crate) fn parse(
    input: &Value,
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<View, String> {
    let limits = limits.at_least_one();
    // Before anything walks or validates the view: its size, its messages, its components.
    let size = serde_json::to_vec(input).map_or(usize::MAX, |bytes| bytes.len());
    if size > limits.view_bytes {
        return Err(format!("a view is at most {} bytes", limits.view_bytes));
    }
    let root_obj = input
        .as_object()
        .filter(|obj| obj.len() == 1 && obj.contains_key("messages"))
        .ok_or_else(|| "show takes an A2UI v1.0 payload: {\"messages\": [...]}".to_owned())?;
    let Some(raw_messages) = root_obj["messages"].as_array() else {
        return Err("messages must be an array".to_owned());
    };
    if raw_messages.is_empty() {
        return Err("messages must contain at least one A2UI message".to_owned());
    }
    if raw_messages.len() > limits.messages {
        return Err(format!("a view has at most {} messages", limits.messages));
    }
    let defined: usize = raw_messages.iter().map(components_defined).sum();
    if defined > limits.components {
        return Err(format!(
            "a view defines at most {} components",
            limits.components
        ));
    }

    let validator = MESSAGE_VALIDATOR
        .as_ref()
        .map_err(|err| format!("internal validator error: {err}"))?;

    let mut payload = input.clone();
    let messages = payload["messages"]
        .as_array_mut()
        .expect("messages array checked above");

    let mut surface_id: Option<String> = None;
    let mut data_model = Value::Object(Map::new());
    let mut seen_create = false;

    for (index, msg) in messages.iter().enumerate() {
        let obj = msg
            .as_object()
            .ok_or_else(|| format!("message {index}: must be an object"))?;
        match obj.get("version").and_then(Value::as_str) {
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
        if let Some(cs) = obj.get("createSurface").and_then(Value::as_object)
            && cs.contains_key("theme")
        {
            return Err(format!(
                "message {index}: createSurface.theme is a v0.9 field and not allowed in A2UI v1.0"
            ));
        }
        if obj.contains_key("callRendererFunction")
            || obj.contains_key("deleteSurface")
            || obj.contains_key("agentFunctionResponse")
        {
            return Err(format!(
                "message {index}: show accepts createSurface, updateComponents and updateDataModel only"
            ));
        }
        if let Some(error) = validator.iter_errors(msg).next() {
            let path = error.instance_path().to_string();
            return Err(if path.is_empty() {
                format!("message {index}: does not match A2UI schema: {error}")
            } else {
                format!("message {index} at {path}: does not match A2UI schema: {error}")
            });
        }
        check_no_control_or_bidi(&format!("message {index}"), msg)?;
        check_catalog_refs_and_calls(msg)?;

        if let Some(cs) = obj.get("createSurface").and_then(Value::as_object) {
            if seen_create {
                return Err(format!(
                    "message {index}: only one createSurface message is allowed per view"
                ));
            }
            seen_create = true;
            let sid = cs["surfaceId"].as_str().unwrap_or_default();
            if sid.is_empty() {
                return Err(format!("message {index}: surfaceId must not be empty"));
            }
            match cs.get("catalogId").and_then(Value::as_str) {
                Some(CATALOG_ID) => {}
                Some(other) => {
                    return Err(format!(
                        "message {index}: catalogId must be {CATALOG_ID:?}, not {other:?}"
                    ));
                }
                None => {
                    return Err(format!(
                        "message {index}: createSurface.catalogId must be {CATALOG_ID:?}"
                    ));
                }
            }
            surface_id = Some(sid.to_owned());
            if let Some(dm) = cs.get("dataModel") {
                data_model = dm.clone();
            }
        } else if let Some(uc) = obj.get("updateComponents").and_then(Value::as_object) {
            let sid = uc["surfaceId"].as_str().unwrap_or_default();
            if !seen_create || surface_id.as_deref() != Some(sid) {
                return Err(format!(
                    "message {index}: surfaceId {sid:?} must match a prior createSurface"
                ));
            }
        } else if let Some(udm) = obj.get("updateDataModel").and_then(Value::as_object) {
            let sid = udm["surfaceId"].as_str().unwrap_or_default();
            if !seen_create || surface_id.as_deref() != Some(sid) {
                return Err(format!(
                    "message {index}: surfaceId {sid:?} must match a prior createSurface"
                ));
            }
            apply_data_model_update(&mut data_model, udm);
        }
    }

    if !seen_create {
        return Err("messages must start with createSurface".to_owned());
    }

    // Collect mutable references/locations of components cleanly via a component map built by
    // message index and component index, checking UAX #31 ids and no duplicate ids within a list.
    let mut comp_locs: HashMap<String, (usize, bool, usize)> = HashMap::new();
    let mut comp_order: Vec<String> = Vec::new();
    for (m_idx, msg) in messages.iter().enumerate() {
        let (is_create, list) = if let Some(list) = msg
            .get("createSurface")
            .and_then(|c| c.get("components"))
            .and_then(Value::as_array)
        {
            (true, list)
        } else if let Some(list) = msg
            .get("updateComponents")
            .and_then(|u| u.get("components"))
            .and_then(Value::as_array)
        {
            (false, list)
        } else {
            continue;
        };
        let mut seen_in_msg = HashSet::new();
        for (c_idx, comp) in list.iter().enumerate() {
            let id = comp["id"].as_str().unwrap_or_default();
            if !is_uax31_identifier(id) {
                return Err(format!(
                    "component id {id:?} must be a valid UAX #31 identifier"
                ));
            }
            if !seen_in_msg.insert(id.to_owned()) {
                return Err(format!("duplicate component id {id:?} in message {m_idx}"));
            }
            if !comp_locs.contains_key(id) {
                comp_order.push(id.to_owned());
            }
            comp_locs.insert(id.to_owned(), (m_idx, is_create, c_idx));
        }
    }

    if !comp_locs.contains_key("root") {
        return Err("a view must define a \"root\" component".to_owned());
    }

    // Check component graph composition rules (root is Ai6View, cycles, missing refs, limits.blocks, single Ai6Form).
    let comp_snapshot: HashMap<String, Value> = comp_locs
        .iter()
        .map(|(id, &(m_idx, is_create, c_idx))| {
            let c = get_component_ref(messages, m_idx, is_create, c_idx).clone();
            (id.clone(), c)
        })
        .collect();

    let root = &comp_snapshot["root"];
    let root_kind = root["component"].as_str().unwrap_or_default();
    if root_kind != "Ai6View" {
        return Err(format!(
            "root component must be \"Ai6View\", not {root_kind:?}"
        ));
    }

    let Walk {
        order: reachable_ids,
        content_blocks,
        forms,
    } = walk_graph("root", &comp_snapshot, &data_model, limits.depth)?;

    // What is not reachable from the root is never shown, so it is never checked either.
    let reachable: HashSet<&str> = reachable_ids.iter().map(String::as_str).collect();
    if let Some(orphan) = comp_order
        .iter()
        .find(|id| !reachable.contains(id.as_str()))
    {
        return Err(format!("component {orphan:?} is not reachable from root"));
    }

    if content_blocks == 0 || content_blocks > limits.blocks {
        return Err(format!("a view has 1 to {} blocks", limits.blocks));
    }
    if forms > 1 {
        return Err("a view has at most one form".to_owned());
    }
    if reachable_ids.len() > limits.blocks.saturating_mul(3).max(limits.blocks) {
        return Err("a view has too many layout components".to_owned());
    }

    // Validate each reachable component's semantic rules & limits, canonicalizing SVG in place.
    for id in &reachable_ids {
        let (m_idx, is_create, c_idx) = comp_locs[id];
        let comp = get_component_mut(messages, m_idx, is_create, c_idx);
        validate_component(comp, &data_model, &limits, route)
            .map_err(|reason| format!("component {id:?}: {reason}"))?;
    }

    keep_final_definitions(messages, &comp_locs);

    // Canonical SVG may differ in size from what she sent.
    let size = serde_json::to_vec(&payload).map_or(usize::MAX, |bytes| bytes.len());
    if size > limits.view_bytes {
        return Err(format!("a view is at most {} bytes", limits.view_bytes));
    }

    Ok(View(payload))
}

/// Drops every definition a later message replaced, and the messages and lists that leaves
/// empty, so the view holds exactly the components the app shows: what `comp_locs` names.
fn keep_final_definitions(
    messages: &mut Vec<Value>,
    finals: &HashMap<String, (usize, bool, usize)>,
) {
    for (m_idx, msg) in messages.iter_mut().enumerate() {
        for (key, is_create) in [("createSurface", true), ("updateComponents", false)] {
            let Some(body) = msg.get_mut(key).and_then(Value::as_object_mut) else {
                continue;
            };
            let Some(list) = body.get_mut("components").and_then(Value::as_array_mut) else {
                continue;
            };
            let mut c_idx = 0;
            list.retain(|comp| {
                let id = comp["id"].as_str().unwrap_or_default();
                let keep = finals.get(id) == Some(&(m_idx, is_create, c_idx));
                c_idx += 1;
                keep
            });
            if list.is_empty() {
                body.remove("components");
            }
        }
    }
    // A components update with no components is not a message.
    messages.retain(|msg| {
        msg.get("updateComponents")
            .is_none_or(|body| body.get("components").is_some())
    });
}

/// How many components `message` defines.
fn components_defined(message: &Value) -> usize {
    ["createSurface", "updateComponents"]
        .iter()
        .filter_map(|key| message.get(key)?.get("components")?.as_array())
        .map(Vec::len)
        .sum()
}

fn get_component_ref(messages: &[Value], m_idx: usize, is_create: bool, c_idx: usize) -> &Value {
    if is_create {
        &messages[m_idx]["createSurface"]["components"][c_idx]
    } else {
        &messages[m_idx]["updateComponents"]["components"][c_idx]
    }
}

fn get_component_mut(
    messages: &mut [Value],
    m_idx: usize,
    is_create: bool,
    c_idx: usize,
) -> &mut Value {
    if is_create {
        &mut messages[m_idx]["createSurface"]["components"][c_idx]
    } else {
        &mut messages[m_idx]["updateComponents"]["components"][c_idx]
    }
}

/// What the walk from the root found.
struct Walk {
    /// Every reachable component, in the order the walk first reached it.
    order: Vec<String>,
    content_blocks: usize,
    forms: usize,
}

/// One component the walk is inside of, and the children it has yet to visit.
struct Frame {
    id: String,
    children: Vec<String>,
    next: usize,
}

/// Walks the component graph from `root` without recursion, so a long chain cannot overflow the
/// stack, and refuses a chain deeper than `max_depth` (the root is at depth 0).
fn walk_graph(
    root: &str,
    comps: &HashMap<String, Value>,
    data_model: &Value,
    max_depth: usize,
) -> Result<Walk, String> {
    let mut walk = Walk {
        order: Vec::new(),
        content_blocks: 0,
        forms: 0,
    };
    let mut visited: HashSet<String> = HashSet::new();
    let mut on_path: HashSet<String> = HashSet::new();
    let mut frames: Vec<Frame> = Vec::new();
    visited.insert(root.to_owned());
    on_path.insert(root.to_owned());
    frames.push(enter(root, comps, data_model, &mut walk)?);
    while let Some(frame) = frames.last_mut() {
        let Some(child) = frame.children.get(frame.next).cloned() else {
            on_path.remove(&frame.id);
            frames.pop();
            continue;
        };
        frame.next += 1;
        if on_path.contains(&child) {
            return Err(format!("component graph contains a cycle at {child:?}"));
        }
        if !visited.insert(child.clone()) {
            return Err(format!("component {child:?} is used more than once"));
        }
        if frames.len() > max_depth {
            return Err(format!("components nest at most {max_depth} deep"));
        }
        on_path.insert(child.clone());
        let entered = enter(&child, comps, data_model, &mut walk)?;
        frames.push(entered);
    }
    Ok(walk)
}

/// Counts the component `id` and lists the components it names as children.
fn enter(
    id: &str,
    comps: &HashMap<String, Value>,
    data_model: &Value,
    walk: &mut Walk,
) -> Result<Frame, String> {
    walk.order.push(id.to_owned());
    let comp = comps
        .get(id)
        .ok_or_else(|| format!("missing referenced component {id:?}"))?;
    let kind = comp["component"].as_str().unwrap_or_default();
    if !matches!(kind, "Ai6View" | "Column" | "Row") {
        walk.content_blocks += 1;
    }
    if kind == "Ai6Form" {
        walk.forms += 1;
    }
    let mut children = Vec::new();
    match comp.get("children") {
        Some(Value::Array(ids)) => {
            for child in ids {
                let cid = child.as_str().unwrap_or_default();
                let child_comp = comps
                    .get(cid)
                    .ok_or_else(|| format!("component {id:?} references missing child {cid:?}"))?;
                if child_comp["component"].as_str() == Some("Ai6View") {
                    return Err("Ai6View may only appear as root".to_owned());
                }
                children.push(cid.to_owned());
            }
        }
        Some(Value::Object(tpl)) => {
            let cid = tpl["componentId"].as_str().unwrap_or_default();
            let child_comp = comps.get(cid).ok_or_else(|| {
                format!("template in {id:?} references missing component {cid:?}")
            })?;
            if child_comp["component"].as_str() == Some("Ai6View") {
                return Err("Ai6View may only appear as root".to_owned());
            }
            let count = tpl
                .get("path")
                .and_then(Value::as_str)
                .and_then(|p| pointer_lookup(data_model, p))
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            // The template defines one prototype component; count instances for the block limit.
            if count > 1 {
                walk.content_blocks += count - 1;
            }
            children.push(cid.to_owned());
        }
        _ => {}
    }
    Ok(Frame {
        id: id.to_owned(),
        children,
        next: 0,
    })
}

/// Checks Markdown text, resolving static values or validating `formatString` template literals
/// so outside links cannot slip in.
fn check_dynamic_markdown(
    raw: &Value,
    data_model: &Value,
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<(), String> {
    if let Some(obj) = raw.as_object()
        && let Some("formatString") = obj.get("@call").and_then(Value::as_str)
    {
        if let Some(tpl) = obj.get("args").and_then(|a| a.get("value")) {
            return check_dynamic_markdown(tpl, data_model, limits, route);
        }
        return Ok(());
    }
    if let Some(resolved) = resolve_value(raw, data_model)
        && let Some(markdown) = resolved.as_str()
    {
        if markdown.trim().is_empty() || markdown.len() > limits.text_bytes {
            return Err(format!("text is 1 to {} bytes", limits.text_bytes));
        }
        return links_stay_in_the_app(markdown, route);
    }
    Ok(())
}

fn check_optional_short(
    map: &Map<String, Value>,
    key: &str,
    what: &str,
    data_model: &Value,
    limits: &ViewLimits,
) -> Result<(), String> {
    if let Some(raw) = map.get(key)
        && let Some(resolved) = resolve_value(raw, data_model)
        && let Some(text) = resolved.as_str()
    {
        limits.short(what, text)?;
    }
    Ok(())
}

fn check_dynamic_short(
    raw: &Value,
    what: &str,
    data_model: &Value,
    limits: &ViewLimits,
) -> Result<(), String> {
    if let Some(resolved) = resolve_value(raw, data_model)
        && let Some(text) = resolved.as_str()
    {
        limits.short(what, text)?;
    }
    Ok(())
}

fn check_pairs_value(
    raw: &Value,
    data_model: &Value,
    limits: &ViewLimits,
    min: usize,
    max: usize,
    what: &str,
) -> Result<(), String> {
    let Some(resolved) = resolve_value(raw, data_model) else {
        return Ok(());
    };
    let Some(items) = resolved.as_array() else {
        return Err(format!("{what} items must be a list"));
    };
    if items.len() < min || items.len() > max {
        return Err(format!("{what} has {min} to {max} items"));
    }
    for item in items {
        let key_val = item
            .get("key")
            .and_then(|k| resolve_value(k, data_model))
            .unwrap_or(Value::Null);
        let key = key_val
            .as_str()
            .ok_or_else(|| "a key must be text".to_owned())?;
        limits.short("a key", key)?;
        if let Some(val_raw) = item.get("value")
            && let Some(val) = resolve_value(val_raw, data_model)
        {
            limits.scalar("a value", &val)?;
        }
    }
    Ok(())
}

fn validate_component(
    comp: &mut Value,
    data_model: &Value,
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<(), String> {
    let map = comp
        .as_object()
        .ok_or_else(|| "component must be an object".to_owned())?;
    let kind = map
        .get("component")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();

    match kind.as_str() {
        "Ai6View" => {
            check_optional_short(map, "title", "title", data_model, limits)?;
            Ok(())
        }
        "Column" | "Row" => Ok(()),
        "Ai6Text" => check_dynamic_markdown(&map["markdown"], data_model, limits, route),
        "Ai6Table" => {
            let cols = resolve_value(&map["columns"], data_model);
            let col_len = if let Some(cols_val) = cols {
                let cols_arr = cols_val
                    .as_array()
                    .ok_or_else(|| "columns must be an array".to_owned())?;
                if cols_arr.is_empty() || cols_arr.len() > limits.columns {
                    return Err(format!("a table has 1 to {} columns", limits.columns));
                }
                for col in cols_arr {
                    let s = col
                        .as_str()
                        .ok_or_else(|| "a column must be text".to_owned())?;
                    limits.short("a column", s)?;
                }
                Some(cols_arr.len())
            } else {
                None
            };
            if let Some(rows_val) = resolve_value(&map["rows"], data_model) {
                let rows = rows_val
                    .as_array()
                    .ok_or_else(|| "rows must be an array".to_owned())?;
                if rows.len() > limits.rows {
                    return Err(format!("a table has at most {} rows", limits.rows));
                }
                for row in rows {
                    let cells = row
                        .as_array()
                        .ok_or_else(|| "a row must be an array".to_owned())?;
                    if let Some(expected) = col_len
                        && cells.len() != expected
                    {
                        return Err("every row has one cell per column".to_owned());
                    }
                    for cell in cells {
                        if let Some(val) = resolve_value(cell, data_model) {
                            limits.scalar("a cell", &val)?;
                        }
                    }
                }
            }
            Ok(())
        }
        "Ai6KeyValues" => check_pairs_value(
            &map["items"],
            data_model,
            limits,
            1,
            limits.items,
            "a key-value list",
        ),
        "Ai6Chart" => {
            let chart = map["chart"].as_str().unwrap_or_default();
            let stacked = map
                .get("stacked")
                .and_then(|v| resolve_value(v, data_model))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            for label_key in ["title", "x_label", "y_label"] {
                check_optional_short(map, label_key, "a chart label", data_model, limits)?;
            }
            chart_bounds(chart, stacked, &map["series"], data_model, limits)
        }
        "Ai6Schedule" => {
            check_optional_short(map, "title", "title", data_model, limits)?;
            schedule_bounds(&map["rows"], data_model, limits, route)
        }
        "Ai6Graph" => {
            check_optional_short(map, "title", "title", data_model, limits)?;
            let layout = map.get("layout").and_then(Value::as_str);
            let edges = map.get("edges");
            graph_bounds(&map["nodes"], edges, layout, data_model, limits, route)
        }
        "Ai6Svg" => {
            if let Some(title) =
                resolve_value(&map["title"], data_model).and_then(|v| v.as_str().map(str::to_owned))
            {
                limits.short("title", &title)?;
                if title.trim().is_empty() {
                    return Err("an SVG has a title".to_owned());
                }
            }
            let raw_svg = map["svg"]
                .as_str()
                .ok_or_else(|| "svg must be a string".to_owned())?;
            let clean = svg::sanitize(raw_svg, limits)?;
            comp["svg"] = Value::String(clean);
            Ok(())
        }
        "Ai6Card" => {
            let card = map["card"].as_str().unwrap_or_default();
            if !matches!(card, "mission" | "station" | "theater") {
                return Err("card is mission, station or theater".to_owned());
            }
            let entity_id = map["entityId"].as_str().unwrap_or_default();
            identifier("entityId", entity_id)?;
            let op = map.get("operation_id").and_then(Value::as_str);
            if let Some(operation) = op {
                identifier("operation_id", operation)?;
            }
            if card == "mission" && op.is_none() {
                return Err("a Mission card names its operation_id".to_owned());
            }
            card_route(card, entity_id, op, route)?;
            check_optional_short(map, "state", "state", data_model, limits)?;
            if let Some(fields) = map.get("fields") {
                check_pairs_value(fields, data_model, limits, 0, limits.fields, "a card")?;
            }
            Ok(())
        }
        "Ai6Timeline" => {
            let Some(items_val) = resolve_value(&map["items"], data_model) else {
                return Ok(());
            };
            let items = items_val
                .as_array()
                .ok_or_else(|| "items must be an array".to_owned())?;
            if items.is_empty() || items.len() > limits.items {
                return Err(format!("a timeline has 1 to {} items", limits.items));
            }
            for item in items {
                if let Some(at) = resolve_value(&item["at"], data_model).and_then(|v| v.as_f64())
                    && (!at.is_finite() || at < 0.0)
                {
                    return Err("at is Unix seconds".to_owned());
                }
                check_dynamic_short(&item["label"], "a label", data_model, limits)?;
                if let Some(detail) = item.get("detail") {
                    check_dynamic_short(detail, "a detail", data_model, limits)?;
                }
            }
            Ok(())
        }
        "Ai6Diff" => {
            check_optional_short(map, "title", "title", data_model, limits)?;
            for side in ["before", "after"] {
                if let Some(resolved) = resolve_value(&map[side], data_model)
                    && let Some(text) = resolved.as_str()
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
        "Ai6Form" => validate_form(map, data_model, limits),
        other => Err(format!("unknown component {other:?}")),
    }
}

fn validate_form(
    map: &Map<String, Value>,
    data_model: &Value,
    limits: &ViewLimits,
) -> Result<(), String> {
    let tool = map["tool"].as_str().unwrap_or_default();
    if !actions::write_tools()
        .iter()
        .any(|write| write.name == tool)
    {
        return Err(format!(
            "a form drafts one of the propose_* tools, not {tool:?}"
        ));
    }
    if let Some(title) =
        resolve_value(&map["title"], data_model).and_then(|v| v.as_str().map(str::to_owned))
    {
        limits.short("title", &title)?;
        if title.trim().is_empty() {
            return Err("a form has a title".to_owned());
        }
    }
    let fixed = map.get("fixed").and_then(Value::as_object);
    if let Some(fixed_map) = fixed {
        for value in fixed_map.values() {
            if serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len()) > limits.text_bytes
            {
                return Err("a fixed value is too long".to_owned());
            }
        }
    }
    let schema_json = &map["schema"];
    let props = schema_json
        .get("properties")
        .and_then(Value::as_object)
        .ok_or_else(|| "a form's schema must declare object properties".to_owned())?;
    if props.is_empty() || props.len() > limits.fields {
        return Err(format!("a form has 1 to {} fields", limits.fields));
    }
    for name in props.keys() {
        identifier("a field name", name)?;
        if fixed.is_some_and(|f| f.contains_key(name)) {
            return Err(format!("{name} is both fixed and a field"));
        }
    }

    let g_schema = guatiao_serde::from_serde(schema_json.clone())
        .map_err(|err| format!("form schema is not a guatiao value: {err}"))?;
    let schema_ref = guatiao::schema::read::SchemaRef::new(&g_schema)
        .ok_or_else(|| "form schema is not a valid guatiao-intake schema".to_owned())?;
    let generated = guatiao_intake::for_schema(schema_ref, guatiao::Alloc::rust())
        .map_err(|err| format!("form schema cannot generate an intake form: {err}"))?;
    if let Some(form_json) = map.get("form") {
        let g_form = guatiao_serde::from_serde(form_json.clone())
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

fn chart_bounds(
    chart: &str,
    stacked: bool,
    series_raw: &Value,
    data_model: &Value,
    limits: &ViewLimits,
) -> Result<(), String> {
    if !matches!(chart, "bar" | "line" | "pie") {
        return Err("chart is bar, line or pie".to_owned());
    }
    if stacked && chart != "bar" {
        return Err("only a bar chart is stacked".to_owned());
    }
    let Some(series_val) = resolve_value(series_raw, data_model) else {
        return Ok(());
    };
    let series = series_val
        .as_array()
        .ok_or_else(|| "series must be an array".to_owned())?;
    if series.is_empty() || series.len() > limits.series {
        return Err(format!("a chart has 1 to {} series", limits.series));
    }
    for line in series {
        check_dynamic_short(&line["name"], "a series name", data_model, limits)?;
        let points = line["points"]
            .as_array()
            .ok_or_else(|| "points must be an array".to_owned())?;
        if points.is_empty() || points.len() > limits.points {
            return Err(format!("a series has 1 to {} points", limits.points));
        }
        let mut seen = HashSet::new();
        for point in points {
            if let Some(x) = resolve_value(&point["x"], data_model) {
                limits.scalar("x", &x)?;
                if chart != "line" && !seen.insert(x.to_string()) {
                    return Err(format!("a series names each x once, not {x} twice"));
                }
            }
            if let Some(y_val) = resolve_value(&point["y"], data_model) {
                let y = y_val
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| "y must be a finite number".to_owned())?;
                if stacked && y < 0.0 {
                    return Err("a stacked bar's values are 0 or more".to_owned());
                }
            }
        }
    }
    if chart == "pie" {
        let [only] = series.as_slice() else {
            return Err("a pie has one series".to_owned());
        };
        let points = only["points"].as_array().expect("checked");
        if points.len() > limits.pie_slices {
            return Err(format!("a pie has at most {} slices", limits.pie_slices));
        }
        let mut any_positive = false;
        for point in points {
            if let Some(y_val) = resolve_value(&point["y"], data_model) {
                let y = y_val.as_f64().unwrap_or(0.0);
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

fn moment(value: &Value) -> Result<(bool, f64), String> {
    match value {
        Value::String(text) => rfc3339(text)
            .map(|at| (true, at))
            .ok_or_else(|| format!("{text:?} is not an RFC 3339 time")),
        Value::Number(number) => number
            .as_f64()
            .filter(|at| at.is_finite())
            .map(|at| (false, at))
            .ok_or_else(|| "a time is a finite number".to_owned()),
        _ => Err("start and end are RFC 3339 times or numbers".to_owned()),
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

fn card_route(
    card: &str,
    id: &str,
    operation_id: Option<&str>,
    route: routes::Limits,
) -> Result<Route, String> {
    let json = match card {
        "mission" => json!({
            "page": "missions", "operation_id": operation_id, "mission_id": id
        }),
        "station" => json!({"page": "stations", "station_id": id}),
        _ => json!({"page": "stations", "tab": "theaters"}),
    };
    Route::from_json(&json, route)
}

fn schedule_bounds(
    rows_raw: &Value,
    data_model: &Value,
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<(), String> {
    let Some(rows_val) = resolve_value(rows_raw, data_model) else {
        return Ok(());
    };
    let rows = rows_val
        .as_array()
        .ok_or_else(|| "rows must be an array".to_owned())?;
    if rows.is_empty() || rows.len() > limits.schedule_rows {
        return Err(format!("a schedule has 1 to {} rows", limits.schedule_rows));
    }
    let mut times = None;
    for row in rows {
        let label = resolve_value(&row["label"], data_model)
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        limits.short("a label", &label)?;
        if let Some(state_raw) = row.get("state")
            && let Some(state_val) = resolve_value(state_raw, data_model)
            && let Some(state) = state_val.as_str()
        {
            limits.short("state", state)?;
        }
        if let Some(link_raw) = row.get("link")
            && let Some(link_val) = resolve_value(link_raw, data_model)
            && let Some(link) = link_val.as_str()
        {
            app_link("a link", link, limits, route)?;
        }
        if let (Some(start_val), Some(end_val)) = (
            resolve_value(&row["start"], data_model),
            resolve_value(&row["end"], data_model),
        ) {
            let (start_is_time, start) = moment(&start_val)?;
            let (end_is_time, end) = moment(&end_val)?;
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
    nodes_raw: &Value,
    edges_raw: Option<&Value>,
    layout: Option<&str>,
    data_model: &Value,
    limits: &ViewLimits,
    route: routes::Limits,
) -> Result<(), String> {
    if !matches!(layout, None | Some("layered" | "tree")) {
        return Err("layout is layered or tree".to_owned());
    }
    let Some(nodes_val) = resolve_value(nodes_raw, data_model) else {
        return Ok(());
    };
    let nodes = nodes_val
        .as_array()
        .ok_or_else(|| "nodes must be an array".to_owned())?;
    if nodes.is_empty() || nodes.len() > limits.graph_nodes {
        return Err(format!("a graph has 1 to {} nodes", limits.graph_nodes));
    }
    let edges_val = edges_raw.and_then(|raw| resolve_value(raw, data_model));
    let edges = match edges_val.as_ref() {
        Some(v) => v
            .as_array()
            .ok_or_else(|| "edges must be an array".to_owned())?
            .as_slice(),
        None => &[],
    };
    if edges.len() > limits.graph_edges {
        return Err(format!("a graph has at most {} edges", limits.graph_edges));
    }
    let mut ids = HashSet::new();
    for node in nodes {
        let id = node["id"].as_str().unwrap_or_default();
        identifier("a node id", id)?;
        if !ids.insert(id.to_owned()) {
            return Err(format!("the node id {id:?} is used twice"));
        }
        check_dynamic_short(&node["label"], "a node label", data_model, limits)?;
        if let Some(kind) = node.get("kind").and_then(Value::as_str)
            && !matches!(
                kind,
                "operation" | "station" | "theater" | "mission" | "run" | "agent" | "other"
            )
        {
            return Err(
                "a node's kind is operation, station, theater, mission, run, agent or other"
                    .to_owned(),
            );
        }
        if let Some(state_raw) = node.get("state")
            && let Some(state) = resolve_value(state_raw, data_model)
            && let Some(s) = state.as_str()
        {
            limits.short("state", s)?;
        }
        if let Some(link_raw) = node.get("link")
            && let Some(link) = resolve_value(link_raw, data_model)
            && let Some(s) = link.as_str()
        {
            app_link("a link", s, limits, route)?;
        }
    }
    let mut parents: HashMap<&str, &str> = HashMap::new();
    for edge in edges {
        let from = edge["from"].as_str().unwrap_or_default();
        let to = edge["to"].as_str().unwrap_or_default();
        for end in [from, to] {
            if !ids.contains(end) {
                return Err(format!("an edge names an unknown node {end:?}"));
            }
        }
        if from == to {
            return Err(format!("an edge joins two nodes, not {from:?} to itself"));
        }
        if let Some(label_raw) = edge.get("label") {
            check_dynamic_short(label_raw, "an edge label", data_model, limits)?;
        }
        if layout == Some("tree") && parents.insert(to, from).is_some() {
            return Err(format!(
                "in a tree each node has at most one parent; {to:?} has two"
            ));
        }
    }
    for start in &ids {
        let mut at = start.as_str();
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
        .filter(|node| !parents.contains_key(node["id"].as_str().unwrap_or_default()))
        .count();
    if layout == Some("tree") && roots != 1 {
        return Err(format!("a tree has one root, not {roots}"));
    }
    Ok(())
}

/// Builds the input of the `propose_*` tool of a view's one form from its `fixed` values and
/// the submitted values. `parse` keeps only the final definition of each component, every one
/// reachable from the root, and at most one form: the one here is the one the person is shown.
pub(crate) fn form_input(
    view: &View,
    values: &Map<String, Value>,
) -> Result<(String, Value), String> {
    let messages = view
        .0
        .get("messages")
        .and_then(Value::as_array)
        .ok_or("the view has no messages")?;
    let mut form_comp: Option<&Value> = None;
    for msg in messages {
        for list in [
            msg.get("createSurface")
                .and_then(|c| c.get("components"))
                .and_then(Value::as_array),
            msg.get("updateComponents")
                .and_then(|u| u.get("components"))
                .and_then(Value::as_array),
        ]
        .into_iter()
        .flatten()
        {
            for comp in list {
                if comp.get("component").and_then(Value::as_str) == Some("Ai6Form") {
                    form_comp = Some(comp);
                }
            }
        }
    }
    let form = form_comp.ok_or("the view has no form")?;
    let tool = form["tool"]
        .as_str()
        .ok_or("the form names no tool")?
        .to_owned();
    let mut input = form
        .get("fixed")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let props = form
        .get("schema")
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object)
        .ok_or("the form schema has no properties")?;

    for (name, value) in values {
        if input.contains_key(name) {
            return Err(format!("{name} is not a field of the form"));
        }
        let prop = props
            .get(name)
            .and_then(Value::as_object)
            .ok_or_else(|| format!("{name} is not a field of the form"))?;
        let is_object_or_json = prop.get("type").and_then(Value::as_str) == Some("object")
            || prop.get("format").and_then(Value::as_str) == Some("json");
        let coerced = match value {
            Value::String(text) if is_object_or_json => serde_json::from_str::<Value>(text)
                .map_err(|_| format!("{name} is not valid JSON"))?,
            _ => value.clone(),
        };
        if let Some(choices) = prop.get("enum").and_then(Value::as_array)
            && !choices.contains(&coerced)
        {
            return Err(format!("{name} is not one of its choices"));
        }
        input.insert(name.clone(), coerced);
    }

    Ok((tool, Value::Object(input)))
}

/// The `show` tool's input schema for MCP `tools/list`. Agents call `ui_catalog` for the
/// complete `dev.coqui.ai6/views/1.0` component and pure function definitions.
pub(crate) fn schema(limits: &ViewLimits) -> Value {
    let description = format!(
        "Ordered A2UI v1.0 messages targeting catalog {CATALOG_ID:?}. Must start with \
         createSurface (catalogId {CATALOG_ID:?}, no theme field), followed by optional \
         updateComponents and updateDataModel messages defining a root Ai6View and at most {} \
         content blocks (within {} bytes total). Call {CATALOG_TOOL} to inspect the full JSON \
         Schema catalog.",
        limits.blocks, limits.view_bytes,
    );
    serde_json::to_value(ShowSchema::new(description)).expect("the show schema serializes")
}

/// The `show` input as the tool list declares it: the messages only; the catalog and
/// the limits decide what each may hold.
#[derive(Serialize)]
struct ShowSchema {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(rename = "additionalProperties")]
    additional_properties: bool,
    required: [&'static str; 1],
    properties: ShowProperties,
}

#[derive(Serialize)]
struct ShowProperties {
    messages: MessagesSchema,
}

#[derive(Serialize)]
struct MessagesSchema {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(rename = "minItems")]
    min_items: u32,
    description: String,
    items: MessageSchema,
}

#[derive(Serialize)]
struct MessageSchema {
    #[serde(rename = "type")]
    kind: &'static str,
    required: [&'static str; 1],
    properties: MessageProperties,
    #[serde(rename = "additionalProperties")]
    additional_properties: bool,
}

#[derive(Serialize)]
struct MessageProperties {
    version: VersionSchema,
    #[serde(rename = "createSurface")]
    create_surface: ObjectSchema,
    #[serde(rename = "updateComponents")]
    update_components: ObjectSchema,
    #[serde(rename = "updateDataModel")]
    update_data_model: ObjectSchema,
}

#[derive(Serialize)]
struct VersionSchema {
    #[serde(rename = "const")]
    value: &'static str,
}

#[derive(Serialize)]
struct ObjectSchema {
    #[serde(rename = "type")]
    kind: &'static str,
}

impl ShowSchema {
    fn new(description: String) -> Self {
        let object = || ObjectSchema { kind: "object" };
        Self {
            kind: "object",
            additional_properties: false,
            required: ["messages"],
            properties: ShowProperties {
                messages: MessagesSchema {
                    kind: "array",
                    min_items: 1,
                    description,
                    items: MessageSchema {
                        kind: "object",
                        required: ["version"],
                        properties: MessageProperties {
                            version: VersionSchema {
                                value: PROTOCOL_VERSION,
                            },
                            create_surface: object(),
                            update_components: object(),
                            update_data_model: object(),
                        },
                        additional_properties: false,
                    },
                },
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn parse(input: &Value) -> Result<View, String> {
        super::parse(input, &ViewLimits::default(), routes::Limits::default())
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
        let catalog = catalog_json();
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
            let Err(refused) =
                super::parse(&case["view"], &limits_of(case), routes::Limits::default())
            else {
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
        let pattern =
            &catalog_json()["functions"]["regex"]["properties"]["args"]["properties"]["pattern"];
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
        let svg = view.0["messages"][0]["createSurface"]["components"][1]["svg"]
            .as_str()
            .unwrap();
        assert_eq!(
            svg,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\"><title>t</title>\
             <rect width=\"5\" height=\"5\"/></svg>"
        );
        let again = parse(&view.0).unwrap();
        assert_eq!(again, view);
        let fixture = fixture();
        let shown = parse(&fixture["valid"]["svg"]).unwrap();
        assert_eq!(shown.0, fixture["valid"]["svg"]);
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
        let (tool, input) = form_input(&view, values.as_object().unwrap()).unwrap();
        assert_eq!(tool, "propose_roster_edit");
        assert_eq!(
            input,
            json!({"kind": "agents", "key": "008", "definition": {"priority": 3}})
        );
        let sneaky = json!({"key": "007"});
        assert!(form_input(&view, sneaky.as_object().unwrap()).is_err());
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
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(move || super::parse(&input, &limits, routes::Limits::default()))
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
        let refused = form_input(&view, values.as_object().unwrap()).unwrap_err();
        assert!(refused.contains("no form"), "{refused}");

        let replaced = view_of(vec![
            create(vec![root_of(&["f"]), access_form("f")]),
            update(vec![roster_form("f")]),
        ]);
        let view = parse(&replaced).unwrap();
        let values = json!({"definition": {"priority": 3}});
        let (tool, input) = form_input(&view, values.as_object().unwrap()).unwrap();
        assert_eq!(tool, "propose_roster_edit");
        assert_eq!(input["key"], "008");
        assert!(
            !serde_json::to_string(&view).unwrap().contains("mallory"),
            "the superseded definition is dropped from the view"
        );
    }
}
