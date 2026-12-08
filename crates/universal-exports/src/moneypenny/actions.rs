//! Moneypenny's write tools: she proposes, the person confirms.
//!
//! A write tool never changes anything. It checks the input, checks that the person may do
//! the thing at all (so a person without the permission gets no proposal), and records a
//! proposal: the exact request, a summary and what it changes. The app shows it with
//! Confirm and Cancel. Only a confirm from the signed-in run the proposal was made in
//! runs it, through the same route and authorization as the app's own request, after an
//! audit record (`moneypenny.confirmed`) names the person, the conversation and the
//! proposal. Moneypenny reads untrusted text, so nothing she reads can act on its own.
//!
//! Irreversible steps keep green ink: she can only propose the person's decision
//! (`propose_green_ink`); the person's Confirm is the signature, made as theirs.

use std::collections::BTreeMap;

use ai6::wire::OpaqueJson;
use axum::http::Method;
use coqui_acp_api::mcp::{ToolCall, ToolInfo};
use guatiao::schema::SchemaDoc;
use guatiao::value::types::{Map as HeldMap, Value as Held};
use guatiao::{FromValue, Schema};
use serde::Serialize;
use serde_json::Map;
#[cfg(test)]
use serde_json::Value;

use super::mcp::{self, ToolInteger};
use super::tools::{Call, Outcome, RosterKind, checked_id, checked_optional_id, encode, need};

/// Where the permission a write needs is checked.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Scope {
    /// `operation:<id>`, recorded as the audit record's Operation.
    Operation(String),
    /// Another resource (`config:roster`, `station:<id>`), recorded as the audit resource.
    Resource(String),
}

impl Scope {
    pub(crate) fn resource(&self) -> String {
        match self {
            Self::Operation(operation) => crate::tree::operation_resource(operation),
            Self::Resource(resource) => resource.clone(),
        }
    }
}

/// What a write tool would do.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Draft {
    pub(crate) call: Call,
    pub(crate) scope: Scope,
    /// The action the person needs on the scope.
    pub(crate) action: &'static str,
    pub(crate) summary: String,
}

/// The [`Draft::action`] of a change the route lets a person make of their own, such as revoking
/// their own key: no permission is checked when it is proposed, and the route decides when it is
/// confirmed. The app shows it as such, never as an empty permission.
pub(crate) const ROUTE_DECIDES: &str = "route.decides";

/// What a proposal rests on when she makes it: the read tools she called this turn.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Evidence {
    pub(crate) read: Vec<super::store::ReadCall>,
}

/// A proposal and where it stands.
#[derive(Debug, Clone)]
pub(crate) struct Proposal {
    pub(crate) id: String,
    pub(crate) tool: &'static str,
    pub(crate) draft: Draft,
    /// `pending`, `confirming`, `done`, `held` (the route answered and applied nothing),
    /// `failed`, `cancelled` or `expired`.
    pub(crate) status: &'static str,
    pub(crate) created_at: f64,
    /// SHA-256 of the access token of the run it was proposed in.
    pub(crate) run: String,
    pub(crate) result: Option<String>,
    /// The Mission a confirmed `propose_mission` queued, as a Missions route: the receipt
    /// that reopens it. Set only from the answer of the request the person confirmed.
    pub(crate) receipt: Option<OpaqueJson>,
    /// A commit a Station makes once the person confirms, in place of `draft.call`, which then
    /// only describes it.
    pub(crate) work: Option<ai6::AssistantCommit>,
    /// For a Cable Moneypenny asked to send: the Station holding it, which sends it once
    /// confirmed. Such a proposal is not a gateway request.
    pub(crate) cable: Option<CableHold>,
    /// For a Cable a person's own agent asked to send: exactly what the person was shown. The
    /// gateway sends it through the Registry's relay once they confirm; no Station holds it.
    pub(crate) own_cable: Option<OwnCable>,
    /// What she had read when she made it.
    pub(crate) evidence: Evidence,
    /// What the person was shown that must still hold when they confirm.
    pub(crate) guard: Option<Guard>,
}

/// What the person was shown of a request that confirming acts on, which must be the same when
/// they confirm: a digest of it, taken when it was proposed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Guard {
    /// A green ink request: its Operation, its ID and the digest of what the gateway said of it.
    GreenInk {
        operation: String,
        request: String,
        digest: String,
    },
}

/// Where a Cable waiting for the person's confirmation is held.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CableHold {
    /// The Station desk's ID for it.
    pub(crate) held_id: String,
    /// SHA-256 of the request, as the Station reported it.
    pub(crate) digest: String,
    /// The Station whose desk holds it.
    pub(crate) station: String,
}

/// A Cable a person's own agent proposed, as the person saw it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OwnCable {
    pub(crate) operation: String,
    pub(crate) scope: ai6::CableScope,
    /// The Agent, Station, Theater or channel the scope names; none for `global`.
    pub(crate) target: Option<String>,
    pub(crate) body: String,
    pub(crate) ttl_seconds: Option<u64>,
}

/// The write tool that proposes writing one file of a shared repository.
pub(crate) const SHARED_CHANGE: &str = ai6::ASSISTANT_SHARED_CHANGE_TOOL;

pub(crate) const SHARED_CHANGE_DESCRIPTION: &str = "Propose writing one file of a repository the person's directory group shares (shared/<group>/ \
     in your workspace, or shared/org/), committed under the person's name. Nothing changes \
     until the person confirms it in the app, unless the deployment lets that group's changes \
     through at once. Refused when the person is not in the group.";

/// The input of [`SHARED_CHANGE`].
#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
pub(crate) struct SharedChange {
    /// The directory group whose repository it is, or "org".
    pub(crate) group: String,
    /// The file, relative to the repository's root (docs/on-call.md).
    pub(crate) path: String,
    /// The file's whole new text.
    pub(crate) content: String,
    /// The commit's subject: what changes and why.
    pub(crate) message: String,
}

/// The listing of [`SHARED_CHANGE`].
pub(crate) fn shared_change_listing() -> ToolInfo {
    mcp::taking::<SharedChange>(SHARED_CHANGE, SHARED_CHANGE_DESCRIPTION, false, Some(false))
}

/// Checks [`SHARED_CHANGE`]'s input: the arguments, no hidden character, a repository path, at
/// most `[assistant.limits] change_bytes` of text and a one-line subject of 1 to
/// `[assistant.gateway] change_message_chars` characters.
pub(crate) fn shared_change(
    call: &ToolCall,
    limits: &ai6::AssistantLimits,
    gateway: &ai6::AssistantGatewayLimits,
) -> Result<SharedChange, Outcome> {
    let invalid = |problem: String| Outcome::error(format!("INVALID_INPUT: {problem}"));
    let change = mcp::arguments::<SharedChange>(call).map_err(invalid)?;
    check_hidden_call(call).map_err(invalid)?;
    let (group, path, content, message) = (
        change.group.as_str(),
        change.path.as_str(),
        change.content.as_str(),
        change.message.as_str(),
    );
    if !ai6::directorates::m::assistant::file_safe(group) {
        return Err(invalid(format!("{group:?} is not a group")));
    }
    if !ai6::directorates::section_00::assistant::repository_path(path) {
        return Err(invalid(format!(
            "{path:?} is not a file path inside a repository"
        )));
    }
    if !limits.change_bytes.allows(content.len()) {
        return Err(invalid(format!(
            "content is longer than {} bytes",
            limits.change_bytes
        )));
    }
    let chars = gateway.change_message_chars;
    if message.trim().is_empty() || !chars.allows(message.chars().count()) || message.contains('\n')
    {
        return Err(invalid(format!(
            "message is one line of 1 to {chars} characters"
        )));
    }
    Ok(change)
}

impl Proposal {
    /// What the person needs for it: the action on the resource, or, for a change the route
    /// decides, `route_decides` and no action.
    fn needs(&self) -> ai6::wire::assistant_events::ProposalAuthority {
        use ai6::wire::assistant_events::ProposalAuthority;
        let on = self.draft.scope.resource();
        if self.draft.action == ROUTE_DECIDES {
            ProposalAuthority::route(on)
        } else {
            ProposalAuthority::action(self.draft.action.to_owned(), on)
        }
    }

    /// The request, status, evidence and destination shown with a proposal.
    pub(crate) fn shown(&self) -> ai6::wire::assistant_events::ProposalCard {
        use ai6::wire::assistant_events::{ProposalCard, ProposedRequest};
        let receipt = self.receipt.as_ref().and_then(|receipt| {
            super::routes::Route::from_opaque(receipt, super::routes::Limits::default()).ok()
        });
        let opens = receipt
            .as_ref()
            .map(super::routes::Route::to_uri)
            .or_else(|| {
                super::routes::opens(self.tool, &self.draft.call).map(|route| route.to_uri())
            });
        ProposalCard {
            id: self.id.clone(),
            tool: self.tool.to_owned(),
            summary: self.draft.summary.clone(),
            request: ProposedRequest {
                method: self.draft.call.method.as_str().to_owned(),
                path: self.draft.call.path.clone(),
                body: self.draft.call.body.clone(),
            },
            needs: self.needs(),
            status: self.status.to_owned(),
            result: self.result.clone(),
            read: self.evidence.read.clone(),
            receipt: receipt.map(|route| route.view()),
            opens,
        }
    }
}

/// A write tool as Moneypenny sees it.
pub(crate) struct WriteTool {
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    listing: fn(&Self) -> ToolInfo,
    plan: fn(&ToolCall, &str) -> Result<Planned, String>,
}

/// What to read as the person before presenting a draft.
#[derive(Default)]
pub(crate) enum Preview {
    #[default]
    None,
    Apply {
        records: usize,
    },
    Library,
    GreenInk(GreenInkPreview),
    Key(String),
    Preferences,
    Link(String),
    Report {
        id: String,
        change: more::ReportChange,
    },
    AgentRole {
        operation: String,
        role: String,
    },
    Compartment(String),
}

pub(crate) struct GreenInkPreview {
    operation: String,
    request: String,
    change: more::GreenInkDecision,
    option: Option<String>,
    expires_in_secs: Option<u64>,
}

pub(crate) struct Planned {
    pub(crate) draft: Draft,
    pub(crate) preview: Preview,
    assistant: Vec<ai6::AssistantSettings>,
}

impl From<Draft> for Planned {
    fn from(draft: Draft) -> Self {
        Self {
            draft,
            preview: Preview::None,
            assistant: Vec::new(),
        }
    }
}

impl From<(Draft, Preview)> for Planned {
    fn from((draft, preview): (Draft, Preview)) -> Self {
        Self {
            preview,
            ..Self::from(draft)
        }
    }
}

impl Planned {
    pub(crate) fn edits_assistant(&self) -> bool {
        !self.assistant.is_empty()
    }

    pub(crate) fn compare_settings(
        &mut self,
        current: Option<&ai6::AssistantSettings>,
    ) -> Result<(), Outcome> {
        if self.edits_assistant() {
            let current = current.ok_or_else(|| {
                Outcome::error(
                    "Nothing was proposed: the settings in force could not be read, so what \
                     this changes could not be shown.",
                )
            })?;
            let changes: Vec<_> = self
                .assistant
                .iter()
                .flat_map(|next| next.changes_from(current))
                .collect();
            if !changes.is_empty() {
                self.draft
                    .summary
                    .push_str(&format!(". Weakens: {}", changes.join("; ")));
            }
        }
        Ok(())
    }
}

impl WriteTool {
    pub(crate) fn listing(&self) -> ToolInfo {
        (self.listing)(self)
    }

    #[cfg(test)]
    fn schema(&self) -> Value {
        serde_json::to_value(self.listing().input_schema).expect("a tool schema is JSON")
    }

    pub(crate) fn plan(&self, call: &ToolCall, proposal: &str) -> Result<Planned, Outcome> {
        check_hidden_call(call).map_err(Outcome::invalid_input)?;
        (self.plan)(call, proposal).map_err(Outcome::invalid_input)
    }

    #[cfg(test)]
    pub(crate) fn draft(
        &self,
        input: &Value,
        proposal_id: &str,
        current: Option<&ai6::AssistantSettings>,
    ) -> Result<Draft, Outcome> {
        let call = mcp::call_with(self.name, input).map_err(Outcome::invalid_input)?;
        let mut planned = self.plan(&call, proposal_id)?;
        planned.compare_settings(current)?;
        Ok(planned.draft)
    }
}

/// Refuses text holding characters that render as nothing (direction controls, zero-width
/// characters, tags, selectors, fillers, as AI6's vetting counts them): a person confirming
/// a proposal must see every character of what runs.
pub(crate) fn hidden_characters(value: &impl Serialize, at: &str) -> Result<(), String> {
    let mut written = OpaqueJson::capture(value).map_err(|error| error.to_string())?;
    let hidden = std::cell::Cell::new(None);
    // Every text of the value, and every key of its objects.
    written.rewrite_strings(&|text| {
        if hidden.get().is_none() {
            hidden.set(
                text.chars()
                    .find(|&ch| ai6::directorates::m::vetting::is_invisible(ch)),
            );
        }
        text.to_owned()
    });
    match hidden.get() {
        Some(character) => Err(format!(
            "{at} holds a hidden character (U+{:04X}); write it without one",
            u32::from(character)
        )),
        None => Ok(()),
    }
}

fn check_hidden_call(call: &ToolCall) -> Result<(), String> {
    mcp::check_hidden_text(call)?;
    let Some(value) = &call.arguments else {
        return Ok(());
    };
    // The text visitor scans values. Open body keys must also be visible on a proposal card.
    check_hidden_keys(value)
}

fn check_hidden_keys(value: &Held) -> Result<(), String> {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        if let Ok(map) = <&HeldMap>::try_from(value) {
            for entry in map.entries() {
                hidden_text(entry.key(), "input key")?;
                pending.push(entry.value());
            }
        } else if let Ok(list) = <&guatiao::List>::try_from(value) {
            pending.extend(list.iter());
        }
    }
    Ok(())
}

fn hidden_text(text: &str, at: &str) -> Result<(), String> {
    if let Some(character) = text
        .chars()
        .find(|&ch| ai6::directorates::m::vetting::is_invisible(ch))
    {
        return Err(format!(
            "{at} holds a hidden character (U+{:04X}); write it without one",
            u32::from(character)
        ));
    }
    Ok(())
}

fn post(path: String, body: Option<OpaqueJson>) -> Call {
    Call {
        method: Method::POST,
        path,
        body,
    }
}

/// The roster kinds she may propose a record of: what `propose_roster_edit` and
/// `propose_resources_apply` accept, and no other family the roster route serves.
pub(crate) const ROSTER_KINDS: [&str; 5] = ["operations", "agents", "roles", "covers", "assistant"];

/// The settings a `propose_roster_edit` of the `assistant` record sets, or why they are not
/// acceptable settings under the key `settings`.
fn assistant_record(
    key: &str,
    definition: &impl Serialize,
) -> Result<ai6::AssistantSettings, String> {
    if key != ai6::ConfigRecord::SINGLETON_KEY {
        return Err(format!(
            "the assistant record is keyed {:?}",
            ai6::ConfigRecord::SINGLETON_KEY
        ));
    }
    let definition =
        OpaqueJson::capture(definition).map_err(|error| format!("assistant: {error}"))?;
    let settings = ai6::read_written::<ai6::AssistantSettings>(&definition)
        .map_err(|reason| format!("assistant: {reason}"))?;
    settings.validate()?;
    Ok(settings)
}

/// Every write tool, sorted by name.
pub(crate) fn write_tools() -> &'static [&'static WriteTool] {
    static ALL: std::sync::LazyLock<Vec<&'static WriteTool>> = std::sync::LazyLock::new(|| {
        let mut all: Vec<&'static WriteTool> = WRITE_TOOLS.iter().chain(more::MORE).collect();
        all.sort_by_key(|tool| tool.name);
        all
    });
    &ALL
}

mod prepare;

pub(crate) use prepare::{prepare, recheck, resolve};

/// A string choice of fixed names, as a tool's argument and as the body the route reads.
macro_rules! choice {
    ($vis:vis $name:ident { $($(#[$attr:meta])* $variant:ident),+ $(,)? }) => {
        #[derive(Clone, Copy, FromValue, Schema, Serialize)]
        #[map(rename_all = "snake_case")]
        #[serde(rename_all = "snake_case")]
        $vis enum $name {
            $($(#[$attr])* $variant),+
        }
    };
}

/// The name a choice has on the wire.
trait Named: Serialize + Copy {
    fn as_str(self) -> String {
        OpaqueJson::capture(self)
            .and_then(OpaqueJson::decode::<String>)
            .expect("a choice is written as its name")
    }
}

impl<T: Serialize + Copy> Named for T {}

/// A write tool whose arguments are the struct `$args`: the listing and the checks come from
/// it, and a malformed argument names its member.
macro_rules! write_tool {
    ($name:literal, $description:expr, $args:ty, $plan:expr) => {
        write_tool!($name, $description, $args, |_| {}, $plan)
    };
    ($name:literal, $description:expr, $args:ty, $edit:expr, $plan:expr) => {
        write_tool!($name, $description, $args, $edit, $plan; arguments)
    };
    ($name:literal, $description:expr, $args:ty, $edit:expr, $plan:expr; $reader:ident) => {
        WriteTool {
            name: $name,
            description: $description,
            listing: |tool| mcp::taking_with::<$args>(tool.name, tool.description, false, Some(false), $edit),
            plan: |call, proposal| {
                let args = mcp::$reader::<$args>(call)?;
                plan_with($plan, &args, proposal)
            },
        }
    };
}

fn plan_with<A, T: Into<Planned>>(
    plan: impl FnOnce(&A, &str) -> Result<T, String>,
    args: &A,
    proposal: &str,
) -> Result<Planned, String> {
    plan(args, proposal).map(Into::into)
}

mod more;

/// A body the route reads, as the JSON a draft carries.
/// `value` captured as the body a draft forwards.
fn opaque(value: impl Serialize) -> OpaqueJson {
    OpaqueJson::capture(value).expect("a request body is written as JSON")
}

fn body_of<T: Serialize>(body: &T) -> Option<OpaqueJson> {
    Some(opaque(body))
}

/// `value` as the compact JSON a summary shows.
fn shown<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("a summary value is written as JSON")
}

choice!(AccessChange {
    SetRole,
    RemoveRole,
    SetRules,
    SetDelegable,
    SetChief,
});

/// One rule of the ordered access rule list.
#[derive(FromValue, Schema, Serialize)]
struct AccessRule {
    #[serde(skip_serializing_if = "Option::is_none")]
    subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    propagate: Option<bool>,
    /// Keys the rule lists do not name, forwarded as given.
    #[map(flatten)]
    #[serde(flatten)]
    extras: RuleExtras,
}

/// The keys of a rule item beyond `AccessRule`'s own, kept as given so the gateway's record
/// check still decides on a misspelled one.
#[derive(Default)]
struct RuleExtras(BTreeMap<String, OpaqueJson>);

impl RuleExtras {
    const NAMED: [&'static str; 4] = ["subject", "scope", "role", "propagate"];
}

impl FromValue for RuleExtras {
    const KINDS: guatiao::Kinds = guatiao::Kinds::MAP;

    fn from_value(value: &Held) -> Result<Self, guatiao::MapError> {
        let map = <&HeldMap>::try_from(value)
            .map_err(|_| guatiao::MapError::bad_value("an object".to_owned()))?;
        let mut extras = BTreeMap::new();
        for entry in map.entries() {
            if Self::NAMED.contains(&entry.key()) {
                continue;
            }
            let carried = OpaqueJson::capture(guatiao_serde::Serializable::new(
                entry.value(),
                guatiao_serde::Presentation::default(),
            ))
            .map_err(|why| guatiao::MapError::bad_value(why.to_string()))?;
            extras.insert(entry.key().to_owned(), carried);
        }
        Ok(Self(extras))
    }
}

impl Schema for RuleExtras {
    fn kind(alloc: guatiao::Alloc) -> guatiao::schema::KindBuilder {
        guatiao::schema::KindBuilder::map_in(alloc, Vec::new())
    }
}

impl Serialize for RuleExtras {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct AccessChangeArgs {
    /// An Operation, for its own policy; omit for the global one.
    operation_id: Option<String>,
    /// What to change.
    change: AccessChange,
    /// The revision the access tool showed.
    revision: String,
    /// The role, for set_role and remove_role.
    role: Option<String>,
    /// The role's actions, or the cap's, for set_role and set_delegable.
    actions: Option<Vec<String>>,
    /// What the role is for, for set_role.
    description: Option<String>,
    /// The whole chief list, for set_chief (global only).
    chief: Option<Vec<String>>,
    /// The whole ordered list.
    rules: Option<Vec<AccessRule>>,
}

#[derive(Serialize)]
struct RoleBody<'a> {
    actions: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
}

choice!(AccountChange {
    Create,
    Disable,
    Enable,
    SetGroups,
    ResetPassword,
});

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct AccountChangeArgs {
    /// The account name.
    name: String,
    /// What to do.
    change: AccountChange,
    /// The groups, for set_groups and create.
    groups: Option<Vec<String>>,
}

#[derive(Serialize)]
struct AccountBody<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    groups: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disabled: Option<bool>,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct ChargeWakeArgs {
    /// The charge: `m`, `operation:CODENAME` or `station:ID`, as charges lists it.
    scope: String,
}

#[derive(FromValue, Schema, Serialize)]
#[map(deny_unknown_fields)]
struct ClassAuthorizationArgs {
    #[serde(skip_serializing)]
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The kinds of step it approves.
    kinds: Vec<String>,
    /// Which targets, as a pattern.
    target_pattern: String,
    /// Agents it covers ("*" for every Agent).
    #[serde(serialize_with = "list_or_empty")]
    agents: Option<Vec<String>>,
    /// Roles it covers.
    #[serde(serialize_with = "list_or_empty")]
    roles: Option<Vec<String>>,
    /// How long it lasts.
    expires_in_secs: ToolInteger,
    /// How often it may be used.
    #[serde(skip_serializing_if = "Option::is_none")]
    max_uses: Option<ToolInteger>,
}

fn list_or_empty<S: serde::Serializer>(
    list: &Option<Vec<String>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    list.as_deref().unwrap_or_default().serialize(serializer)
}

choice!(HeldBriefDecision { Release, Refuse });

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct HeldBriefDecisionArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The held brief's key, as held_briefs lists it.
    key: String,
    decision: HeldBriefDecision,
    /// Why, for a refusal.
    reason: Option<String>,
}

#[derive(Serialize)]
struct ReasonBody<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct IssueCommentArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The Mission: its UID or any handle it had.
    mission_id: String,
    /// The linked issue, as TRACKER:ITEM.
    issue: String,
    /// The exact text to post.
    body: String,
}

#[derive(Serialize)]
struct CommentBody<'a> {
    body: &'a str,
}

#[derive(FromValue, Schema, Serialize)]
#[map(deny_unknown_fields)]
struct IssueCreateArgs {
    #[serde(skip_serializing)]
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The tracker instance to create it in.
    tracker: String,
    /// The title.
    title: String,
    /// The body, as Markdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    /// Labels to set.
    #[serde(skip_serializing_if = "Option::is_none")]
    labels: Option<Vec<String>>,
    /// The issue type, where the tracker has them.
    #[serde(skip_serializing_if = "Option::is_none")]
    issue_type: Option<String>,
    /// The priority, in the tracker's words.
    #[serde(skip_serializing_if = "Option::is_none")]
    priority: Option<String>,
    /// The linked issue it is a child of, as TRACKER:ITEM.
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
    /// The Mission to link it to.
    #[serde(skip_serializing_if = "Option::is_none")]
    mission: Option<String>,
}

choice!(IssueLinkDecision {
    Link,
    Accept,
    Unlink,
});

choice!(IssueRelation {
    Related,
    Child,
    Parent,
    Mirror,
});

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct IssueLinkArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The Mission: its UID or any handle it had.
    mission_id: String,
    /// The issue, as TRACKER:ITEM.
    issue: String,
    decision: IssueLinkDecision,
    relation: Option<IssueRelation>,
}

#[derive(Serialize)]
struct LinkBody<'a> {
    issue: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    relation: Option<IssueRelation>,
}

choice!(ProposalDecision { Approve, Reject });

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct IssueProposalDecisionArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The proposal, as issue_proposals lists it.
    proposal: String,
    decision: ProposalDecision,
    mark_ready: Option<bool>,
    /// Why, for a rejection.
    reason: Option<String>,
}

#[derive(Serialize)]
struct ApproveBody {
    mark_ready: bool,
}

#[derive(FromValue, Schema, Serialize)]
#[map(deny_unknown_fields)]
struct IssueUpdateArgs {
    #[serde(skip_serializing)]
    /// The Operation, as the board or profile names it.
    operation_id: String,
    #[serde(skip_serializing)]
    /// The Mission: its UID or any handle it had.
    mission_id: String,
    #[serde(skip_serializing)]
    /// The linked issue, as TRACKER:ITEM.
    issue: String,
    /// Labels to add.
    #[serde(skip_serializing_if = "Option::is_none")]
    add_labels: Option<Vec<String>>,
    /// Labels to remove.
    #[serde(skip_serializing_if = "Option::is_none")]
    remove_labels: Option<Vec<String>>,
    /// A workflow transition by name.
    #[serde(skip_serializing_if = "Option::is_none")]
    transition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    close: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reopen: Option<bool>,
    /// Assignees to add.
    #[serde(skip_serializing_if = "Option::is_none")]
    add_assignees: Option<Vec<String>>,
    /// Assignees to remove.
    #[serde(skip_serializing_if = "Option::is_none")]
    remove_assignees: Option<Vec<String>>,
}

#[derive(FromValue, Schema, Serialize)]
#[map(deny_unknown_fields)]
struct ProposeMissionArgs {
    #[serde(skip_serializing)]
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// A short title.
    title: String,
    /// The brief: what the Agent should do, in Markdown; cite an issue by its key (OPS-12, owner/repo#12) and a Mission by its ID.
    prompt: String,
    /// Only this Agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_id: Option<String>,
    /// The role the Mission needs.
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    /// Only these Stations.
    #[serde(skip_serializing_if = "Option::is_none")]
    stations: Option<Vec<String>>,
}

choice!(MissionAction {
    Cancel,
    Retry,
    Resume,
    Interrupt,
});

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct MissionControlArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The Mission: its UID or any handle it had.
    mission_id: String,
    action: MissionAction,
    /// Retry with this Agent.
    agent: Option<String>,
    /// Resume with this message.
    message: Option<String>,
}

#[derive(Serialize)]
struct ControlBody<'a> {
    action: MissionAction,
    idempotency_key: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<&'a str>,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct MissionProposalDecisionArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// As mission_proposals lists it.
    proposal_id: String,
    decision: ProposalDecision,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct RosterEditArgs {
    /// Which records; assistant is your own settings, one record keyed settings.
    kind: RosterKind,
    /// The record's key: Operation, codename, role, cover or assistant.
    key: String,
    /// The record's settings.
    definition: HeldMap,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct RosterRemovalArgs {
    /// Which records; assistant is your own settings, one record keyed settings.
    kind: RosterKind,
    /// The record's key.
    key: String,
}

#[derive(FromValue, Schema, Serialize)]
#[map(deny_unknown_fields)]
struct StationSettingsArgs {
    #[serde(skip_serializing)]
    /// The Station.
    station_id: String,
    /// 1 to 1,024.
    max_concurrent_missions: ToolInteger,
    #[serde(skip_serializing_if = "Option::is_none")]
    min_free_memory_mb: Option<ToolInteger>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_cpu_percent: Option<ToolInteger>,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct StationPairingArgs {
    /// The Station.
    station_id: String,
}

/// Marks each optional member of a list's items as omittable, not nullable, as the listing
/// always said.
fn plain_items(schema: &mut SchemaDoc, property: &str) {
    if let Some(items) = schema.property_mut(property).and_then(SchemaDoc::items_mut) {
        mcp::require_optional_members(items);
        items.remove_extra("additionalProperties");
    }
}

static WRITE_TOOLS: &[WriteTool] = &[
    write_tool!(
        "propose_access_change",
        "Propose one change of the access policy: set or remove a role, replace \
         the whole ordered rule list, set the delegation cap or the chief list (global only). \
         With operation_id it is that Operation's own policy, else the global \
         one. Name the revision you read with the access tool. The server \
         refuses what the person could not grant themselves, and a stale \
         revision. Nothing changes until the person confirms it in the app. \
         Needs access.manage.",
        AccessChangeArgs,
        |schema| plain_items(schema, "rules"),
        |input, _| {
            let revision = checked_id(&input.revision, "revision")?;
            let operation = checked_optional_id(input.operation_id.as_deref(), "operation_id")?;
            let base = match operation {
                Some(operation) => format!("/v1/user/operations/{}/access", encode(operation)),
                None => "/v1/user/access".to_owned(),
            };
            let query = format!("?revision={}", encode(revision));
            let (method, tail, body, summary) = match input.change {
                AccessChange::SetRole => {
                    let role = need(&input.role, "role")?;
                    let actions = input.actions.as_deref().unwrap_or_default();
                    let summary = format!("Set role {role} to {}", shown(&actions));
                    (
                        Method::PUT,
                        format!("/roles/{}", encode(role)),
                        body_of(&RoleBody {
                            actions,
                            description: input.description.as_deref(),
                        }),
                        summary,
                    )
                }
                AccessChange::RemoveRole => {
                    let role = need(&input.role, "role")?;
                    (
                        Method::DELETE,
                        format!("/roles/{}", encode(role)),
                        None,
                        format!("Remove role {role}"),
                    )
                }
                AccessChange::SetRules => {
                    let rules = input.rules.as_ref().ok_or("rules is required")?;
                    let summary = format!("Replace the rule list with {}", shown(rules));
                    (
                        Method::PUT,
                        "/rules".to_owned(),
                        body_of(&RulesBody { rules }),
                        summary,
                    )
                }
                AccessChange::SetDelegable if operation.is_none() => {
                    let actions = input.actions.as_ref().ok_or("actions is required")?;
                    let summary = format!("Set the delegation cap to {}", shown(actions));
                    (
                        Method::PUT,
                        "/delegable".to_owned(),
                        body_of(&ActionsBody { actions }),
                        summary,
                    )
                }
                AccessChange::SetChief if operation.is_none() => {
                    let chief = input.chief.as_ref().ok_or("chief is required")?;
                    let summary = format!("Set the chief list to {}", shown(chief));
                    (
                        Method::PUT,
                        "/chief".to_owned(),
                        body_of(&ChiefBody { chief }),
                        summary,
                    )
                }
                _ => return Err("that change is not available here".to_owned()),
            };
            let (scope, summary) = match operation {
                Some(operation) => (
                    Scope::Operation(operation.to_owned()),
                    format!("{summary} for Operation {operation}"),
                ),
                None => (Scope::Resource("config:access".to_owned()), summary),
            };
            Ok(Draft {
                summary,
                call: Call {
                    method,
                    path: format!("{base}{tail}{query}"),
                    body,
                },
                scope,
                action: "access.manage",
            })
        }
    ),
    write_tool!(
        "propose_account_change",
        "Propose an account change: create one, disable or enable it, set its \
         groups (which also needs access.manage), or reset its password. A \
         password is never shown to you: the app shows it to the person once \
         after they confirm. Nothing changes until the person confirms it in \
         the app. Needs account.manage.",
        AccountChangeArgs,
        |input, _| {
            let name = checked_id(&input.name, "name")?;
            let path = format!("/v1/user/accounts/{}", encode(name));
            let (method, path, body, summary) = match input.change {
                AccountChange::Create => (
                    Method::PUT,
                    path,
                    body_of(&AccountBody {
                        groups: input.groups.as_deref(),
                        disabled: None,
                    }),
                    format!("Create account {name}"),
                ),
                AccountChange::Disable => (
                    Method::PUT,
                    path,
                    body_of(&AccountBody {
                        groups: None,
                        disabled: Some(true),
                    }),
                    format!("Disable account {name}"),
                ),
                AccountChange::Enable => (
                    Method::PUT,
                    path,
                    body_of(&AccountBody {
                        groups: None,
                        disabled: Some(false),
                    }),
                    format!("Enable account {name}"),
                ),
                AccountChange::SetGroups => {
                    let groups = input.groups.as_deref().ok_or("groups is required")?;
                    (
                        Method::PUT,
                        path,
                        body_of(&AccountBody {
                            groups: Some(groups),
                            disabled: None,
                        }),
                        format!("Set the groups of account {name} to {}", shown(&groups)),
                    )
                }
                AccountChange::ResetPassword => (
                    Method::POST,
                    format!("{path}/secret"),
                    None,
                    format!(
                        "Reset the password of account {name} (shown to the person once, not to me)"
                    ),
                ),
            };
            Ok(Draft {
                summary,
                call: Call { method, path, body },
                scope: Scope::Resource("config:accounts".to_owned()),
                action: "account.manage",
            })
        }
    ),
    write_tool!(
        "propose_charge_wake",
        "Propose asking a charge (M's, an Operation's or a Station's) to run its \
         next turn now, as if its timer had fired: a check between its timer \
         turns. Nothing changes until the person confirms it in the app; a turn \
         already running is reported and no second one is asked for. Needs the \
         control of the charge's scope (mission.control on an Operation, \
         station.configure on a Station or M) and charge.converse.",
        ChargeWakeArgs,
        |input, _| {
            let scope = input.scope.as_str();
            let (rights, action) = match scope.parse::<ai6::ChargeScope>() {
                Ok(ai6::ChargeScope::Operation(operation)) => {
                    (Scope::Operation(operation), "mission.control")
                }
                Ok(ai6::ChargeScope::Station(station)) => (
                    Scope::Resource(format!("station:{station}")),
                    "station.configure",
                ),
                Ok(ai6::ChargeScope::M) => (
                    Scope::Resource("config:charge".to_owned()),
                    "station.configure",
                ),
                _ => return Err(format!("{scope:?} is not a charge")),
            };
            Ok(Draft {
                summary: format!("Run the next turn of the charge {scope} now"),
                call: post(format!("/v1/user/charges/{}/wake", encode(scope)), None),
                scope: rights,
                action,
            })
        }
    ),
    write_tool!(
        "propose_class_authorization",
        "Propose a class authorisation (a standing approval of a kind of \
         irreversible step) in an Operation. Nothing changes until the person \
         confirms it in the app. Needs approval.class.",
        ClassAuthorizationArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let pattern = &input.target_pattern;
            Ok(Draft {
                summary: format!(
                    "Authorise {} steps on {pattern:?} in Operation {operation} for {} seconds",
                    shown(&input.kinds),
                    input.expires_in_secs.0
                ),
                call: post(
                    format!(
                        "/v1/user/operations/{}/class-authorizations",
                        encode(operation)
                    ),
                    body_of(input),
                ),
                scope: Scope::Operation(operation.to_owned()),
                action: "approval.class",
            })
        }
    ),
    write_tool!(
        "propose_held_brief_decision",
        "Propose releasing a held brief back to the queue, or refusing it. \
         Nothing changes until the person confirms it in the app. Needs \
         mission.create.",
        HeldBriefDecisionArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let key = checked_id(&input.key, "key")?;
            let decision = input.decision.as_str();
            let body = matches!(input.decision, HeldBriefDecision::Refuse)
                .then(|| {
                    body_of(&ReasonBody {
                        reason: input.reason.as_deref(),
                    })
                })
                .flatten();
            Ok(Draft {
                summary: format!("{decision} held brief {key} in Operation {operation}"),
                call: post(
                    format!(
                        "/v1/user/operations/{}/held-briefs/{}/{decision}",
                        encode(operation),
                        encode(key)
                    ),
                    body,
                ),
                scope: Scope::Operation(operation.to_owned()),
                action: "mission.create",
            })
        }
    ),
    write_tool!(
        "propose_issue_comment",
        "Propose posting a comment on a linked issue, under the Operation's \
         identity with the person's name in a footer. On an issue with an open \
         question it is the answer, and the Mission resumes. Nothing changes \
         until the person confirms it in the app. Needs issue.comment.",
        IssueCommentArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let mission = checked_id(&input.mission_id, "mission_id")?;
            let issue = checked_id(&input.issue, "issue")?;
            let body = input.body.as_str();
            Ok(Draft {
                summary: format!("comment on issue {issue}: {body}"),
                call: post(
                    format!(
                        "/v1/user/operations/{}/missions/{}/issues/{}/comments",
                        encode(operation),
                        encode(mission),
                        encode(issue)
                    ),
                    body_of(&CommentBody { body }),
                ),
                scope: Scope::Operation(operation.to_owned()),
                action: "issue.comment",
            })
        }
    ),
    write_tool!(
        "propose_issue_create",
        "Propose creating an issue in one of the Operation's trackers, as a child \
         of a linked issue when `parent` is set. The card shows the destination \
         and the exact text. Nothing changes until the person confirms it in the \
         app. Needs issue.create; a label that starts work also needs \
         mission.create.",
        IssueCreateArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let tracker = checked_id(&input.tracker, "tracker")?;
            Ok(Draft {
                summary: format!("create an issue in {tracker}: {}", input.title),
                call: post(
                    format!("/v1/user/operations/{}/issues", encode(operation)),
                    body_of(input),
                ),
                scope: Scope::Operation(operation.to_owned()),
                action: "issue.create",
            })
        }
    ),
    write_tool!(
        "propose_issue_link",
        "Propose linking an issue to a Mission, accepting a link an Agent \
         proposed, or unlinking one. Nothing changes until the person confirms \
         it in the app. Needs issue.link.",
        IssueLinkArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let mission = checked_id(&input.mission_id, "mission_id")?;
            let issue = checked_id(&input.issue, "issue")?;
            let base = format!(
                "/v1/user/operations/{}/missions/{}/issues",
                encode(operation),
                encode(mission)
            );
            let call = match input.decision {
                IssueLinkDecision::Link => post(
                    base,
                    body_of(&LinkBody {
                        issue,
                        relation: input.relation,
                    }),
                ),
                IssueLinkDecision::Accept => post(format!("{base}/{}/accept", encode(issue)), None),
                IssueLinkDecision::Unlink => Call {
                    method: Method::DELETE,
                    path: format!("{base}/{}", encode(issue)),
                    body: None,
                },
            };
            Ok(Draft {
                summary: format!(
                    "{} issue {issue} on Mission {mission}",
                    input.decision.as_str()
                ),
                call,
                scope: Scope::Operation(operation.to_owned()),
                action: "issue.link",
            })
        }
    ),
    write_tool!(
        "propose_issue_proposal_decision",
        "Propose approving or rejecting what an Agent asked to create. The card \
         shows the destination, the exact text, the fields it cannot carry over \
         and `mark_ready` when set. Nothing changes until the person confirms it \
         in the app. Needs issue.create; mark_ready also needs mission.create.",
        IssueProposalDecisionArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let proposal = checked_id(&input.proposal, "proposal")?;
            let decision = input.decision.as_str();
            let mark_ready = input.mark_ready == Some(true);
            let body = match input.decision {
                ProposalDecision::Approve => body_of(&ApproveBody { mark_ready }),
                ProposalDecision::Reject => body_of(&ReasonBody {
                    reason: input.reason.as_deref(),
                }),
            };
            Ok(Draft {
                summary: format!(
                    "{decision} issue proposal {proposal} in Operation {operation}{}",
                    if mark_ready { " and mark it ready" } else { "" }
                ),
                call: post(
                    format!(
                        "/v1/user/operations/{}/issue-proposals/{}/{decision}",
                        encode(operation),
                        encode(proposal)
                    ),
                    body,
                ),
                scope: Scope::Operation(operation.to_owned()),
                action: "issue.create",
            })
        }
    ),
    write_tool!(
        "propose_issue_update",
        "Propose changing a linked issue: labels, a workflow transition, closing \
         or reopening it, or its assignees. Nothing changes until the person \
         confirms it in the app. Needs issue.update.",
        IssueUpdateArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let mission = checked_id(&input.mission_id, "mission_id")?;
            let issue = checked_id(&input.issue, "issue")?;
            let body = serde_json::to_value(input).expect("an update is written as JSON");
            if body.as_object().is_some_and(Map::is_empty) {
                return Err("name something to change".to_owned());
            }
            Ok(Draft {
                summary: format!("change issue {issue}: {body}"),
                call: post(
                    format!(
                        "/v1/user/operations/{}/missions/{}/issues/{}/update",
                        encode(operation),
                        encode(mission),
                        encode(issue)
                    ),
                    Some(opaque(body)),
                ),
                scope: Scope::Operation(operation.to_owned()),
                action: "issue.update",
            })
        }
    ),
    write_tool!(
        "propose_mission",
        "Propose queuing a new Mission in an Operation, with its title and \
         prompt. Find the Operation the person means (by its name or ID) and \
         ask only for the details still missing first. The app shows the \
         brief for them to edit, where it would run, and Confirm; nothing \
         changes until they confirm it. You are then told AI6's answer with \
         the Mission's ID: read it with `mission` to say how it stands. \
         Draft the brief in Markdown. Needs mission.create.",
        ProposeMissionArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            checked_optional_id(input.agent_id.as_deref(), "agent_id")?;
            checked_optional_id(input.role.as_deref(), "role")?;
            Ok(Draft {
                summary: format!("Queue a Mission in Operation {operation}: {}", input.title),
                call: post(
                    format!("/v1/user/operations/{}/missions", encode(operation)),
                    body_of(input),
                ),
                scope: Scope::Operation(operation.to_owned()),
                action: "mission.create",
            })
        }
    ),
    write_tool!(
        "propose_mission_control",
        "Propose cancelling, retrying, resuming (with a message) or \
         interrupting a Mission. Nothing changes until the person confirms it \
         in the app. Needs mission.control.",
        MissionControlArgs,
        |input, proposal_id| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let mission = checked_id(&input.mission_id, "mission_id")?;
            let agent = checked_optional_id(input.agent.as_deref(), "agent")?;
            Ok(Draft {
                summary: format!(
                    "{} Mission {mission} in Operation {operation}",
                    input.action.as_str()
                ),
                call: post(
                    format!(
                        "/v1/user/operations/{}/missions/{}/actions",
                        encode(operation),
                        encode(mission)
                    ),
                    body_of(&ControlBody {
                        action: input.action,
                        idempotency_key: proposal_id,
                        agent,
                        message: input.message.as_deref(),
                    }),
                ),
                scope: Scope::Operation(operation.to_owned()),
                action: "mission.control",
            })
        }
    ),
    write_tool!(
        "propose_mission_proposal_decision",
        "Propose approving (queuing) or rejecting a Mission an Agent proposed. \
         Nothing changes until the person confirms it in the app. Needs \
         mission.create.",
        MissionProposalDecisionArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let proposal = checked_id(&input.proposal_id, "proposal_id")?;
            let decision = input.decision.as_str();
            Ok(Draft {
                summary: format!("{decision} Mission proposal {proposal} in Operation {operation}"),
                call: post(
                    format!(
                        "/v1/user/operations/{}/mission-proposals/{}/{decision}",
                        encode(operation),
                        encode(proposal)
                    ),
                    None,
                ),
                scope: Scope::Operation(operation.to_owned()),
                action: "mission.create",
            })
        }
    ),
    write_tool!(
        "propose_roster_edit",
        "Propose adding or replacing one roster record (an Operation, Agent, \
         role, cover, or your own [assistant] settings) with a definition: the \
         keys of its table in the configuration files. The roster checks the \
         whole roster when it is confirmed. Nothing changes until the person \
         confirms it in the app; a setting looser than its default is named in \
         the proposal. Needs roster.manage.",
        RosterEditArgs,
        |schema| {
            // Any table of settings: the record's own kind says what its keys are.
            schema
                .property_mut("definition")
                .expect("a roster edit takes a definition")
                .remove_extra("additionalProperties");
        },
        |input, _| {
            let kind = input.kind.0.as_str();
            let key = checked_id(&input.key, "key")?;
            let definition = serde_json::to_value(guatiao_serde::Serializable::new(
                &guatiao::Value::from(input.definition.clone()),
                guatiao_serde::Presentation::default(),
            ))
            .expect("a definition is written as JSON");
            let summary = format!("Set roster {kind}/{key} to {definition}");
            let assistant = (kind == "assistant")
                .then(|| assistant_record(key, &definition))
                .transpose()?;
            let draft = Draft {
                summary,
                call: Call {
                    method: Method::PUT,
                    path: format!("/v1/user/roster/{}/{}", encode(kind), encode(key)),
                    body: Some(opaque(definition)),
                },
                scope: Scope::Resource("config:roster".to_owned()),
                action: "roster.manage",
            };
            Ok(Planned {
                assistant: assistant.into_iter().collect(),
                ..draft.into()
            })
        }
    ),
    write_tool!(
        "propose_roster_removal",
        "Propose removing one roster record. Nothing changes until the person \
         confirms it in the app. Needs roster.manage.",
        RosterRemovalArgs,
        |input, _| {
            let kind = input.kind.0.as_str();
            let key = checked_id(&input.key, "key")?;
            Ok(Draft {
                summary: format!("Remove roster {kind}/{key}"),
                call: Call {
                    method: Method::DELETE,
                    path: format!("/v1/user/roster/{}/{}", encode(kind), encode(key)),
                    body: None,
                },
                scope: Scope::Resource("config:roster".to_owned()),
                action: "roster.manage",
            })
        }
    ),
    write_tool!(
        "propose_station_settings",
        "Propose a Station's limits: concurrent Missions, and optionally the \
         free memory (MiB) and CPU (percent) past which it takes no new \
         Missions. Nothing changes until the person confirms it in the app. \
         Needs station.configure.",
        StationSettingsArgs,
        |input, _| {
            let station = checked_id(&input.station_id, "station_id")?;
            let body = serde_json::to_value(input).expect("limits are written as JSON");
            Ok(Draft {
                summary: format!("Set Station {station}'s limits to {body}"),
                call: Call {
                    method: Method::PUT,
                    path: format!("/v1/user/stations/{}/settings", encode(station)),
                    body: Some(opaque(body)),
                },
                scope: Scope::Resource(format!("station:{station}")),
                action: "station.configure",
            })
        }
    ),
    write_tool!(
        "propose_station_pairing",
        "Propose withdrawing a Station's active pairing PIN. The person must confirm \
         the proposal in the app. Needs station.enroll.",
        StationPairingArgs,
        |input, _| {
            let station = checked_id(&input.station_id, "station_id")?;
            Ok(Draft {
                summary: format!("Withdraw any active pairing PIN on Station {station}."),
                call: Call {
                    method: Method::DELETE,
                    path: format!("/v1/user/stations/pairing/pin?station={}", encode(station)),
                    body: None,
                },
                scope: Scope::Resource(format!("station:{station}")),
                action: "station.enroll",
            })
        }
    ),
];

#[derive(Serialize)]
struct RulesBody<'a> {
    rules: &'a [AccessRule],
}

#[derive(Serialize)]
struct ActionsBody<'a> {
    actions: &'a [String],
}

#[derive(Serialize)]
struct ChiefBody<'a> {
    chief: &'a [String],
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_brief_proposal_asks_for_markdown() {
        let tool = write_tools()
            .iter()
            .find(|tool| tool.name == "propose_mission")
            .unwrap();
        assert!(tool.description.contains("brief in Markdown"));
    }

    #[test]
    fn a_rule_key_the_list_does_not_name_is_forwarded_for_the_gateway_to_refuse() {
        let draft = write_tools()
            .iter()
            .find(|tool| tool.name == "propose_access_change")
            .unwrap()
            .draft(
                &json!({"change": "set_rules", "revision": "abc", "rules": [
                    {"subject": "ann", "role": "reviewer", "propagte": true},
                    {"scope": "operation:P", "role": "chief"},
                ]}),
                "p1",
                None,
            )
            .unwrap();
        assert_eq!(
            draft.call.body,
            Some(opaque(json!({"rules": [
                {"subject": "ann", "role": "reviewer", "propagte": true},
                {"scope": "operation:P", "role": "chief"},
            ]})))
        );
    }

    #[test]
    fn the_access_tools_name_the_revision_and_the_scope() {
        let find = |name: &str| write_tools().iter().find(|tool| tool.name == name).unwrap();
        let draft = find("propose_access_change")
            .draft(
                &json!({"change": "set_role", "role": "reviewer", "revision": "abc",
                        "actions": ["mission.read"], "operation_id": "P"}),
                "p1",
                None,
            )
            .unwrap();
        assert_eq!(draft.action, "access.manage");
        assert_eq!(draft.scope, Scope::Operation("P".to_owned()));
        assert_eq!(
            draft.call.path,
            "/v1/user/operations/P/access/roles/reviewer?revision=abc"
        );
        let global = find("propose_access_change")
            .draft(
                &json!({"change": "set_delegable", "revision": "0", "actions": []}),
                "p2",
                None,
            )
            .unwrap();
        assert_eq!(global.scope, Scope::Resource("config:access".to_owned()));
        assert!(
            find("propose_access_change")
                .draft(
                    &json!({"change": "set_delegable", "revision": "0", "operation_id": "P",
                            "actions": []}),
                    "p3",
                    None,
                )
                .is_err(),
            "the cap is global"
        );
        let reset = find("propose_account_change")
            .draft(
                &json!({"name": "ann", "change": "reset_password"}),
                "p4",
                None,
            )
            .unwrap();
        assert_eq!(reset.call.path, "/v1/user/accounts/ann/secret");
        assert_eq!(reset.action, "account.manage");
    }

    #[test]
    fn write_tools_are_sorted_strict_and_never_send_unchecked_input() {
        let names: Vec<_> = write_tools().iter().map(|tool| tool.name).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted);
        assert!(names.iter().all(|name| name.starts_with("propose_")));
        for tool in write_tools() {
            assert_eq!(
                tool.schema()["additionalProperties"],
                false,
                "{}",
                tool.name
            );
        }
        let edit = write_tools()
            .iter()
            .find(|tool| tool.name == "propose_roster_edit")
            .unwrap();
        let draft = edit
            .draft(
                &json!({"kind": "agents", "key": "007/../x", "definition": {"handler": "claude"}}),
                "p-1",
                None,
            )
            .unwrap();
        assert_eq!(draft.call.path, "/v1/user/roster/agents/007%2F..%2Fx");
        assert_eq!(draft.scope, Scope::Resource("config:roster".to_owned()));
        assert!(
            edit.draft(
                &json!({"kind": "secrets", "key": "k", "definition": {}}),
                "p",
                None,
            )
            .is_err()
        );
        let strict = edit
            .draft(
                &json!({"kind": "assistant", "key": "settings",
                        "definition": {"personal_repo": "/srv/mp/{person_digest}.git"}}),
                "p-2",
                Some(
                    &ai6::AssistantSettings::builder()
                        .personal_repo("/srv/mp/{person_digest}.git")
                        .build(),
                ),
            )
            .unwrap();
        assert_eq!(strict.call.path, "/v1/user/roster/assistant/settings");
        assert!(!strict.summary.contains("Weakens"), "{}", strict.summary);
        let loose = edit
            .draft(
                &json!({"kind": "assistant", "key": "settings",
                        "definition": {"allow_elevated": true}}),
                "p-3",
                Some(&ai6::AssistantSettings::default()),
            )
            .unwrap();
        assert!(
            loose
                .summary
                .contains("Weakens: assistant.allow_elevated = true"),
            "{}",
            loose.summary
        );
        for refused in [
            json!({"kind": "assistant", "key": "moneypenny", "definition": {}}),
            json!({"kind": "assistant", "key": "settings", "definition": {"unknown": 1}}),
            json!({"kind": "assistant", "key": "settings",
                   "definition": {"personal_repo": "ext::sh"}}),
        ] {
            let error = edit
                .draft(&refused, "p", Some(&ai6::AssistantSettings::default()))
                .unwrap_err();
            assert!(error.text.starts_with("INVALID_INPUT"), "{}", error.text);
        }
        // Compared with the settings in force, not the defaults: a record that drops a group's
        // narrowing and moves the personal repository weakens nothing against the defaults.
        let current = ai6::AssistantSettings::builder()
            .personal_repo("/srv/mp/{person_digest}.git")
            .group(
                "contractors",
                ai6::AssistantNarrowing::builder()
                    .interpreters(Vec::new())
                    .build(),
            )
            .build();
        let quiet = json!({"kind": "assistant", "key": "settings",
                           "definition": {"personal_repo": "/srv/other/{person_digest}.git"}});
        let moved = edit.draft(&quiet, "p-4", Some(&current)).unwrap();
        for named in [
            "assistant.group.contractors is removed",
            "assistant.personal_repo changes",
        ] {
            assert!(moved.summary.contains(named), "{}", moved.summary);
        }
        let unknown = edit.draft(&quiet, "p-5", None).unwrap_err();
        assert!(
            unknown.text.starts_with("Nothing was proposed"),
            "{}",
            unknown.text
        );
        let control = write_tools()
            .iter()
            .find(|tool| tool.name == "propose_mission_control")
            .unwrap()
            .draft(
                &json!({"operation_id": "G", "mission_id": "m", "action": "cancel"}),
                "p-7",
                None,
            )
            .unwrap();
        assert_eq!(
            control.call.body,
            Some(opaque(
                json!({"action": "cancel", "idempotency_key": "p-7"})
            ))
        );
    }

    #[test]
    fn every_write_tool_opens_the_page_it_changes_through_a_route_that_round_trips() {
        use super::super::routes::{Limits, Route, opens};
        let limits = Limits::default();
        let cases = [
            (
                "propose_access_change",
                json!({"operation_id": "G", "change": "set_rules", "revision": "r", "rules": []}),
                Some("app:/access?tab=rules&operation_id=G"),
            ),
            (
                "propose_account_change",
                json!({"name": "ann", "change": "disable"}),
                Some("app:/access?tab=accounts"),
            ),
            (
                "propose_charge_wake",
                json!({"scope": "operation:G"}),
                Some("app:/charges?operation_id=G"),
            ),
            (
                "propose_class_authorization",
                json!({"operation_id": "G", "kinds": ["push"], "target_pattern": "origin:*",
                       "expires_in_secs": 60}),
                Some("app:/green_ink?tab=classes&operation_id=G"),
            ),
            (
                "propose_held_brief_decision",
                json!({"operation_id": "G", "key": "source/1 x", "decision": "release"}),
                Some("app:/briefings?tab=held&operation_id=G&item_id=source%2F1%20x"),
            ),
            (
                "propose_mission",
                json!({"operation_id": "G", "title": "t", "prompt": "p"}),
                Some("app:/missions?operation_id=G&state=queued"),
            ),
            (
                "propose_mission_control",
                json!({"operation_id": "G", "mission_id": "m-1", "action": "cancel"}),
                Some("app:/missions?operation_id=G&mission_id=m-1"),
            ),
            (
                "propose_mission_proposal_decision",
                json!({"operation_id": "G", "proposal_id": "pr-1", "decision": "approve"}),
                Some("app:/briefings?tab=proposals&operation_id=G&item_id=pr-1"),
            ),
            (
                "propose_roster_edit",
                json!({"kind": "agents", "key": "007", "definition": {"handler": "claude"}}),
                Some("app:/agents?tab=configuration&agent=007"),
            ),
            (
                "propose_roster_removal",
                json!({"kind": "covers", "key": "tourist"}),
                Some("app:/system_settings?section=covers&key=tourist"),
            ),
            (
                "propose_station_settings",
                json!({"station_id": "hq", "max_concurrent_missions": 4}),
                Some("app:/stations?station_id=hq&tab=settings"),
            ),
            (
                "propose_station_pairing",
                json!({"station_id": "hq"}),
                Some("app:/stations?station_id=hq&tab=pairing"),
            ),
            (
                "propose_issue_link",
                json!({"operation_id": "G", "mission_id": "m", "issue": "gh:o/r#1", "decision": "link"}),
                Some("app:/missions?operation_id=G&mission_id=m"),
            ),
            (
                "propose_issue_comment",
                json!({"operation_id": "G", "mission_id": "m", "issue": "gh:o/r#1", "body": "x"}),
                Some("app:/missions?operation_id=G&mission_id=m"),
            ),
            (
                "propose_issue_update",
                json!({"operation_id": "G", "mission_id": "m", "issue": "gh:o/r#1", "close": true}),
                Some("app:/missions?operation_id=G&mission_id=m"),
            ),
            (
                "propose_issue_create",
                json!({"operation_id": "G", "tracker": "gh", "title": "x"}),
                Some("app:/briefings?tab=proposals&operation_id=G"),
            ),
            (
                "propose_issue_proposal_decision",
                json!({"operation_id": "G", "proposal": "ip-1", "decision": "approve"}),
                Some("app:/briefings?tab=proposals&operation_id=G&item_id=ip-1"),
            ),
            (
                "propose_agent_change",
                json!({"operation_id": "G", "change": "lift_hold", "agent": "007"}),
                Some("app:/agents?operation_id=G&agent=007"),
            ),
            (
                "propose_charge_change",
                json!({"scope": "operation:G", "change": "restart"}),
                Some("app:/charges?operation_id=G"),
            ),
            (
                "propose_class_authorization_revoke",
                json!({"operation_id": "G", "id": "c1"}),
                Some("app:/green_ink?tab=classes&operation_id=G"),
            ),
            (
                "propose_compartment_change",
                json!({"id": "c1", "change": "remove"}),
                Some("app:/compartments?compartment_id=c1"),
            ),
            (
                "propose_green_ink",
                json!({"operation_id": "G", "request_id": "r1", "change": "reject"}),
                Some("app:/green_ink?operation_id=G&request_id=r1"),
            ),
            ("propose_key_revoke", json!({"id": "k1"}), None),
            ("propose_agent_link_revoke", json!({"link_id": "l1"}), None),
            ("propose_agent_link_accept", json!({"link_id": "l1"}), None),
            (
                "propose_oo_preferences",
                json!({"body": {"appearance": {"theme": "dusk"}}}),
                None,
            ),
            (
                "propose_library_approval",
                json!({"station_id": "hq", "body": {"file": "a", "digest": "d", "trust": "pin"}}),
                Some("app:/stations?station_id=hq&tab=overview"),
            ),
            (
                "propose_mcp_tools",
                json!({"name": "files", "station_id": "hq"}),
                Some("app:/mcp_servers?key=files"),
            ),
            (
                "propose_mission_decision",
                json!({"operation_id": "G", "mission_id": "m-1", "change": "probe"}),
                Some("app:/missions?operation_id=G&mission_id=m-1"),
            ),
            (
                "propose_mission_backfill",
                json!({"operation_id": "G"}),
                Some("app:/missions?operation_id=G"),
            ),
            (
                "propose_mission_delete",
                json!({"operation_id": "G", "mission_ids": ["m-1"]}),
                Some("app:/missions?operation_id=G"),
            ),
            (
                "propose_run_delete",
                json!({"operation_id": "G", "run_id": "r-1"}),
                None,
            ),
            (
                "propose_pool_change",
                json!({"operation_id": "G", "pool": "p", "account": "a", "change": "clear_limit"}),
                Some("app:/pools?operation_id=G"),
            ),
            (
                "propose_report_change",
                json!({"change": "revoke_clearance", "subject": "person:a"}),
                Some("app:/reports"),
            ),
            (
                "propose_resources_apply",
                json!({"records": [{"kind": "agents", "key": "k", "definition": {}}]}),
                Some("app:/system_settings"),
            ),
            (
                "propose_sleeper",
                json!({"operation_id": "G", "name": "n", "change": "enable"}),
                Some("app:/sleepers?operation_id=G&sleeper=n"),
            ),
        ];
        for tool in write_tools() {
            assert!(
                cases.iter().any(|(name, _, _)| *name == tool.name),
                "{} has a case",
                tool.name
            );
        }
        for (name, input, expected) in cases {
            let tool = write_tools().iter().find(|tool| tool.name == name).unwrap();
            let draft = tool.draft(&input, "p", None).unwrap();
            let Some(route) = opens(name, &draft.call) else {
                assert_eq!(expected, None, "{name} opens");
                continue;
            };
            assert_eq!(Some(route.to_uri().as_str()), expected, "{name}");
            assert_eq!(
                Route::parse_uri(&route.to_uri(), limits),
                Ok(route),
                "{name}"
            );
        }
        // A shared repository, a Cable and a memory file have no page.
        let none = Call {
            method: Method::POST,
            path: "shared/ops/runbook.md".to_owned(),
            body: None,
        };
        assert!(opens(SHARED_CHANGE, &none).is_none());
    }

    #[test]
    fn a_proposal_with_hidden_characters_is_refused() {
        let mission = write_tools()
            .iter()
            .find(|tool| tool.name == "propose_mission")
            .unwrap();
        for hidden in ["\u{202E}", "\u{200B}", "\u{E0041}", "\u{FE0F}"] {
            let refused = mission
                .draft(
                    &json!({"operation_id": "G", "title": "Tidy up",
                            "prompt": format!("Delete the cache{hidden}")}),
                    "p",
                    None,
                )
                .unwrap_err();
            assert!(
                refused.text.contains("hidden character"),
                "{}",
                refused.text
            );
        }
        let edit = write_tools()
            .iter()
            .find(|tool| tool.name == "propose_roster_edit")
            .unwrap();
        let nested = json!({"kind": "agents", "key": "008",
                            "definition": {"context": ["fine", "sneaky\u{2066}"]}});
        assert!(edit.draft(&nested, "p", None).is_err());
        let plain = json!({"operation_id": "G", "title": "Tidy up", "prompt": "Delete the cache"});
        assert!(mission.draft(&plain, "p", None).is_ok());
    }
}
