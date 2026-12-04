//! Conversation event payloads shared by the Registry and the gateway.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize, de, ser::SerializeMap};

use crate::wire::OpaqueJson;

/// Where a conversation runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, guatiao::Schema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[map(tag = "kind", rename_all = "snake_case")]
pub enum Runner {
    #[default]
    Pool,
    OwnAgent {
        link_id: String,
    },
}

/// How an own agent's permission requests are answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, guatiao::Schema)]
#[serde(rename_all = "snake_case")]
#[map(rename_all = "snake_case")]
pub enum PermissionMode {
    #[default]
    Manual,
    Plan,
    Auto,
    FullAccess,
}

impl PermissionMode {
    /// The protocol identifier of this mode.
    pub fn id(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Plan => "plan",
            Self::Auto => "auto",
            Self::FullAccess => "full_access",
        }
    }
}

/// Whether the agent a conversation runs on can be reached now, as the gateway says it.
///
/// Only a conversation on a person's own agent has one; a Pool conversation carries none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, guatiao::Schema)]
#[serde(rename_all = "snake_case")]
#[map(rename_all = "snake_case")]
pub enum LinkStatus {
    /// The link is up and confirmed, so a message reaches the agent.
    Connected,
    /// The link is down, revoked or not confirmed; a message is refused and nothing falls back to Pool.
    Lost,
}

/// Conversation settings kept independently of the visible entries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, guatiao::Schema)]
pub struct ConversationMeta {
    pub runner: Runner,
    pub permission_mode: PermissionMode,
    pub seed_recap: Option<String>,
}

/// The remote model's parameters for a tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, guatiao::Schema)]
pub struct ToolCall {
    pub arguments: OpaqueJson,
}

/// The gateway's measurements of a tool's answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, guatiao::Schema)]
pub struct ToolResult {
    pub bytes: usize,
    pub error: bool,
    pub ms: u64,
}

/// The recorded reference to an image a person sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, guatiao::Schema)]
pub struct KeptImage {
    pub sha256: String,
    pub media_type: String,
    pub bytes: u64,
}

/// Images attached to a person's message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, guatiao::Schema)]
pub struct PersonEntry {
    pub images: Vec<KeptImage>,
}

/// The change a notice describes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, guatiao::Schema)]
pub struct NoticeEntry {
    pub diff: String,
}

/// A view posted during a conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, guatiao::Schema)]
pub struct ViewEntry {
    pub id: String,
    /// The A2UI document the gateway validated before it was stored; the catalog owns its shape.
    pub view: OpaqueJson,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<String>,
}

/// One field of a checked route.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, guatiao::Schema)]
#[serde(untagged)]
#[map(untagged)]
pub enum RouteValue {
    Text(String),
    List(Vec<String>),
}

/// A checked route in its version-one JSON spelling. Order follows the route definition.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteView(Vec<(String, RouteValue)>);

impl RouteView {
    /// A page and its already checked fields, in link order.
    pub fn new(page: &str, fields: impl IntoIterator<Item = (String, RouteValue)>) -> Self {
        Self(
            std::iter::once(("page".to_owned(), RouteValue::Text(page.to_owned())))
                .chain(fields)
                .collect(),
        )
    }
}

impl Serialize for RouteView {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for RouteView {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Fields;
        impl<'de> de::Visitor<'de> for Fields {
            type Value = RouteView;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a route object")
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<RouteView, A::Error> {
                let mut fields = Vec::new();
                while let Some(field) = map.next_entry()? {
                    fields.push(field);
                }
                Ok(RouteView(fields))
            }
        }
        deserializer.deserialize_map(Fields)
    }
}

impl guatiao::Schema for RouteView {
    fn kind(alloc: guatiao::Alloc) -> guatiao::schema::KindBuilder {
        guatiao::schema::KindBuilder::map_of_in(alloc, <RouteValue as guatiao::Schema>::kind(alloc))
    }
}

/// A proposed destination inside the gateway's application.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, guatiao::Schema)]
pub struct NavigationEntry {
    pub id: String,
    pub route: RouteView,
    pub label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<String>,
}

/// A read tool and only the identifier arguments it was given.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, guatiao::Schema)]
pub struct ReadCall {
    pub tool: String,
    pub ids: BTreeMap<String, String>,
}

/// The request a proposal describes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, guatiao::Schema)]
pub struct ProposedRequest {
    pub method: String,
    pub path: String,
    /// The body of the target operation, interpreted by that operation.
    pub body: Option<OpaqueJson>,
}

/// The authority a proposal requires.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, guatiao::Schema)]
pub struct ProposalAuthority {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_decides: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    pub on: String,
}

impl ProposalAuthority {
    /// The route applies its own authority checks.
    pub fn route(on: String) -> Self {
        Self {
            route_decides: Some(true),
            action: None,
            on,
        }
    }

    /// The person must hold this action on the resource.
    pub fn action(action: String, on: String) -> Self {
        Self {
            route_decides: None,
            action: Some(action),
            on,
        }
    }
}

/// A proposal and the state the gateway showed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, guatiao::Schema)]
pub struct ProposalCard {
    pub id: String,
    pub tool: String,
    pub summary: String,
    pub request: ProposedRequest,
    pub needs: ProposalAuthority,
    pub status: String,
    pub result: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read: Vec<ReadCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<RouteView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opens: Option<String>,
}

/// The state of an own-agent tool request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, guatiao::Schema)]
#[serde(rename_all = "snake_case")]
#[map(rename_all = "snake_case")]
pub enum PermissionStatus {
    Pending,
    Allowed,
    Refused,
    Cancelled,
    Expired,
}

/// An external tool input carried on a permission card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, guatiao::Schema)]
#[serde(untagged)]
#[map(untagged)]
pub enum PermissionInput {
    /// Clipped, redacted display text.
    Text(String),
    /// Null or the harness's original input in older version-one rows.
    External(OpaqueJson),
}

impl From<Option<String>> for PermissionInput {
    fn from(text: Option<String>) -> Self {
        text.map_or_else(|| Self::External(OpaqueJson::default()), Self::Text)
    }
}

/// An own-agent tool permission request and its answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, guatiao::Schema)]
pub struct PermissionCard {
    pub id: String,
    pub title: String,
    pub kind: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_input"
    )]
    pub input: Option<PermissionInput>,
    pub status: PermissionStatus,
    pub allow_label: String,
    pub refuse_label: String,
    /// When the gateway refuses the request if nobody answered, Unix seconds. The gateway's own
    /// deadline for it; absent on a row written before the gateway said it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

fn present_input<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<PermissionInput>, D::Error> {
    PermissionInput::deserialize(d).map(Some)
}

/// A page published during a conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, guatiao::Schema)]
pub struct PageEntry {
    pub id: String,
    pub kind: PageKind,
    pub title: String,
    pub bytes: u64,
    pub expires_at: Option<f64>,
    pub feeds: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<String>,
    pub shares: Vec<String>,
    pub public: bool,
}

/// What she made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, guatiao::Schema)]
#[serde(rename_all = "lowercase")]
#[map(rename_all = "lowercase")]
pub enum PageKind {
    /// A page that reads live data through its feeds.
    Dashboard,
    /// A snapshot of data she put in the files, made when the person asks for one.
    Report,
    /// One file shown by its format.
    File,
    /// A report drawn in the app from an A2UI surface bound to read-only feeds, with no script.
    Live,
}

impl PageKind {
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "dashboard" => Some(Self::Dashboard),
            "report" => Some(Self::Report),
            "file" => Some(Self::File),
            "live" => Some(Self::Live),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dashboard => "dashboard",
            Self::Report => "report",
            Self::File => "file",
            Self::Live => "live",
        }
    }
}
