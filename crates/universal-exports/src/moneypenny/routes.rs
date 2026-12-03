//! Outer Office routes: a closed set of app pages, each with typed optional fields.
//!
//! A route is the page a person sees and its filters, and nothing else: no action, dialog,
//! form value, token or outside URL. It has two forms that carry the same fields. The JSON
//! form is an object tagged by `page` (`{"page": "missions", "operation_id": "G", "state":
//! ["failed"]}`); the link form is `app:/<page>?k=v&...`, its query in the page's field
//! order, `state` comma-joined and every value percent-encoded. Both forms refuse unknown
//! pages and fields. The app's `OoRoute` parses the same forms and gives the same reasons;
//! `clients/outer-office/test/fixtures/assistant_routes.json` holds the cases both test.

use std::collections::BTreeMap;

use ai6::wire::OpaqueJson;
use coqui_acp_api::mcp::{ToolCall, ToolInfo};
use guatiao::schema::{KindBuilder, SchemaDoc};
use guatiao::value::types::Value as Held;
use guatiao::{Alloc, FromValue, Kinds, List, MapError, Schema};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::Value;

use super::checks::{identifier, short_within};
use super::mcp;
use super::tools::Call;

/// The longest `text` filter by default, in bytes.
pub(crate) const DEFAULT_TEXT_BYTES: usize = 128;

/// The bounds a route is checked against; [`super::AssistantConfig::with_route_text_bytes`]
/// sets them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    /// The longest `text` filter, in bytes.
    pub(crate) text_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            text_bytes: DEFAULT_TEXT_BYTES,
        }
    }
}

/// The states of a Mission or Run on the board, in the board's order.
pub(crate) const STATES: [&str; 11] = [
    "queued",
    "working",
    "blocked",
    "stalled",
    "parked",
    "quarantined",
    "held",
    "verifying",
    "done",
    "failed",
    "abandoned",
];

const MISSION_SORTS: &[&str] = &["updated", "created", "state", "operation", "mission"];
const RUN_SORTS: &[&str] = &["updated", "created", "state", "operation", "mission", "run"];
const ORDERS: &[&str] = &["asc", "desc"];
const AGENT_SORTS: &[&str] = &["agent", "handler", "model", "done"];
const POOL_SORTS: &[&str] = &["pool", "handler", "kind"];
const TIMELINE_SORTS: &[&str] = &["when", "operation", "event", "action"];
const AUDIT_SORTS: &[&str] = &["when", "actor", "action", "scope"];
const REPORT_SORTS: &[&str] = &[
    "priority",
    "operation",
    "state",
    "title",
    "source",
    "updated",
];
const ACCESS_SORTS: &[&str] = &[
    "priority", "subject", "scope", "role", "name", "groups", "status",
];
const CHARGE_TABS: &[&str] = &["live", "decisions", "logbook"];
const STATION_TABS: &[&str] = &[
    "overview",
    "theaters",
    "charge",
    "settings",
    "overrides",
    "placement",
    "pairing",
    "audit",
];
const OPERATION_TABS: &[&str] = &[
    "overview",
    "missions",
    "reports",
    "agents",
    "charge",
    "access",
    "memory",
    "timeline",
    "configuration",
];
const AGENT_TABS: &[&str] = &[
    "agents",
    "roles",
    "standing",
    "routes",
    "scorecard",
    "loadout",
    "missions",
    "configuration",
];
const GREEN_INK_TABS: &[&str] = &["inbox", "expired", "classes"];
const BRIEFING_TABS: &[&str] = &["proposals", "held"];
const ACCESS_TABS: &[&str] = &["roles", "rules", "accounts", "check"];
/// The tabs of a Mission's page.
const MISSION_TABS: &[&str] = &[
    "brief",
    "live",
    "runs",
    "verification",
    "review",
    "issues",
    "timeline",
];
/// The tabs of a person's page.
const PROFILE_TABS: &[&str] = &[
    "overview",
    "permissions",
    "keys",
    "compartments",
    "memory",
    "preferences",
    "audit",
];
const ROSTER_KINDS: &[&str] = &[
    "operation",
    "agent",
    "role",
    "cover",
    "review",
    "assistant",
    "roster",
    "charge",
    "theater",
    "loadout",
    "sandbox",
    "mcp",
    "overlay",
    "secret",
    "secret_provider",
    "pool",
    "plugin",
    "tls",
    "cables",
    "station",
    "unex",
    "registry",
];

const SYSTEM_SECTIONS: &[&str] = &[
    "unex",
    "registry",
    "tls",
    "cables",
    "plugins",
    "assistant",
    "reviews",
    "covers",
    "charges",
    "roster",
];

/// What a field holds.
#[derive(Debug, Clone, Copy)]
enum Kind {
    /// An identifier, by the views' rule.
    Identifier,
    /// Free text of 1 to [`Limits::text_bytes`] bytes, without control or invisible characters.
    Text,
    /// 1 to 11 distinct board states: a JSON array, comma-joined in a link.
    States,
    /// Distinct identifiers, one or more: a JSON array, comma-joined in a link. A table's facet.
    List,
    /// One of these words.
    OneOf(&'static [&'static str]),
}

/// A page of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    Overview,
    Operations,
    Missions,
    Runs,
    Stations,
    Agents,
    GreenInk,
    Briefings,
    Reports,
    Roster,
    Pools,
    Timeline,
    Audit,
    Access,
    Compartments,
    Pages,
    Charges,
    Sleepers,
    Loadouts,
    Overlays,
    McpServers,
    Sandboxes,
    Secrets,
    Theaters,
    SystemSettings,
    NewMission,
    Profile,
    OwnAgent,
}

impl Page {
    const ALL: [Self; 28] = [
        Self::Overview,
        Self::Operations,
        Self::Missions,
        Self::Runs,
        Self::Stations,
        Self::Agents,
        Self::GreenInk,
        Self::Briefings,
        Self::Reports,
        Self::Roster,
        Self::Pools,
        Self::Timeline,
        Self::Audit,
        Self::Access,
        Self::Compartments,
        Self::Pages,
        Self::Charges,
        Self::Sleepers,
        Self::Loadouts,
        Self::Overlays,
        Self::McpServers,
        Self::Sandboxes,
        Self::Secrets,
        Self::Theaters,
        Self::SystemSettings,
        Self::NewMission,
        Self::Profile,
        Self::OwnAgent,
    ];

    /// The page's name in both forms.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Operations => "operations",
            Self::Missions => "missions",
            Self::Runs => "runs",
            Self::Stations => "stations",
            Self::Agents => "agents",
            Self::GreenInk => "green_ink",
            Self::Briefings => "briefings",
            Self::Reports => "reports",
            Self::Roster => "roster",
            Self::Pools => "pools",
            Self::Timeline => "timeline",
            Self::Audit => "audit",
            Self::Access => "access",
            Self::Compartments => "compartments",
            Self::Pages => "pages",
            Self::Charges => "charges",
            Self::Sleepers => "sleepers",
            Self::Loadouts => "loadouts",
            Self::Overlays => "overlays",
            Self::McpServers => "mcp_servers",
            Self::Sandboxes => "sandboxes",
            Self::Secrets => "secrets",
            Self::Theaters => "theaters",
            Self::SystemSettings => "system_settings",
            Self::NewMission => "new_mission",
            Self::Profile => "profile",
            Self::OwnAgent => "own-agent",
        }
    }

    fn named(name: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|page| page.name() == name)
            .ok_or_else(|| format!("unknown page {name}"))
    }

    /// The page's fields, in link order.
    fn fields(self) -> &'static [(&'static str, Kind)] {
        use Kind::{Identifier, List, OneOf, States, Text};
        const CONFIGURATION: (&str, Kind) = ("section", OneOf(&["configuration"]));
        const RECORD_KEY: (&str, Kind) = ("key", Identifier);
        const STATION: (&str, Kind) = ("station_id", Identifier);
        match self {
            Self::Overview => &[],
            Self::Operations => &[
                ("operation_id", Identifier),
                ("tab", OneOf(OPERATION_TABS)),
                CONFIGURATION,
                RECORD_KEY,
            ],
            Self::Missions => &[
                ("operation_id", Identifier),
                ("state", States),
                ("station_id", Identifier),
                ("agent", Identifier),
                ("text", Text),
                ("sort", OneOf(MISSION_SORTS)),
                ("order", OneOf(ORDERS)),
                ("mission_id", Identifier),
                ("subtree", OneOf(&["true"])),
                ("compartment", Identifier),
                ("reviews", OneOf(&["show"])),
                ("tab", OneOf(MISSION_TABS)),
            ],
            Self::Runs => &[
                ("operation_id", Identifier),
                ("state", OneOf(&STATES)),
                ("station_id", Identifier),
                ("agent", Identifier),
                ("sort", OneOf(RUN_SORTS)),
                ("order", OneOf(ORDERS)),
                ("run_id", Identifier),
                ("text", Text),
            ],
            Self::Stations => &[
                ("station_id", Identifier),
                ("tab", OneOf(STATION_TABS)),
                ("theater_id", Identifier),
                CONFIGURATION,
                RECORD_KEY,
            ],
            Self::Agents => &[
                ("tab", OneOf(AGENT_TABS)),
                ("operation_id", Identifier),
                ("agent", Identifier),
                ("role", Identifier),
                ("mission_id", Identifier),
                ("handler", List),
                ("text", Text),
                ("sort", OneOf(AGENT_SORTS)),
                ("order", OneOf(ORDERS)),
                ("section", OneOf(&["configuration", "role_configuration"])),
                RECORD_KEY,
            ],
            Self::GreenInk => &[
                ("tab", OneOf(GREEN_INK_TABS)),
                ("operation_id", Identifier),
                ("request_id", Identifier),
                ("agent", Identifier),
                ("mission_id", Identifier),
            ],
            Self::Briefings => &[
                ("tab", OneOf(BRIEFING_TABS)),
                ("operation_id", Identifier),
                ("item_id", Identifier),
            ],
            Self::Reports => &[
                ("report_id", Identifier),
                ("operation", List),
                ("state", List),
                ("origin", List),
                ("classification", List),
                ("report_kind", List),
                ("topic", List),
                ("priority", List),
                ("text", Text),
                ("sort", OneOf(REPORT_SORTS)),
                ("order", OneOf(ORDERS)),
            ],
            Self::Roster => &[
                ("kind", OneOf(ROSTER_KINDS)),
                ("key", Identifier),
                ("station_id", Identifier),
            ],
            Self::Pools => &[
                ("operation_id", Identifier),
                ("pool", Identifier),
                ("mission_id", Identifier),
                ("handler", List),
                ("text", Text),
                ("sort", OneOf(POOL_SORTS)),
                ("order", OneOf(ORDERS)),
                CONFIGURATION,
                RECORD_KEY,
                STATION,
            ],
            Self::Timeline => &[
                ("operation_id", Identifier),
                ("mission_id", Identifier),
                ("event", List),
                ("text", Text),
                ("sort", OneOf(TIMELINE_SORTS)),
                ("order", OneOf(ORDERS)),
            ],
            Self::Audit => &[
                ("operation_id", Identifier),
                ("station_id", Identifier),
                ("actor", List),
                ("action", List),
                ("text", Text),
                ("sort", OneOf(AUDIT_SORTS)),
                ("order", OneOf(ORDERS)),
            ],
            Self::Access => &[
                ("tab", OneOf(ACCESS_TABS)),
                ("operation_id", Identifier),
                ("subject", List),
                ("text", Text),
                ("sort", OneOf(ACCESS_SORTS)),
                ("order", OneOf(ORDERS)),
            ],
            Self::Compartments => &[("compartment_id", Identifier)],
            Self::Pages => &[("page_id", Identifier)],
            Self::NewMission => &[("operation_id", Identifier)],
            Self::Profile => &[("tab", OneOf(PROFILE_TABS)), ("person_id", Identifier)],
            Self::Sleepers => &[("operation_id", Identifier), ("sleeper", Identifier)],
            Self::Loadouts | Self::Overlays | Self::McpServers | Self::Theaters => {
                &[CONFIGURATION, RECORD_KEY, STATION]
            }
            Self::Sandboxes => &[RECORD_KEY, STATION],
            Self::Secrets => &[
                ("section", OneOf(&["secrets", "secret_providers"])),
                RECORD_KEY,
                STATION,
            ],
            Self::SystemSettings => &[("section", OneOf(SYSTEM_SECTIONS)), RECORD_KEY, STATION],
            Self::Charges => &[
                ("charge", OneOf(&["m"])),
                ("operation_id", Identifier),
                ("station_id", Identifier),
                ("tab", OneOf(CHARGE_TABS)),
            ],
            Self::OwnAgent => &[],
        }
    }

    fn field(self, key: &str) -> Result<(&'static str, Kind), String> {
        self.fields()
            .iter()
            .find(|(name, _)| *name == key)
            .copied()
            .ok_or_else(|| format!("{} has no {key}", self.name()))
    }
}

/// A field's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Field {
    Text(String),
    States(Vec<String>),
    List(Vec<String>),
}

/// A checked route: a page and its fields, in the page's field order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Route {
    page: Page,
    fields: Vec<(&'static str, Field)>,
}

impl Route {
    /// A route to `page` with these fields, checked as a parsed one is.
    pub(crate) fn at(
        page: Page,
        fields: Vec<(&'static str, Field)>,
        limits: Limits,
    ) -> Result<Self, String> {
        Self::checked(page, fields, limits)
    }

    /// Parses and checks the JSON form.
    pub(crate) fn from_json(json: &Value, limits: Limits) -> Result<Self, String> {
        RouteFields::read(BTreeMap::deserialize(json)).and_then(|route| route.checked(limits))
    }

    /// Parses and checks a route carried as an opaque payload.
    pub(crate) fn from_opaque(json: &OpaqueJson, limits: Limits) -> Result<Self, String> {
        RouteFields::read(json.clone().decode()).and_then(|route| route.checked(limits))
    }

    /// The checked route used by conversation entries and receipts.
    pub(crate) fn view(&self) -> ai6::wire::assistant_events::RouteView {
        use ai6::wire::assistant_events::{RouteValue, RouteView};
        RouteView::new(
            self.page.name(),
            self.fields.iter().map(|(name, field)| {
                let field = match field {
                    Field::Text(text) => RouteValue::Text(text.clone()),
                    Field::States(items) | Field::List(items) => RouteValue::List(items.clone()),
                };
                ((*name).to_owned(), field)
            }),
        )
    }

    /// The JSON form.
    pub(crate) fn to_json(&self) -> Value {
        let mut object = serde_json::Map::new();
        object.insert("page".to_owned(), Value::from(self.page.name()));
        for (name, field) in &self.fields {
            let value = match field {
                Field::Text(text) => Value::from(text.as_str()),
                Field::States(items) | Field::List(items) => Value::from(items.clone()),
            };
            object.insert((*name).to_owned(), value);
        }
        Value::Object(object)
    }

    /// Parses and checks the link form, `app:/<page>?k=v&...`; fields may come in any order.
    pub(crate) fn parse_uri(uri: &str, limits: Limits) -> Result<Self, String> {
        let rest = uri
            .strip_prefix("app:/")
            .ok_or("a route link starts with app:/")?;
        let (path, query) = match rest.split_once('?') {
            Some((path, query)) => (path, Some(query)),
            None => (rest, None),
        };
        let page = Page::named(path)?;
        let mut fields = Vec::new();
        for pair in query.map(|query| query.split('&')).into_iter().flatten() {
            let (key, value) = pair
                .split_once('=')
                .filter(|(key, _)| !key.is_empty())
                .ok_or("a query parameter is key=value")?;
            let (name, kind) = page.field(key)?;
            let field = match kind {
                Kind::States => Field::States(
                    value
                        .split(',')
                        .map(|state| decode(name, state))
                        .collect::<Result<_, _>>()?,
                ),
                Kind::List => Field::List(
                    value
                        .split(',')
                        .map(|item| decode(name, item))
                        .collect::<Result<_, _>>()?,
                ),
                _ => Field::Text(decode(name, value)?),
            };
            fields.push((name, field));
        }
        Self::checked(page, fields, limits)
    }

    /// The text value of field `name`, when the route sets it.
    fn text(&self, name: &str) -> Option<&str> {
        self.fields.iter().find_map(|(field, value)| match value {
            Field::Text(text) if *field == name => Some(text.as_str()),
            _ => None,
        })
    }

    /// Whether this Missions route's page shows `mission`, an item of `GET /v1/missions`; the
    /// app's `routeMissions` decides the same, and `assistant_routes.json` holds the cases both
    /// test. A state filter looks at the Mission's state: that of its latest Run, the one
    /// with the highest `updated_at`, none counting as oldest and the first of equals winning
    /// (a Run without a state is working). It is never `sequence`, a cursor within one
    /// Run: a long first run would outrank the newer retry after it. A
    /// Mission ID is its UID or its handle, the handle without regard to case. Station, Agent
    /// and text look at any of its Runs, the text also at the Operation, the Mission, its
    /// handle and the brief's prompt, without regard to case. Any other page shows none.
    pub(crate) fn shows_mission(&self, mission: &Value) -> bool {
        if self.page != Page::Missions {
            return false;
        }
        let states = self.fields.iter().find_map(|(_, value)| match value {
            Field::States(states) => Some(states),
            Field::Text(_) | Field::List(_) => None,
        });
        let runs = mission["runs"].as_array().map_or(&[][..], Vec::as_slice);
        let Some(latest) = runs.iter().reduce(|left, right| {
            // `None` orders below every number, so a Run with no time is the oldest.
            if right["updated_at"].as_f64() > left["updated_at"].as_f64() {
                right
            } else {
                left
            }
        }) else {
            return false;
        };
        let state = latest["state"].as_str().unwrap_or("working");
        if states.is_some_and(|states| !states.iter().any(|wanted| wanted == state)) {
            return false;
        }
        let equals = |key: &str, value: &Value| self.text(key).is_none_or(|wanted| value == wanted);
        let any_run = |key: &str, field: &str| {
            self.text(key)
                .is_none_or(|wanted| runs.iter().any(|run| run[field] == wanted))
        };
        let text = self.text("text").is_none_or(|wanted| {
            let wanted = wanted.to_lowercase();
            [
                &mission["operation_id"],
                &mission["mission_id"],
                &mission["handle"],
                &mission["brief"]["prompt"],
            ]
            .into_iter()
            .chain(runs.iter().map(|run| &run["run_id"]))
            .filter_map(Value::as_str)
            .any(|item| item.to_lowercase().contains(&wanted))
        });
        // A reviewer's turn is a Mission of its own; it shows when asked for, or when named.
        let review = self.text("reviews") == Some("show")
            || self.text("mission_id").is_some()
            || mission["brief"]["provenance"]["origin"] != "review";
        let named = self.text("mission_id").is_none_or(|wanted| {
            mission["mission_id"] == wanted
                || mission["handle"]
                    .as_str()
                    .is_some_and(|handle| handle.eq_ignore_ascii_case(wanted))
        });
        review
            && equals("operation_id", &mission["operation_id"])
            && named
            && any_run("station_id", "station_id")
            && any_run("agent", "agent")
            && text
    }

    /// The link form, its query in the page's field order.
    pub(crate) fn to_uri(&self) -> String {
        let query = self.query();
        if query.is_empty() {
            format!("app:/{}", self.page.name())
        } else {
            format!("app:/{}?{query}", self.page.name())
        }
    }

    /// The fields as a percent-encoded query without the `?`, in the page's field order; an
    /// Audit route's is the query of `GET /v1/user/audit`.
    pub(crate) fn query(&self) -> String {
        self.fields
            .iter()
            .map(|(name, field)| {
                let value = match field {
                    Field::Text(text) => encode(text),
                    Field::States(items) | Field::List(items) => items
                        .iter()
                        .map(|item| encode(item))
                        .collect::<Vec<_>>()
                        .join(","),
                };
                format!("{name}={value}")
            })
            .collect::<Vec<_>>()
            .join("&")
    }

    /// Checks each field against its kind and the page's rules, and puts them in field order.
    fn checked(
        page: Page,
        mut fields: Vec<(&'static str, Field)>,
        limits: Limits,
    ) -> Result<Self, String> {
        for (index, (name, _)) in fields.iter().enumerate() {
            if fields[..index].iter().any(|(earlier, _)| earlier == name) {
                return Err(format!("{name} appears twice"));
            }
        }
        fields.sort_by_key(|(name, _)| {
            page.fields()
                .iter()
                .position(|(field, _)| field == name)
                .unwrap_or(usize::MAX)
        });
        for (name, field) in &fields {
            let (_, kind) = page.field(name)?;
            match (kind, field) {
                (Kind::Identifier, Field::Text(text)) => identifier(name, text)?,
                (Kind::Text, Field::Text(text)) => {
                    if text.is_empty()
                        || text.len() > limits.text_bytes
                        || text.chars().any(|c| {
                            c.is_control() || ai6::directorates::m::vetting::is_invisible(c)
                        })
                    {
                        return Err(format!(
                            "text is 1 to {} bytes without control or invisible \
                             characters",
                            limits.text_bytes
                        ));
                    }
                }
                (Kind::OneOf(words), Field::Text(text)) => {
                    if !words.contains(&text.as_str()) {
                        return Err(format!("{name} is one of {}", words.join(", ")));
                    }
                }
                (Kind::States, Field::States(states)) => {
                    for state in states {
                        if !STATES.contains(&state.as_str()) {
                            return Err(format!("{state} is not a board state"));
                        }
                    }
                    let distinct = states
                        .iter()
                        .enumerate()
                        .all(|(index, state)| !states[..index].contains(state));
                    if states.is_empty() || states.len() > STATES.len() || !distinct {
                        return Err(format!(
                            "state lists 1 to {} distinct board states",
                            STATES.len()
                        ));
                    }
                }
                (Kind::States, Field::Text(_) | Field::List(_)) => {
                    return Err("state is a list of board states".to_owned());
                }
                (Kind::List, Field::List(items)) => {
                    if items.iter().any(|item| identifier(name, item).is_err()) {
                        return Err(format!("{name} has an item that is not an identifier"));
                    }
                    let distinct = items
                        .iter()
                        .enumerate()
                        .all(|(index, item)| !items[..index].contains(item));
                    if items.is_empty() || !distinct {
                        return Err(format!("{name} lists distinct identifiers"));
                    }
                }
                (Kind::List, _) => return Err(format!("{name} is a list of identifiers")),
                (_, Field::States(_) | Field::List(_)) => {
                    return Err(format!("{name} is a string"));
                }
            }
        }
        let has = |key: &str| fields.iter().any(|(name, _)| *name == key);
        match page {
            Page::Missions if has("mission_id") && !has("operation_id") => {
                return Err("mission_id needs operation_id".to_owned());
            }
            Page::Missions if has("subtree") && !has("operation_id") => {
                return Err("subtree needs operation_id".to_owned());
            }
            Page::Stations if has("theater_id") && !has("station_id") => {
                return Err("theater_id needs station_id".to_owned());
            }
            Page::Roster if has("station_id") && !has("kind") => {
                return Err("station_id needs kind".to_owned());
            }
            Page::Audit if has("operation_id") && has("station_id") => {
                return Err("audit takes operation_id or station_id, not both".to_owned());
            }
            Page::Access
                if has("operation_id")
                    && fields.iter().any(|(name, field)| {
                        *name == "tab" && *field == Field::Text("accounts".to_owned())
                    }) =>
            {
                return Err("accounts is not a tab of an Operation's access".to_owned());
            }
            _ => {}
        }
        Ok(Self { page, fields })
    }
}

/// The flat route fields are interpreted against their page. A field such as `state` takes
/// a list on Missions and a string on Runs.
#[derive(Deserialize)]
#[serde(untagged)]
enum RouteMember {
    Text(String),
    List(Vec<String>),
    Malformed(IgnoredAny),
}

struct RouteFields {
    page: Page,
    fields: Vec<(&'static str, Field)>,
}

impl RouteFields {
    fn read(object: serde_json::Result<BTreeMap<String, RouteMember>>) -> Result<Self, String> {
        const NOT_A_ROUTE: &str = "a route is an object naming its page";
        let mut object = object.map_err(|_| NOT_A_ROUTE)?;
        let Some(RouteMember::Text(page)) = object.remove("page") else {
            return Err(NOT_A_ROUTE.to_owned());
        };
        let page = Page::named(&page)?;
        // The app also checks fields in sorted order so both parsers name the same fault first.
        let mut fields = Vec::new();
        for (key, value) in object {
            let (name, kind) = page.field(&key)?;
            let field = match (kind, value) {
                (Kind::States, RouteMember::List(items)) => Field::States(items),
                (Kind::States, _) => return Err("state is a list of board states".to_owned()),
                (Kind::List, RouteMember::List(items)) => Field::List(items),
                (Kind::List, _) => return Err(format!("{name} is a list of identifiers")),
                (_, RouteMember::Text(text)) => Field::Text(text),
                (_, _) => return Err(format!("{name} is a string")),
            };
            fields.push((name, field));
        }
        Ok(Self { page, fields })
    }

    fn checked(self, limits: Limits) -> Result<Route, String> {
        Route::checked(self.page, self.fields, limits)
    }
}

/// The MCP boundary retains the route's own diagnostic, which the app shares with route links.
struct RouteArgument(Result<RouteFields, String>);

impl FromValue for RouteArgument {
    const KINDS: Kinds = Kinds::ANY;

    fn from_value(value: &Held) -> Result<Self, MapError> {
        let body = OpaqueJson::capture(guatiao_serde::Serializable::new(
            value,
            guatiao_serde::Presentation::default(),
        ))
        .map_err(|why| MapError::bad_value(why.to_string()))?;
        Ok(Self(RouteFields::read(body.decode())))
    }
}

impl Schema for RouteArgument {
    fn kind(alloc: Alloc) -> KindBuilder {
        KindBuilder::map_in(alloc, Vec::new())
    }
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct NavigateArgs {
    to: RouteArgument,
    /// Why this page, in a few words; the app titles the card itself.
    label: String,
}

pub(super) fn navigation(
    call: &ToolCall,
    limits: Limits,
    label_bytes: usize,
) -> Result<(Route, String), String> {
    let args = mcp::json_text_call(call)?.arguments::<NavigateArgs>()?;
    let route = args.to.0?.checked(limits)?;
    if args.label.trim().is_empty() {
        return Err("the label is empty".to_owned());
    }
    short_within("the label", &args.label, label_bytes)?;
    Ok((route, args.label))
}

pub(super) fn navigate_listing(description: String, label_bytes: usize) -> ToolInfo {
    mcp::taking_with::<NavigateArgs>("navigate", description, true, None, |schema| {
        *schema.property_mut("to").expect("navigate takes a route") = route_schema();
        let label = schema
            .property_mut("label")
            .expect("navigate takes a label");
        label
            .set_extra("maxLength", label_bytes as u64)
            .expect("maxLength is editable");
    })
}

fn schema_type(kind: &str) -> SchemaDoc {
    let mut schema = SchemaDoc::new();
    schema.set_extra("type", kind).expect("type is editable");
    schema
}

fn words(values: impl IntoIterator<Item = &'static str>) -> List {
    let mut list = List::new();
    for value in values {
        list.try_push(value).expect("schema words are writable");
    }
    list
}

fn enum_schema(values: impl IntoIterator<Item = &'static str>) -> SchemaDoc {
    let mut schema = schema_type("string");
    schema
        .set_extra("enum", words(values))
        .expect("enum is editable");
    schema
}

/// The listing is a single object with every page's fields. The route reader enforces
/// which fields and enum values a page takes.
fn route_schema() -> SchemaDoc {
    let pages = Page::ALL.into_iter().filter(|page| *page != Page::Roster);
    let mut schema = schema_type("object");
    schema
        .set_extra("additionalProperties", false)
        .expect("additionalProperties is editable");
    let mut page_property = enum_schema(pages.clone().map(Page::name));
    page_property.set_description(Some("The page."));
    schema.insert_property("page", page_property, true);

    let mut choices = BTreeMap::<&str, Vec<&str>>::new();
    for page in pages {
        for (name, kind) in page.fields() {
            let property = match kind {
                Kind::Identifier | Kind::Text => schema_type("string"),
                Kind::States | Kind::OneOf(_) if *name == "state" => {
                    let mut state = SchemaDoc::new();
                    state
                        .set_extra("type", words(["array", "string"]))
                        .expect("type is editable");
                    state.set_items(enum_schema(STATES));
                    state.set_description(Some("Missions: a list of board states; Runs: one."));
                    state
                }
                Kind::States | Kind::List => {
                    let mut list = schema_type("array");
                    list.set_items(schema_type("string"));
                    list
                }
                Kind::OneOf(values) => {
                    let all = choices.entry(name).or_default();
                    for value in *values {
                        if !all.contains(value) {
                            all.push(value);
                        }
                    }
                    continue;
                }
            };
            if schema.property(name).is_none() {
                schema.insert_property(name, property, false);
            }
        }
    }
    for (name, values) in choices {
        schema.insert_property(name, enum_schema(values), false);
    }
    schema
}

/// The link form and every page with its fields, for Moneypenny.
pub(crate) fn describe() -> String {
    let pages = Page::ALL
        .into_iter()
        .filter(|page| *page != Page::Roster)
        .map(|page| {
            let fields = page
                .fields()
                .iter()
                .map(|(name, kind)| match kind {
                    Kind::Identifier | Kind::Text => (*name).to_owned(),
                    Kind::States => format!("{name}: board states, comma-separated"),
                    Kind::List => format!("{name}: identifiers, comma-separated"),
                    Kind::OneOf(words) if words.iter().eq(STATES.iter()) => {
                        format!("{name}: one board state")
                    }
                    Kind::OneOf(words) => format!("{name}: {}", words.join("|")),
                })
                .collect::<Vec<_>>();
            if fields.is_empty() {
                page.name().to_owned()
            } else {
                format!("{} ({})", page.name(), fields.join(", "))
            }
        })
        .collect::<Vec<_>>();
    format!(
        "An app page link is app:/<page>?key=value&..., each value percent-encoded, every key \
         optional: {}. mission_id and subtree (true: the Operation and every Operation under it) need \
         operation_id, theater_id needs station_id, and audit takes operation_id or station_id. \
         Board states: {}. Example: \
         [failed Missions of G](app:/missions?operation_id=G&state=failed).",
        pages.join("; "),
        STATES.join(", ")
    )
}

/// Percent-encodes every byte but the unreserved characters of RFC 3986, section 2.3.
fn encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// Decodes `%XX` sequences; everything else is taken as written. `+` is not a space.
/// The page a write tool's request changes, as a route: where the person looks to see it.
/// `None` for a request that changes no page of the app (a shared repository, a Cable, a
/// memory file) and for one this does not know.
pub(crate) fn opens(tool: &str, call: &Call) -> Option<Route> {
    let path = call.path.split('?').next()?;
    let parts: Vec<String> = path
        .trim_start_matches('/')
        .split('/')
        .map(|part| decode("path", part))
        .collect::<Result<_, _>>()
        .ok()?;
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let text = |name: &'static str, value: &str| (name, Field::Text(value.to_owned()));
    let (page, fields) = match (tool, parts.as_slice()) {
        ("propose_roster_edit" | "propose_roster_removal", ["v1", "user", "roster", kind, key]) => {
            match *kind {
                "operations" => (
                    Page::Operations,
                    vec![text("operation_id", key), text("tab", "configuration")],
                ),
                "agents" => (
                    Page::Agents,
                    vec![text("agent", key), text("tab", "configuration")],
                ),
                "roles" => (
                    Page::Agents,
                    vec![text("section", "role_configuration"), text("key", key)],
                ),
                "covers" => (
                    Page::SystemSettings,
                    vec![text("section", "covers"), text("key", key)],
                ),
                "assistant" => (
                    Page::SystemSettings,
                    vec![text("section", "assistant"), text("key", key)],
                ),
                _ => return None,
            }
        }
        (
            "propose_class_authorization",
            [
                "v1",
                "user",
                "operations",
                operation,
                "class-authorizations",
            ],
        ) => (
            Page::GreenInk,
            vec![text("tab", "classes"), text("operation_id", operation)],
        ),
        (
            "propose_held_brief_decision",
            ["v1", "user", "operations", operation, "held-briefs", key, _],
        ) => (
            Page::Briefings,
            vec![
                text("tab", "held"),
                text("operation_id", operation),
                text("item_id", key),
            ],
        ),
        (
            "propose_mission_proposal_decision",
            [
                "v1",
                "user",
                "operations",
                operation,
                "mission-proposals",
                proposal,
                _,
            ],
        ) => (
            Page::Briefings,
            vec![
                text("tab", "proposals"),
                text("operation_id", operation),
                text("item_id", proposal),
            ],
        ),
        (
            "propose_issue_link" | "propose_issue_comment" | "propose_issue_update",
            [
                "v1",
                "user",
                "operations",
                operation,
                "missions",
                mission,
                "issues",
                ..,
            ],
        ) => (
            Page::Missions,
            vec![text("operation_id", operation), text("mission_id", mission)],
        ),
        ("propose_issue_create", ["v1", "user", "operations", operation, "issues"]) => (
            Page::Briefings,
            vec![text("tab", "proposals"), text("operation_id", operation)],
        ),
        (
            "propose_issue_proposal_decision",
            [
                "v1",
                "user",
                "operations",
                operation,
                "issue-proposals",
                proposal,
                _,
            ],
        ) => (
            Page::Briefings,
            vec![
                text("tab", "proposals"),
                text("operation_id", operation),
                text("item_id", proposal),
            ],
        ),
        ("propose_mission", ["v1", "user", "operations", operation, "missions"]) => (
            Page::Missions,
            vec![
                text("operation_id", operation),
                ("state", Field::States(vec!["queued".to_owned()])),
            ],
        ),
        (
            "propose_mission_control",
            [
                "v1",
                "user",
                "operations",
                operation,
                "missions",
                mission,
                "actions",
            ],
        ) => (
            Page::Missions,
            vec![text("operation_id", operation), text("mission_id", mission)],
        ),
        ("propose_charge_wake" | "propose_charge_change", ["v1", "user", "charges", scope, _]) => {
            (Page::Charges, vec![charge_scope(scope)])
        }
        ("propose_station_settings", ["v1", "user", "stations", station, "settings"]) => (
            Page::Stations,
            vec![text("station_id", station), text("tab", "settings")],
        ),
        ("propose_station_pairing", ["v1", "user", "stations", "pairing", ..]) => {
            let station = call
                .path
                .split_once('?')
                .and_then(|(_, query)| {
                    query
                        .split('&')
                        .find_map(|pair| pair.strip_prefix("station="))
                })
                .map(|value| decode("station_id", value))
                .transpose()
                .ok()?;
            let mut fields = Vec::new();
            if let Some(station) = &station {
                fields.push(text("station_id", station));
            }
            fields.push(text("tab", "pairing"));
            (Page::Stations, fields)
        }
        ("propose_access_change", ["v1", "user", "access", change, ..]) => {
            (Page::Access, vec![text("tab", access_tab(change))])
        }
        (
            "propose_access_change",
            ["v1", "user", "operations", operation, "access", change, ..],
        ) => (
            Page::Access,
            vec![
                text("tab", access_tab(change)),
                text("operation_id", operation),
            ],
        ),
        ("propose_account_change", ["v1", "user", "accounts", ..]) => {
            (Page::Access, vec![text("tab", "accounts")])
        }
        ("propose_agent_change", ["v1", "user", "operations", operation, "agent-roles", role]) => (
            Page::Agents,
            vec![
                text("tab", "roles"),
                text("operation_id", operation),
                text("role", role),
            ],
        ),
        (
            "propose_agent_change",
            [
                "v1",
                "user",
                "operations",
                operation,
                "agents" | "quarantine",
                agent,
                ..,
            ],
        ) => (
            Page::Agents,
            vec![text("operation_id", operation), text("agent", agent)],
        ),
        (
            "propose_class_authorization_revoke",
            [
                "v1",
                "user",
                "operations",
                operation,
                "class-authorizations",
                _,
            ],
        ) => (
            Page::GreenInk,
            vec![text("tab", "classes"), text("operation_id", operation)],
        ),
        ("propose_compartment_change", ["v1", "user", "compartments", id, ..]) => {
            (Page::Compartments, vec![text("compartment_id", id)])
        }
        (
            "propose_green_ink",
            [
                "v1",
                "user",
                "operations",
                operation,
                "green-ink",
                request,
                _,
            ],
        ) => (
            Page::GreenInk,
            vec![text("operation_id", operation), text("request_id", request)],
        ),
        ("propose_library_approval", ["v1", "user", "stations", station, ..]) => (
            Page::Stations,
            vec![text("station_id", station), text("tab", "overview")],
        ),
        ("propose_mission_backfill", ["v1", "user", "operations", operation, ..]) => {
            (Page::Missions, vec![text("operation_id", operation)])
        }
        ("propose_mission_delete", ["v1", "user", "operations", operation, "missions", ..]) => {
            (Page::Missions, vec![text("operation_id", operation)])
        }
        ("propose_mcp_tools", ["v1", "user", "mcp", name, "tools"]) => {
            (Page::McpServers, vec![text("key", name)])
        }
        (
            "propose_mission_decision",
            [
                "v1",
                "user",
                "operations",
                operation,
                "missions",
                mission,
                ..,
            ],
        ) => (
            Page::Missions,
            vec![text("operation_id", operation), text("mission_id", mission)],
        ),
        ("propose_pool_change", ["v1", "user", "operations", operation, "pools", ..]) => {
            (Page::Pools, vec![text("operation_id", operation)])
        }
        ("propose_pool_change", ["v1", "user", "assistant", "pools", ..]) => {
            (Page::Pools, Vec::new())
        }
        ("propose_report_change", ["v1", "reports", "clearances", ..]) => {
            (Page::Reports, Vec::new())
        }
        ("propose_report_change", ["v1", "reports", report, ..]) => {
            (Page::Reports, vec![text("report_id", report)])
        }
        ("propose_resources_apply", ["v1", "user", "resources", "apply"]) => {
            (Page::SystemSettings, Vec::new())
        }
        ("propose_sleeper", ["v1", "user", "operations", operation, "sleepers", name, _]) => (
            Page::Sleepers,
            vec![text("operation_id", operation), text("sleeper", name)],
        ),
        _ => return None,
    };
    Route::at(page, fields, Limits::default()).ok()
}

/// The field of the Charges page that names the charge `scope`: an Operation's, a Station's, or
/// M's own.
pub(crate) fn charge_scope(scope: &str) -> (&'static str, Field) {
    match scope.split_once(':') {
        Some(("operation", id)) => ("operation_id", Field::Text(id.to_owned())),
        Some(("station", id)) => ("station_id", Field::Text(id.to_owned())),
        _ => ("charge", Field::Text("m".to_owned())),
    }
}

/// The tab of the access page that shows a change of `part` of a policy; the delegation cap
/// is on the roles tab.
fn access_tab(part: &str) -> &'static str {
    if part == "rules" { "rules" } else { "roles" }
}

fn decode(name: &str, text: &str) -> Result<String, String> {
    let refused = || format!("{name} is not percent-encoded UTF-8");
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = bytes
                .get(at + 1..at + 3)
                .and_then(|hex| std::str::from_utf8(hex).ok())
                .filter(|hex| hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
                .ok_or_else(refused)?;
            decoded.push(u8::from_str_radix(hex, 16).map_err(|_| refused())?);
            at += 3;
        } else {
            decoded.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(decoded).map_err(|_| refused())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Valid routes in both forms and invalid ones with their reason; the app's route tests
    /// read the same file.
    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../../clients/outer-office/test/fixtures/assistant_routes.json"
        ))
        .unwrap()
    }

    #[test]
    fn missions_routes_show_the_fixture_missions_the_app_shows() {
        let fixture = fixture();
        let missions = fixture["missions"]["board"].as_array().unwrap();
        for case in fixture["missions"]["cases"].as_array().unwrap() {
            let route = Route::from_json(&case["route"], Limits::default()).unwrap();
            let shown: Vec<&str> = missions
                .iter()
                .filter(|mission| route.shows_mission(mission))
                .map(|mission| mission["mission_id"].as_str().unwrap())
                .collect();
            let expected: Vec<&str> = case["shows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|id| id.as_str().unwrap())
                .collect();
            assert_eq!(shown, expected, "{}", case["route"]);
        }
        let other = Route::from_json(&json!({"page": "runs"}), Limits::default()).unwrap();
        assert!(
            !other.shows_mission(&missions[0]),
            "only a Missions route shows Missions"
        );
    }

    #[test]
    fn routes_of_the_fixture_round_trip_between_both_forms() {
        let fixture = fixture();
        let valid = fixture["valid"].as_array().unwrap();
        for page in Page::ALL {
            assert!(
                valid.iter().any(|case| case["json"]["page"] == page.name()),
                "missing fixture for {}",
                page.name(),
            );
        }
        for case in valid {
            let from_json = Route::from_json(&case["json"], Limits::default())
                .unwrap_or_else(|reason| panic!("{}: {reason}", case["json"]));
            let uri = case["uri"].as_str().unwrap();
            assert_eq!(from_json.to_uri(), uri);
            let from_uri = Route::parse_uri(uri, Limits::default())
                .unwrap_or_else(|reason| panic!("{uri}: {reason}"));
            assert_eq!(from_uri, from_json, "{uri}");
            assert_eq!(from_uri.to_json(), case["json"], "{uri}");
        }
    }

    #[test]
    fn the_tabs_of_each_hub_are_the_fixtures_the_app_reads_too() {
        let fixture = fixture();
        let hubs = fixture["hub_tabs"].as_object().unwrap();
        assert!(!hubs.is_empty());
        for (page, tabs) in hubs {
            let page = Page::named(page).unwrap();
            let Some((_, Kind::OneOf(words))) =
                page.fields().iter().find(|(name, _)| *name == "tab")
            else {
                panic!("{} has no tab field", page.name());
            };
            let expected: Vec<&str> = tabs
                .as_array()
                .unwrap()
                .iter()
                .map(|tab| tab.as_str().unwrap())
                .collect();
            assert_eq!(*words, expected, "{}", page.name());
        }
    }

    #[test]
    fn routes_of_the_fixture_that_are_invalid_are_refused_with_their_reason() {
        let fixture = fixture();
        let invalid = fixture["invalid"].as_array().unwrap();
        assert!(!invalid.is_empty());
        for case in invalid {
            let refused = match (case.get("json"), case.get("uri")) {
                (Some(json), None) => Route::from_json(json, Limits::default()).unwrap_err(),
                (None, Some(uri)) => {
                    Route::parse_uri(uri.as_str().unwrap(), Limits::default()).unwrap_err()
                }
                _ => panic!("a case has json or uri: {case}"),
            };
            let reason = case["reason"].as_str().unwrap();
            assert_eq!(refused, reason, "{case}");
        }
    }

    #[test]
    fn routes_accept_fields_in_any_order_and_write_them_in_the_page_order() {
        let route = Route::parse_uri(
            "app:/missions?state=failed,done&operation_id=G",
            Limits::default(),
        )
        .unwrap();
        assert_eq!(
            route.to_uri(),
            "app:/missions?operation_id=G&state=failed,done"
        );
    }

    #[test]
    fn routes_percent_encode_what_is_not_unreserved() {
        let route = Route::from_json(
            &json!({"page": "missions", "text": "a&b=c, d)é", "operation_id": "G/1"}),
            Limits::default(),
        )
        .unwrap();
        let uri = route.to_uri();
        assert_eq!(
            uri,
            "app:/missions?operation_id=G%2F1&text=a%26b%3Dc%2C%20d%29%C3%A9"
        );
        assert_eq!(Route::parse_uri(&uri, Limits::default()).unwrap(), route);
        assert_eq!(
            Route::parse_uri("app:/missions?text=a+b", Limits::default())
                .unwrap()
                .to_json()["text"],
            "a+b",
            "a plus sign is itself"
        );
    }

    /// Every write tool's request and the page it opens, as the link and the JSON route; the
    /// file holds what `opens` answered before routes were built from typed fields.
    #[test]
    fn a_write_tool_opens_the_page_the_fixture_records() {
        let long = "x".repeat(600);
        let long_path = format!("/v1/user/operations/{long}/missions");
        let cases: Vec<(&str, String)> = [
            ("propose_roster_edit", "/v1/user/roster/operations/G"),
            ("propose_roster_removal", "/v1/user/roster/operations/a%26b"),
            ("propose_roster_edit", "/v1/user/roster/agents/007"),
            ("propose_roster_edit", "/v1/user/roster/roles/case-officer"),
            ("propose_roster_edit", "/v1/user/roster/covers/c1"),
            ("propose_roster_edit", "/v1/user/roster/assistant/the_one"),
            ("propose_roster_edit", "/v1/user/roster/nothing/x"),
            (
                "propose_class_authorization",
                "/v1/user/operations/G/class-authorizations",
            ),
            (
                "propose_held_brief_decision",
                "/v1/user/operations/G/held-briefs/K1/approve",
            ),
            (
                "propose_mission_proposal_decision",
                "/v1/user/operations/G/mission-proposals/P1/accept",
            ),
            (
                "propose_issue_link",
                "/v1/user/operations/G/missions/M1/issues/links",
            ),
            (
                "propose_issue_comment",
                "/v1/user/operations/G/missions/M1/issues/1/comments",
            ),
            (
                "propose_issue_update",
                "/v1/user/operations/G/missions/M1/issues/1",
            ),
            ("propose_issue_create", "/v1/user/operations/G/issues"),
            (
                "propose_issue_proposal_decision",
                "/v1/user/operations/G/issue-proposals/P2/reject",
            ),
            ("propose_mission", "/v1/user/operations/G/missions"),
            (
                "propose_mission_control",
                "/v1/user/operations/G/missions/M1/actions",
            ),
            ("propose_charge_wake", "/v1/user/charges/operation%3AG/wake"),
            ("propose_charge_change", "/v1/user/charges/station%3AS1/x"),
            ("propose_charge_change", "/v1/user/charges/m/x"),
            ("propose_station_settings", "/v1/user/stations/S1/settings"),
            (
                "propose_station_pairing",
                "/v1/user/stations/pairing/code?station=S1",
            ),
            ("propose_station_pairing", "/v1/user/stations/pairing/code"),
            (
                "propose_station_pairing",
                "/v1/user/stations/pairing/code?station=%ZZ",
            ),
            ("propose_access_change", "/v1/user/access/rules/0"),
            ("propose_access_change", "/v1/user/access/limits"),
            (
                "propose_access_change",
                "/v1/user/operations/G/access/rules/1",
            ),
            (
                "propose_access_change",
                "/v1/user/operations/G/access/roles/viewer",
            ),
            ("propose_account_change", "/v1/user/accounts/007"),
            (
                "propose_agent_change",
                "/v1/user/operations/G/agent-roles/lead",
            ),
            (
                "propose_agent_change",
                "/v1/user/operations/G/agents/007/pause",
            ),
            (
                "propose_agent_change",
                "/v1/user/operations/G/quarantine/007",
            ),
            (
                "propose_class_authorization_revoke",
                "/v1/user/operations/G/class-authorizations/c1",
            ),
            (
                "propose_compartment_change",
                "/v1/user/compartments/KESTREL/members",
            ),
            (
                "propose_green_ink",
                "/v1/user/operations/G/green-ink/R1/answer",
            ),
            (
                "propose_library_approval",
                "/v1/user/stations/S1/libraries/x",
            ),
            ("propose_mission_backfill", "/v1/user/operations/G/backfill"),
            (
                "propose_mission_delete",
                "/v1/user/operations/G/missions/M1",
            ),
            ("propose_mcp_tools", "/v1/user/mcp/files/tools"),
            (
                "propose_mission_decision",
                "/v1/user/operations/G/missions/M1/verdict",
            ),
            ("propose_pool_change", "/v1/user/operations/G/pools/p1"),
            ("propose_pool_change", "/v1/user/assistant/pools/p1"),
            ("propose_report_change", "/v1/reports/clearances/c1"),
            ("propose_report_change", "/v1/reports/R1/read"),
            ("propose_resources_apply", "/v1/user/resources/apply"),
            ("propose_sleeper", "/v1/user/operations/G/sleepers/nap/wake"),
            ("propose_mission", "/v1/user/operations/G%2F1/missions"),
            ("propose_mission", "/v1/user/operations/G%ZZ/missions"),
            ("propose_something_else", "/v1/user/operations/G/missions"),
        ]
        .into_iter()
        .map(|(tool, path)| (tool, path.to_owned()))
        .chain([("propose_mission", long_path)])
        .collect();
        let mut lines = String::new();
        for (tool, path) in cases {
            let call = Call {
                method: axum::http::Method::POST,
                path: path.clone(),
                body: None,
            };
            let path: String = path.chars().take(60).collect();
            match opens(tool, &call) {
                Some(route) => {
                    lines.push_str(&format!(
                        "{tool} {path} => {} {}\n",
                        route.to_uri(),
                        route.to_json()
                    ));
                }
                None => lines.push_str(&format!("{tool} {path} => none\n")),
            }
        }
        assert_eq!(
            lines,
            include_str!("../../tests/fixtures/opens_routes.txt"),
            "{lines}"
        );
    }

    #[test]
    fn the_text_limit_is_a_setting() {
        let text = "a".repeat(200);
        let route = serde_json::json!({"page": "missions", "text": text});
        assert_eq!(
            Route::from_json(&route, Limits::default()).unwrap_err(),
            "text is 1 to 128 bytes without control or invisible characters"
        );
        assert!(Route::from_json(&route, Limits { text_bytes: 200 }).is_ok());
        assert_eq!(
            Route::parse_uri("app:/missions?text=abcde", Limits { text_bytes: 4 }).unwrap_err(),
            "text is 1 to 4 bytes without control or invisible characters"
        );
    }
}
