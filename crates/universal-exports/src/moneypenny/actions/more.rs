//! The write tools for the routes of the gateway the first proposals did not cover. Each one
//! only drafts the exact request, as [`super::WriteTool`] does: nothing runs before the person
//! confirms it, and then through the route itself, so the route's own checks and audit apply.
//!
//! A tool that takes a `body` passes the JSON the route takes; the route reads it strictly
//! when it is confirmed, and says why when it refuses. [`super::write_tools`] merges these with
//! the first set, sorted by name.

use std::collections::BTreeMap;

use ai6::directorates::registry::oo_preferences::OoPreferences;
use ai6::wire::OpaqueJson;
use axum::http::Method;
use guatiao::schema::{KindBuilder, SchemaDoc};
use guatiao::{Alloc, FromValue, Kinds, MapError, Schema};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::{
    Call, Draft, GreenInkPreview, Named, Planned, Preview, ROUTE_DECIDES, Scope, ToolInteger,
    WriteTool, assistant_record, body_of, mcp, opaque, plan_with, post, shown,
};
use crate::moneypenny::tools::{RosterKind, checked_id, checked_optional_id, encode, need};

fn put(path: String, body: Option<OpaqueJson>) -> Call {
    Call {
        method: Method::PUT,
        path,
        body,
    }
}

fn delete(path: String) -> Call {
    Call {
        method: Method::DELETE,
        path,
        body: None,
    }
}

fn required_text<'a>(value: Option<&'a str>, name: &str) -> Result<&'a str, String> {
    value
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| format!("{name} is required"))
}

fn required_body<T>(body: Option<&T>) -> Result<&T, String> {
    body.ok_or_else(|| "body is required, an object".to_owned())
}

fn plain_object(schema: &mut SchemaDoc) {
    let mut object = SchemaDoc::new();
    object.set_description(schema.description());
    object
        .set_extra("type", "object")
        .expect("type is editable");
    *schema = object;
}

fn plain_body(schema: &mut SchemaDoc, field: &str) {
    plain_object(
        schema
            .property_mut(field)
            .expect("the tool lists an object"),
    );
}

fn plain_items(schema: &mut SchemaDoc, field: &str) {
    plain_object(
        schema
            .property_mut(field)
            .and_then(SchemaDoc::items_mut)
            .expect("the tool lists objects"),
    );
}

fn on_operation(operation: &str, action: &'static str, call: Call, summary: String) -> Draft {
    Draft {
        summary,
        call,
        scope: Scope::Operation(operation.to_owned()),
        action,
    }
}

/// Where the person needs the control of a charge or of a Report's scope: `m`, `operation:ID`
/// or `station:ID`.
pub(super) fn control_of(scope: &str) -> Result<(Scope, &'static str), String> {
    match scope.parse::<ai6::ChargeScope>() {
        Ok(ai6::ChargeScope::Operation(operation)) => {
            Ok((Scope::Operation(operation), "mission.control"))
        }
        Ok(ai6::ChargeScope::Station(station)) => Ok((
            Scope::Resource(format!("station:{station}")),
            "station.configure",
        )),
        Ok(ai6::ChargeScope::M) => Ok((
            Scope::Resource("config:charge".to_owned()),
            "station.configure",
        )),
        _ => Err(format!("{scope:?} is not operation:ID, station:ID or m")),
    }
}

/// The private record schema stays at the gateway. Preserve both unrecognized names and
/// wrong-shaped known values so its record reader can report them when the proposal runs.
#[derive(Serialize)]
#[serde(transparent)]
struct RecordBody<T>(T);

impl<T: DeserializeOwned> FromValue for RecordBody<T> {
    const KINDS: Kinds = Kinds::MAP;

    fn from_value(value: &guatiao::Value) -> Result<Self, MapError> {
        <&guatiao::Map>::try_from(value)?;
        let body = OpaqueJson::capture(guatiao_serde::Serializable::new(
            value,
            guatiao_serde::Presentation::default(),
        ))
        .map_err(|why| MapError::bad_value(why.to_string()))?;
        body.decode()
            .map(Self)
            .map_err(|why| MapError::bad_value(why.to_string()))
    }
}

impl<T> Schema for RecordBody<T> {
    fn kind(alloc: Alloc) -> KindBuilder {
        KindBuilder::map_in(alloc, Vec::new())
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
struct RecordExtras(BTreeMap<String, OpaqueJson>);

/// The same validation as the route, with the fields exactly as supplied.
struct PreferencesBody(OoPreferences);

impl FromValue for PreferencesBody {
    const KINDS: Kinds = Kinds::MAP;

    fn from_value(value: &guatiao::Value) -> Result<Self, MapError> {
        let body = serde_json::to_value(guatiao_serde::Serializable::new(
            value,
            guatiao_serde::Presentation::default(),
        ))
        .map_err(|why| MapError::bad_value(why.to_string()))?;
        OoPreferences::from_json(body)
            .map(Self)
            .map_err(MapError::bad_value)
    }
}

impl Schema for PreferencesBody {
    fn kind(alloc: Alloc) -> KindBuilder {
        <ai6::bootstrap::oo::OoSettings as Schema>::kind(alloc)
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(untagged)]
enum RecordField<T> {
    Known(T),
    Other(OpaqueJson),
    #[default]
    #[serde(skip)]
    Missing,
}

impl<T> RecordField<T> {
    fn missing(&self) -> bool {
        matches!(self, Self::Missing)
    }

    fn known(&self) -> Option<&T> {
        match self {
            Self::Known(value) => Some(value),
            _ => None,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct AgentRoleBody {
    #[serde(skip_serializing_if = "RecordField::missing")]
    id: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    purpose: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    policy: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    review: RecordField<RoleReviewBody>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    require_approval_before_done: RecordField<bool>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    deliverables: RecordField<Vec<String>>,
    #[serde(flatten)]
    extras: RecordExtras,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct RoleReviewBody {
    #[serde(skip_serializing_if = "RecordField::missing")]
    plan: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    output: RecordField<String>,
    #[serde(flatten)]
    extras: RecordExtras,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct CompartmentBody {
    #[serde(skip_serializing_if = "RecordField::missing")]
    description: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    actions: RecordField<Vec<String>>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    min_clearance: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    limits: RecordField<CompartmentLimitsBody>,
    #[serde(flatten)]
    extras: RecordExtras,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct CompartmentLimitsBody {
    #[serde(skip_serializing_if = "RecordField::missing")]
    max_fanout: RecordField<u64>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    rate: RecordField<serde_json::Number>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    burst: RecordField<u64>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    sender_rate: RecordField<serde_json::Number>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    sender_burst: RecordField<u64>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    max_product_bytes: RecordField<u64>,
    #[serde(flatten)]
    extras: RecordExtras,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct GreenInkBody {
    #[serde(skip_serializing_if = "RecordField::missing")]
    expires_in_secs: RecordField<u64>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    note: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    option: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    answers: RecordField<OpaqueJson>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    reason: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    text: RecordField<String>,
    #[serde(flatten)]
    extras: RecordExtras,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct LoginStationBody {
    #[serde(skip_serializing_if = "RecordField::missing")]
    station: RecordField<String>,
    #[serde(flatten)]
    extras: RecordExtras,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct ReportBody {
    #[serde(skip_serializing_if = "RecordField::missing")]
    classification: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    handling: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    compartments: RecordField<Vec<String>>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    tearline: RecordField<TearlineBody>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    assessment: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    reason: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    of: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    mission: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    question: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    role: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    ask: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    via: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    condition: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    wait_seconds: RecordField<u64>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    credibility: RecordField<u8>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    priority: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    likelihood: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    confidence: RecordField<String>,
    #[serde(flatten)]
    extras: RecordExtras,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct TearlineBody {
    #[serde(skip_serializing_if = "RecordField::missing")]
    text: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    classification: RecordField<String>,
    #[serde(skip_serializing_if = "RecordField::missing")]
    compartments: RecordField<Vec<String>>,
    #[serde(flatten)]
    extras: RecordExtras,
}

choice!(LibraryTrust { Pin, Publisher });

#[derive(FromValue, Schema, Serialize)]
#[map(deny_unknown_fields)]
struct LibraryBody {
    file: String,
    digest: String,
    trust: LibraryTrust,
}

#[derive(FromValue, Schema, Serialize)]
#[map(deny_unknown_fields)]
struct RosterRecord {
    kind: RosterKind,
    key: String,
    definition: RecordBody<RecordExtras>,
}

#[derive(Serialize)]
struct ClearanceBody<'a> {
    clearance: Clearance,
    reason: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_in_secs: Option<ToolInteger>,
}

#[derive(Serialize)]
struct PropagateBody {
    propagate: bool,
}

#[derive(Serialize)]
struct StationBody<'a> {
    station_id: &'a str,
}

#[derive(Serialize)]
struct LoginStationRequest<'a> {
    station: &'a str,
}

#[derive(Serialize)]
struct NoteBody<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'a str>,
}

#[derive(Serialize)]
struct HandleBody<'a> {
    handle: &'a str,
}

#[derive(Serialize)]
struct VerdictBody<'a> {
    verdict: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'a str>,
}

#[derive(Serialize)]
struct DecisionBody<'a> {
    decision: &'a str,
    reason: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    amendment: Option<&'a str>,
}

#[derive(Serialize)]
struct MissionsBody<'a> {
    missions: &'a [String],
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Serialize)]
struct ResourcesBody<'a> {
    records: &'a [RosterRecord],
    #[serde(skip_serializing_if = "is_false")]
    dry_run: bool,
}

#[derive(Serialize)]
struct ClassificationBody<'a> {
    classification: &'a str,
}

#[derive(Serialize)]
struct FireBody {
    supersede: bool,
}

choice!(AgentChange {
    SetRole,
    RemoveRole,
    LiftHold,
    LowerClearance,
    RestoreClearance,
    Quarantine,
    ReleaseQuarantine,
    ReleaseQuarantineEverywhere
});

choice!(Clearance {
    Desk,
    Field,
    #[map(rename = "00")]
    #[serde(rename = "00")]
    DoubleO
});

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct AgentChangeArgs {
    /// What to do.
    change: AgentChange,
    /// The Operation, as the board or profile names it.
    operation_id: Option<String>,
    /// The role's id, for set_role and remove_role.
    role: Option<String>,
    /// The Agent's codename, for every change but the roles.
    agent: Option<String>,
    /// The role, for set_role.
    body: Option<RecordBody<AgentRoleBody>>,
    /// Why, for lower_clearance, quarantine and its release.
    reason: Option<String>,
    /// For lower_clearance.
    clearance: Option<Clearance>,
    /// How long lower_clearance lasts.
    expires_in_secs: Option<ToolInteger>,
    /// For lift_hold: only the hold on this route's handler.
    handler: Option<String>,
    /// For lift_hold, with handler.
    model: Option<String>,
    /// For lift_hold, with handler.
    pool: Option<String>,
}

choice!(ChargeChange {
    Acknowledge,
    Restart
});

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct ChargeChangeArgs {
    /// The charge: `m`, `operation:CODENAME` or `station:ID`.
    scope: String,
    /// What to do.
    change: ChargeChange,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct ClassAuthorizationRevokeArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// As class_authorizations lists it.
    id: String,
}

choice!(CompartmentChange {
    Put,
    Remove,
    PutCover,
    RemoveCover,
    PutReadIn,
    RemoveReadIn
});

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct CompartmentChangeArgs {
    /// The compartment.
    id: String,
    /// What to do.
    change: CompartmentChange,
    /// The record, for put.
    body: Option<RecordBody<CompartmentBody>>,
    /// The resource a cover names, for put_cover and remove_cover.
    resource: Option<String>,
    /// The subject read in or out, for put_read_in and remove_read_in.
    subject: Option<String>,
    /// For put_read_in.
    propagate: Option<bool>,
}

choice!(pub(crate) GreenInkDecision { Approve, Answer, Reject, Rework, Say, Rearm, Revoke });

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct GreenInkArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// As green_ink lists it.
    request_id: String,
    /// The decision.
    change: GreenInkDecision,
    /// What the route takes for that decision.
    body: Option<RecordBody<GreenInkBody>>,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct KeyRevokeArgs {
    /// The key.
    id: String,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct AgentLinkRevokeArgs {
    /// The link.
    link_id: String,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct AgentLinkAcceptArgs {
    /// The link.
    link_id: String,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct LibraryApprovalArgs {
    /// The Station.
    station_id: String,
    /// {file, digest, trust}, as libraries shows them.
    body: LibraryBody,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct McpToolsArgs {
    /// The configured MCP server.
    name: String,
    /// The Station that will start it.
    station_id: String,
}

choice!(MissionDecision {
    Settle,
    Withdraw,
    Rename,
    Verdict,
    Verify,
    Probe,
    Overrule
});

choice!(ReviewGate { Plan, Output });

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct MissionDecisionArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The Mission: its UID or any handle it had.
    mission_id: String,
    /// What to do.
    change: MissionDecision,
    /// Why, for settle, verify and overrule.
    reason: Option<String>,
    /// For withdraw and verdict.
    note: Option<String>,
    /// The new handle, for rename.
    handle: Option<String>,
    /// For verdict.
    verdict: Option<String>,
    /// For verify and overrule.
    decision: Option<String>,
    /// For verify.
    amendment: Option<String>,
    /// The review gate, for overrule.
    gate: Option<ReviewGate>,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct MissionDeleteArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The Missions to delete: each a UID or any handle.
    mission_ids: Vec<String>,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct RunDeleteArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The Run's AI6 ID.
    run_id: String,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct MissionBackfillArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct OoPreferencesArgs {
    /// The person's whole [oo] settings, as oo_preferences shows them.
    body: PreferencesBody,
}

choice!(PoolChange {
    ClearLimit,
    ReadUsage,
    ForgetLogin,
    AddLoginStation,
    RemoveLoginStation
});

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct PoolChangeArgs {
    /// The pool.
    pool: String,
    /// The account in it.
    account: String,
    /// What to do.
    change: PoolChange,
    /// The Operation; leave it out for your own pools (clear_limit).
    operation_id: Option<String>,
    /// The Station, for the login's Stations.
    station: Option<String>,
    /// What add_login_station takes, as pools shows it.
    body: Option<RecordBody<LoginStationBody>>,
}

choice!(pub(crate) ReportChange { Reopen, Mark, Assess, GrantClearance, RevokeClearance });

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct ReportChangeArgs {
    /// What to do.
    change: ReportChange,
    /// The Report, for reopen, mark and assess.
    id: Option<String>,
    /// Why, for reopen.
    reason: Option<String>,
    /// The markings or the assessment.
    body: Option<RecordBody<ReportBody>>,
    /// Whose clearance, for the clearances.
    subject: Option<String>,
    /// For grant_clearance.
    classification: Option<String>,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct ResourcesApplyArgs {
    /// The records.
    records: Vec<RosterRecord>,
}

choice!(SleeperAction {
    Authorize,
    Revoke,
    Fire,
    Disable,
    Enable
});

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct SleeperArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The Sleeper, as sleepers lists it.
    name: String,
    /// What to do.
    change: SleeperAction,
    /// For fire: replace a Run still in flight.
    supersede: Option<bool>,
}

macro_rules! proposal_tool {
    ($name:literal, $description:expr, $args:ty, $plan:expr) => {
        proposal_tool!($name, $description, $args, |_| {}, $plan)
    };
    ($name:literal, $description:expr, $args:ty, $edit:expr, $plan:expr) => {
        write_tool!($name, $description, $args, $edit, $plan; json_arguments)
    };
}

pub(super) static MORE: &[WriteTool] = &[
    proposal_tool!(
        "propose_agent_change",
        "Propose a change of an Operation's Agents: set or remove an Agent role \
                      (set_role, body is the role with its id), lift a hold on an Agent or one \
                      of its routes (lift_hold), hold an Agent at a clearance (lower_clearance: \
                      desk, field or 00, with a reason, optionally expires_in_secs) or give it \
                      back its own (restore_clearance), or quarantine an Agent with a reason or \
                      release it. Nothing changes until the person confirms it in the app. \
                      Needs agent.configure.",
        AgentChangeArgs,
        |schema| {
            plain_body(schema, "body");
        },
        |input, _| {
            // The record of every Operation is lifted by the one who holds `agent.configure` on
            // the Agents' own resource, not on an Operation.
            if matches!(input.change, AgentChange::ReleaseQuarantineEverywhere) {
                let agent = need(&input.agent, "agent")?;
                return Ok((
                    Draft {
                        summary: format!(
                            "Release Agent {agent} from quarantine in every Operation: {}",
                            required_text(input.reason.as_deref(), "reason")?
                        ),
                        call: post(
                            format!("/v1/user/quarantine/{}/release", encode(agent)),
                            body_of(&super::ReasonBody {
                                reason: Some(required_text(input.reason.as_deref(), "reason")?),
                            }),
                        ),
                        scope: Scope::Resource("config:agent".to_owned()),
                        action: "agent.configure",
                    },
                    Preview::None,
                ));
            }
            let operation = need(&input.operation_id, "operation_id")?;
            let base = format!("/v1/user/operations/{}", encode(operation));
            let agent_path = |tail: &str| -> Result<String, String> {
                Ok(format!(
                    "{base}/agents/{}/{tail}",
                    encode(need(&input.agent, "agent")?)
                ))
            };
            let (call, summary) = match input.change {
                AgentChange::SetRole => {
                    let role = need(&input.role, "role")?;
                    (
                        put(
                            format!("{base}/agent-roles/{}", encode(role)),
                            body_of(required_body(input.body.as_ref())?),
                        ),
                        format!("Set Agent role {role}"),
                    )
                }
                AgentChange::RemoveRole => {
                    let role = need(&input.role, "role")?;
                    (
                        delete(format!("{base}/agent-roles/{}", encode(role))),
                        format!("Remove Agent role {role}"),
                    )
                }
                AgentChange::LiftHold => {
                    let mut query = Vec::new();
                    for (name, value) in [
                        ("handler", &input.handler),
                        ("model", &input.model),
                        ("pool", &input.pool),
                    ] {
                        if let Some(value) = checked_optional_id(value.as_deref(), name)? {
                            query.push(format!("{name}={}", encode(value)));
                        }
                    }
                    let mut path = agent_path("hold")?;
                    if !query.is_empty() {
                        path.push_str(&format!("?{}", query.join("&")));
                    }
                    (
                        delete(path),
                        format!("Lift the hold on Agent {}", need(&input.agent, "agent")?),
                    )
                }
                AgentChange::LowerClearance => {
                    let clearance = input.clearance.ok_or("clearance is required")?;
                    let body = ClearanceBody {
                        clearance,
                        reason: required_text(input.reason.as_deref(), "reason")?,
                        expires_in_secs: input.expires_in_secs,
                    };
                    (
                        put(agent_path("clearance")?, body_of(&body)),
                        format!(
                            "Hold Agent {} at clearance {}",
                            need(&input.agent, "agent")?,
                            shown(&clearance)
                        ),
                    )
                }
                AgentChange::RestoreClearance => (
                    delete(agent_path("clearance")?),
                    format!(
                        "Give Agent {} its own clearance back",
                        need(&input.agent, "agent")?
                    ),
                ),
                AgentChange::Quarantine => (
                    post(
                        format!("{base}/quarantine/{}", encode(need(&input.agent, "agent")?)),
                        body_of(&super::ReasonBody {
                            reason: Some(required_text(input.reason.as_deref(), "reason")?),
                        }),
                    ),
                    format!("Quarantine Agent {}", need(&input.agent, "agent")?),
                ),
                AgentChange::ReleaseQuarantine => (
                    post(
                        format!(
                            "{base}/quarantine/{}/release",
                            encode(need(&input.agent, "agent")?)
                        ),
                        body_of(&super::ReasonBody {
                            reason: Some(required_text(input.reason.as_deref(), "reason")?),
                        }),
                    ),
                    format!(
                        "Release Agent {} from quarantine: {}",
                        need(&input.agent, "agent")?,
                        required_text(input.reason.as_deref(), "reason")?
                    ),
                ),
                AgentChange::ReleaseQuarantineEverywhere => unreachable!("handled above"),
            };
            let draft = on_operation(
                operation,
                "agent.configure",
                call,
                format!("{summary} in Operation {operation}"),
            );
            let preview = match input.change {
                AgentChange::SetRole => Preview::AgentRole {
                    operation: operation.to_owned(),
                    role: need(&input.role, "role")?.to_owned(),
                },
                _ => Preview::None,
            };
            Ok((draft, preview))
        }
    ),
    proposal_tool!(
        "propose_charge_change",
        "Propose acknowledging that the person saw a charge fail its last turns \
                      (ends its attention item), or restarting a charge: its standing Run ends \
                      and its next turn starts in a fresh one given the logbook, after any turn \
                      under way. Nothing changes until the person confirms it in the app. Needs \
                      the control of the charge's scope (mission.control on an Operation, \
                      station.configure on a Station or M) and charge.converse.",
        ChargeChangeArgs,
        |input, _| {
            let scope = input.scope.as_str();
            let change = input.change.as_str();
            let (rights, action) = control_of(scope)?;
            Ok(Draft {
                summary: format!("{change} the charge {scope}"),
                call: post(format!("/v1/user/charges/{}/{change}", encode(scope)), None),
                scope: rights,
                action,
            })
        }
    ),
    proposal_tool!(
        "propose_class_authorization_revoke",
        "Propose revoking a class authorisation of an Operation. Nothing changes \
                      until the person confirms it in the app. Needs approval.class.",
        ClassAuthorizationRevokeArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let authorization = checked_id(&input.id, "id")?;
            Ok(on_operation(
                operation,
                "approval.class",
                delete(format!(
                    "/v1/user/operations/{}/class-authorizations/{}",
                    encode(operation),
                    encode(authorization)
                )),
                format!("Revoke class authorisation {authorization} in Operation {operation}"),
            ))
        }
    ),
    proposal_tool!(
        "propose_compartment_change",
        "Propose a change of a compartment: set its description, actions, floor \
                      and limits (put, body is the record, as record_form shows), remove it, \
                      cover a resource (put_cover) or uncover it, or read a subject in \
                      (put_read_in, optionally propagate) or out. Nothing changes until the \
                      person confirms it in the app. Needs compartment.manage on it (and \
                      access.manage to propagate a read-in).",
        CompartmentChangeArgs,
        |schema| {
            plain_body(schema, "body");
        },
        |input, _| {
            let compartment = checked_id(&input.id, "id")?;
            let base = format!("/v1/user/compartments/{}", encode(compartment));
            let (call, summary) = match input.change {
                CompartmentChange::Put => (
                    put(base, body_of(required_body(input.body.as_ref())?)),
                    "Set".to_owned(),
                ),
                CompartmentChange::Remove => (delete(base), "Remove".to_owned()),
                CompartmentChange::PutCover => (
                    put(
                        format!(
                            "{base}/covers/{}",
                            encode(need(&input.resource, "resource")?)
                        ),
                        None,
                    ),
                    format!(
                        "Cover {} (propagating to what lies under it) with",
                        need(&input.resource, "resource")?
                    ),
                ),
                CompartmentChange::RemoveCover => (
                    delete(format!(
                        "{base}/covers/{}",
                        encode(need(&input.resource, "resource")?)
                    )),
                    format!("Uncover {} from", need(&input.resource, "resource")?),
                ),
                CompartmentChange::PutReadIn => {
                    let subject = need(&input.subject, "subject")?;
                    let propagate = input.propagate;
                    let reach = if propagate == Some(false) {
                        "propagate no: only the subject itself"
                    } else {
                        "propagate yes (the default when it is left out): what the subject \
                         reaches is read in as well"
                    };
                    (
                        put(
                            format!("{base}/read-in/{}", encode(subject)),
                            propagate.and_then(|propagate| body_of(&PropagateBody { propagate })),
                        ),
                        format!("Read {subject} in ({reach}) to"),
                    )
                }
                CompartmentChange::RemoveReadIn => (
                    delete(format!(
                        "{base}/read-in/{}",
                        encode(need(&input.subject, "subject")?)
                    )),
                    format!("Read {} out of", need(&input.subject, "subject")?),
                ),
            };
            let draft = Draft {
                summary: format!("{summary} compartment {compartment}"),
                call,
                scope: Scope::Resource(format!("compartment:{compartment}")),
                action: "compartment.manage",
            };
            Ok((
                draft,
                if matches!(input.change, CompartmentChange::Put) {
                    Preview::Compartment(compartment.to_owned())
                } else {
                    Preview::None
                },
            ))
        }
    ),
    proposal_tool!(
        "propose_green_ink",
        "Propose the person's decision on a request waiting for green ink: approve, \
                      reject (with a reason), rework (a note back to the Agent), say (a message \
                      to the Agent, the request stays pending), answer (answers to a request's \
                      form), rearm (open an expired or rejected one again) or revoke an approval. \
                      Only the person signs: their Confirm is the signature, as theirs; you never do. body holds \
                      what the route takes (approve: note, option, answers, expires_in_secs; \
                      answer: answers; reject and revoke: reason; rework: note; say: text; \
                      rearm: note, expires_in_secs). Nothing changes until the person confirms \
                      it in the app. Needs approval.decide.",
        GreenInkArgs,
        |schema| {
            plain_body(schema, "body");
        },
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let request = checked_id(&input.request_id, "request_id")?;
            let change = input.change.as_str();
            let empty = RecordBody(GreenInkBody::default());
            let body = input.body.as_ref().unwrap_or(&empty);
            let draft = on_operation(
                operation,
                "approval.decide",
                post(
                    format!(
                        "/v1/user/operations/{}/green-ink/{}/{change}",
                        encode(operation),
                        encode(request)
                    ),
                    body_of(body),
                ),
                format!(
                    "{change} green ink request {request} in Operation {operation}: {}",
                    shown(body)
                ),
            );
            Ok((
                draft,
                Preview::GreenInk(GreenInkPreview {
                    operation: operation.to_owned(),
                    request: request.to_owned(),
                    change: input.change,
                    option: body.0.option.known().cloned(),
                    expires_in_secs: body.0.expires_in_secs.known().copied(),
                }),
            ))
        }
    ),
    proposal_tool!(
        "propose_key_revoke",
        "Propose revoking one of the person's own API keys, by the id keys lists. \
                      Nothing changes until the person confirms it in the app; the route lets a \
                      person revoke their own keys and an account manager anyone's.",
        KeyRevokeArgs,
        |input, _| {
            let key = checked_id(&input.id, "id")?;
            let draft = Draft {
                summary: format!("Revoke API key {key}"),
                call: delete(format!("/v1/user/keys/{}", encode(key))),
                scope: Scope::Resource("config:accounts".to_owned()),
                action: ROUTE_DECIDES,
            };
            Ok((draft, Preview::Key(key.to_owned())))
        }
    ),
    proposal_tool!(
        "propose_agent_link_revoke",
        "Propose revoking one of the person's links to their own agents, by the \
                      link_id agent_links lists. Nothing changes until the person confirms it in \
                      the app; then the link closes and the tool tokens given to its agent are \
                      withdrawn at once. The route lets a person revoke their own links and an \
                      account manager anyone's.",
        AgentLinkRevokeArgs,
        |input, _| {
            let link = checked_id(&input.link_id, "link_id")?;
            Ok(Draft {
                summary: format!("Revoke the link {link} to the person's own agent"),
                call: delete(format!("/v1/user/assistant/agent-links/{}", encode(link))),
                scope: Scope::Resource("config:assistant".to_owned()),
                action: ROUTE_DECIDES,
            })
        }
    ),
    proposal_tool!(
        "propose_agent_link_accept",
        "Propose confirming a pending link to the person's own agent, by the \
                      link_id agent_links lists, once the person has checked in the app that \
                      the peer ID is their relay's. A pending link connects and is given no \
                      tools; nothing changes until the person confirms the proposal.",
        AgentLinkAcceptArgs,
        |input, _| {
            let link = checked_id(&input.link_id, "link_id")?;
            let draft = Draft {
                summary: format!("Confirm the pending link {link} to the person's own agent"),
                call: post(
                    format!("/v1/user/assistant/agent-links/{}/confirm", encode(link)),
                    None,
                ),
                scope: Scope::Resource("config:assistant".to_owned()),
                action: "assistant.own_agent",
            };
            Ok((draft, Preview::Link(link.to_owned())))
        }
    ),
    proposal_tool!(
        "propose_library_approval",
        "Propose approving a library a Station found, by the file and digest \
                      libraries shows and the trust to give it (body: {file, digest, trust}). \
                      The proposal previews what will change. The person's Confirm applies it \
                      if the library and the Station's record still match the preview. \
                      Needs plugin.manage and station.read.",
        LibraryApprovalArgs,
        |schema| {
            plain_body(schema, "body");
        },
        |input, _| {
            let station = checked_id(&input.station_id, "station_id")?;
            let body = &input.body;
            let file = checked_id(&body.file, "file")?;
            let digest = checked_id(&body.digest, "digest")?;
            let trust = body.trust.as_str();
            let admits = match body.trust {
                LibraryTrust::Pin => "exactly these bytes",
                LibraryTrust::Publisher => {
                    "any library for this file name that the same publisher key signs, not only \
                     these bytes"
                }
            };
            let draft = Draft {
                summary: format!(
                    "Approve library {file} (digest {digest}) on Station {station} with \
                     trust {trust}, which admits {admits}."
                ),
                call: post(
                    format!("/v1/user/stations/{}/libraries/approve", encode(station)),
                    body_of(body),
                ),
                scope: Scope::Resource("config:plugin".to_owned()),
                action: "plugin.manage",
            };
            Ok((draft, Preview::Library))
        }
    ),
    proposal_tool!(
        "propose_mcp_tools",
        "Propose listing a configured MCP server's tools on a named Station. \
                      Only after the person confirms does the Station start the server's \
                      configured command, list its tools and stop it. Needs config.read on config:mcp.",
        McpToolsArgs,
        |input, _| {
            let name = checked_id(&input.name, "name")?;
            let station = checked_id(&input.station_id, "station_id")?;
            if !ai6::ConfigScope::is_plain(station) {
                return Err("station_id is not a valid Station identifier".to_owned());
            }
            Ok(Draft {
                summary: format!(
                    "List tools for MCP server {name} on Station {station}. Confirming starts \
                     the server's configured command there, lists its tools and stops it"
                ),
                call: post(
                    format!("/v1/user/mcp/{}/tools", encode(name)),
                    body_of(&StationBody {
                        station_id: station,
                    }),
                ),
                scope: Scope::Resource("config:mcp".to_owned()),
                action: "config.read",
            })
        }
    ),
    proposal_tool!(
        "propose_mission_decision",
        "Propose a decision on a Mission: settle it with a reason (settle), \
                      withdraw it while it is queued (withdraw, optionally a note), rename its \
                      handle (rename), give a verdict (verdict, with note), decide a \
                      verification (verify: decision, reason, optionally amendment), ask for a \
                      probe (probe), or overrule a review gate (overrule: gate plan or output, \
                      decision as the review's panel offers, reason). Nothing changes until \
                      the person confirms it in the app. Needs mission.control (settle, \
                      withdraw, rename), mission.verify (verdict, verify, probe) or \
                      mission.review (overrule).",
        MissionDecisionArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let mission = checked_id(&input.mission_id, "mission_id")?;
            let base = format!(
                "/v1/user/operations/{}/missions/{}",
                encode(operation),
                encode(mission)
            );
            let reason = || required_text(input.reason.as_deref(), "reason");
            let decision = || required_text(input.decision.as_deref(), "decision");
            let (path, body, action) = match input.change {
                MissionDecision::Settle => (
                    format!("{base}/settle"),
                    body_of(&super::ReasonBody {
                        reason: Some(reason()?),
                    }),
                    "mission.control",
                ),
                MissionDecision::Withdraw => (
                    format!("{base}/withdraw"),
                    body_of(&NoteBody {
                        note: input.note.as_deref(),
                    }),
                    "mission.control",
                ),
                MissionDecision::Rename => (
                    format!("{base}/rename"),
                    body_of(&HandleBody {
                        handle: required_text(input.handle.as_deref(), "handle")?,
                    }),
                    "mission.control",
                ),
                MissionDecision::Verdict => (
                    format!("{base}/verdict"),
                    body_of(&VerdictBody {
                        verdict: required_text(input.verdict.as_deref(), "verdict")?,
                        note: input.note.as_deref(),
                    }),
                    "mission.verify",
                ),
                MissionDecision::Verify => (
                    format!("{base}/verify"),
                    body_of(&DecisionBody {
                        decision: decision()?,
                        reason: reason()?,
                        amendment: input.amendment.as_deref(),
                    }),
                    "mission.verify",
                ),
                MissionDecision::Probe => (format!("{base}/probe"), None, "mission.verify"),
                MissionDecision::Overrule => {
                    let gate = input.gate.ok_or("gate is required")?.as_str();
                    (
                        format!("{base}/reviews/{}/overrule", encode(&gate)),
                        body_of(&DecisionBody {
                            decision: decision()?,
                            reason: reason()?,
                            amendment: None,
                        }),
                        "mission.review",
                    )
                }
            };
            let change = input.change.as_str();
            Ok(on_operation(
                operation,
                action,
                post(path, body),
                format!("{change} Mission {mission} in Operation {operation}"),
            ))
        }
    ),
    proposal_tool!(
        "propose_mission_delete",
        "Propose deleting settled Missions (done or failed) with everything the \
                      Registry keeps by them: their Runs, final reports, ledger, usage, \
                      reviews, linked issues and green ink requests. A handle is never given \
                      again and the audit log stays. Give one Mission or several; the card \
                      lists each. A Mission that is queued or working, or has a live Run, is \
                      refused when the person confirms. Nothing is deleted until the person \
                      confirms it in the app. Needs mission.delete on the Operation.",
        MissionDeleteArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let missions = &input.mission_ids;
            if missions.is_empty() {
                return Err("mission_ids is required: at least one Mission".to_owned());
            }
            for mission in missions {
                if !ai6::directorates::section_00::assistant::valid_identity(mission) {
                    return Err("mission_ids holds an identifier that is not valid".to_owned());
                }
            }
            let what = "its Runs, final reports, ledger, usage, reviews, linked issues and \
                        green ink requests";
            let base = format!("/v1/user/operations/{}/missions", encode(operation));
            let (call, summary) = if let [mission] = missions.as_slice() {
                (
                    delete(format!("{base}/{}", encode(mission))),
                    format!(
                        "Delete Mission {mission} in Operation {operation}: {what} go with it, \
                         and its handle is never given again"
                    ),
                )
            } else {
                (
                    post(
                        format!("{base}/delete"),
                        body_of(&MissionsBody { missions }),
                    ),
                    format!(
                        "Delete {} Missions in Operation {operation}: {}. For each, {what} go \
                         with it, and its handle is never given again",
                        missions.len(),
                        missions.join(", ")
                    ),
                )
            };
            Ok(on_operation(operation, "mission.delete", call, summary))
        }
    ),
    proposal_tool!(
        "propose_run_delete",
        "Propose deleting an ended or lost Run (by its AI6 ID, as a Mission's \
                      history shows it) with its final report, harness context and share of \
                      its Mission's usage; the Mission stays. A live Run is refused when the \
                      person confirms. Nothing is deleted until the person confirms it in the \
                      app. Needs run.delete on the Run's Operation.",
        RunDeleteArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let run = checked_id(&input.run_id, "run_id")?;
            Ok(on_operation(
                operation,
                "run.delete",
                delete(format!("/v1/user/runs/{}", encode(run))),
                format!(
                    "Delete Run {run} of Operation {operation}: its final report, harness \
                     context and share of its Mission's usage go with it; the Mission stays"
                ),
            ))
        }
    ),
    proposal_tool!(
        "propose_mission_backfill",
        "Propose recovering an Operation's historical Mission Reports and links \
                      from the Registry: closed Reports filed from finished Missions' retained \
                      final messages, and Mission links restored on older Reports. Safe to run \
                      again, since a second run files nothing new; each run is audited. Nothing \
                      changes until the person confirms it in the app. Needs mission.control \
                      on the Operation.",
        MissionBackfillArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            Ok(on_operation(
                operation,
                "mission.control",
                post(
                    format!(
                        "/v1/user/operations/{}/missions/backfill",
                        encode(operation)
                    ),
                    None,
                ),
                format!("Backfill the historical Mission Reports of Operation {operation}"),
            ))
        }
    ),
    proposal_tool!(
        "propose_oo_preferences",
        "Propose replacing the person's own Outer Office preferences (theme, \
                      wallpaper, polling, page sizes and the other [oo] settings, as the \
                      oo_preferences tool shows them). The route replaces the whole record, so \
                      send the complete object: read oo_preferences first and change only what \
                      the person asked for. The card shows each changed field before and \
                      after; nothing changes until the person confirms it in the app. \
                      [oo.assets] is the deployment's and is refused.",
        OoPreferencesArgs,
        |schema| {
            plain_body(schema, "body");
        },
        |input, _| {
            let body = input.body.0.clone().into_json();
            let draft = Draft {
                summary: "Replace the person's Outer Office preferences".to_owned(),
                call: put("/v1/user/oo-preferences".to_owned(), Some(opaque(body))),
                scope: Scope::Resource("config:accounts".to_owned()),
                action: ROUTE_DECIDES,
            };
            Ok((draft, Preview::Preferences))
        }
    ),
    proposal_tool!(
        "propose_pool_change",
        "Propose a change of an account pool: lift an account's provider limit \
                      (clear_limit), ask for a fresh read of its usage (read_usage), forget its \
                      login, or add or remove a Station its login is kept on. Without \
                      operation_id, clear_limit is on your own Moneypenny's pools. Nothing \
                      changes until the person confirms it in the app. Needs pool.manage on the \
                      Operation (pool.read for read_usage; config.manage on her settings for \
                      her own pools).",
        PoolChangeArgs,
        |schema| {
            plain_body(schema, "body");
        },
        |input, _| {
            let pool = checked_id(&input.pool, "pool")?;
            let account = checked_id(&input.account, "account")?;
            let tail = format!("{}/{}", encode(pool), encode(account));
            let Some(operation) =
                checked_optional_id(input.operation_id.as_deref(), "operation_id")?
            else {
                if !matches!(input.change, PoolChange::ClearLimit) {
                    return Err("operation_id is required for that change".to_owned());
                }
                return Ok(Draft {
                    summary: format!("Lift the limit of account {pool}/{account} of her pools"),
                    call: post(format!("/v1/user/assistant/pools/{tail}/clear-limit"), None),
                    scope: Scope::Resource("config:assistant".to_owned()),
                    action: "config.manage",
                });
            };
            let base = format!("/v1/user/operations/{}/pools/{tail}", encode(operation));
            let (call, action) = match input.change {
                PoolChange::ClearLimit => {
                    (post(format!("{base}/clear-limit"), None), "pool.manage")
                }
                PoolChange::ReadUsage => (post(format!("{base}/usage"), None), "pool.read"),
                PoolChange::ForgetLogin => (delete(format!("{base}/login")), "pool.manage"),
                PoolChange::AddLoginStation => {
                    let given = &required_body(input.body.as_ref())?.0;
                    if let Some(field) = given.extras.0.keys().next() {
                        return Err(format!("body takes station, not {field:?}"));
                    }
                    let station = checked_id(
                        given.station.known().ok_or("station is required")?,
                        "station",
                    )?;
                    return Ok(on_operation(
                        operation,
                        "pool.manage",
                        post(
                            format!("{base}/login/stations"),
                            body_of(&LoginStationRequest { station }),
                        ),
                        format!(
                            "Copy the model login of account {pool}/{account} to Station \
                             {station} in Operation {operation}: a Station that holds it seals \
                             a copy to {station} at its next check-in"
                        ),
                    ));
                }
                PoolChange::RemoveLoginStation => (
                    delete(format!(
                        "{base}/login/stations/{}",
                        encode(need(&input.station, "station")?)
                    )),
                    "pool.manage",
                ),
            };
            let change = input.change.as_str();
            Ok(on_operation(
                operation,
                action,
                call,
                format!("{change} for account {pool}/{account} in Operation {operation}"),
            ))
        }
    ),
    proposal_tool!(
        "propose_report_change",
        "Propose a change of a Report: reopen it (reopen, with a reason), set its \
                      markings (mark, body {classification, handling, compartments, tearline}), \
                      assess it (assess, body {assessment, reason, ...} as the Reports page \
                      takes it), or grant or revoke a person's clearance (grant_clearance, \
                      with subject and classification; revoke_clearance). The Report's scope \
                      is read from the Report. Nothing changes until the person confirms \
                      it in the app. Needs mission.control on its Operation (station.configure \
                      on a Station or M) and reading its content; access.manage for clearances.",
        ReportChangeArgs,
        |schema| {
            plain_body(schema, "body");
        },
        |input, _| {
            if matches!(
                input.change,
                ReportChange::GrantClearance | ReportChange::RevokeClearance
            ) {
                let subject = need(&input.subject, "subject")?;
                let clearance = format!("/v1/reports/clearances/{}", encode(subject));
                let (call, summary) = if matches!(input.change, ReportChange::GrantClearance) {
                    let level = input
                        .classification
                        .as_deref()
                        .ok_or("classification is required")?;
                    (
                        put(
                            clearance,
                            body_of(&ClassificationBody {
                                classification: level,
                            }),
                        ),
                        format!("Grant {subject} the clearance {level}"),
                    )
                } else {
                    (
                        delete(clearance),
                        format!("Revoke the clearance of {subject}"),
                    )
                };
                return Ok((
                    Draft {
                        summary,
                        call,
                        scope: Scope::Resource("config:reports".to_owned()),
                        action: "access.manage",
                    },
                    Preview::None,
                ));
            }
            // Whose control the change needs is read from the Report as the person is proposing it
            // ([`super::resolve`]), never taken from what she says; until then nothing is held that
            // anyone has.
            let (rights, action) = (
                Scope::Resource("report:scope-not-read".to_owned()),
                "mission.control",
            );
            let id = need(&input.id, "id")?;
            let report = format!("/v1/reports/{}", encode(id));
            let (call, summary) = match input.change {
                ReportChange::Reopen => (
                    post(
                        format!("{report}/reopen"),
                        body_of(&super::ReasonBody {
                            reason: Some(required_text(input.reason.as_deref(), "reason")?),
                        }),
                    ),
                    "Reopen",
                ),
                ReportChange::Mark => (
                    put(
                        format!("{report}/markings"),
                        body_of(required_body(input.body.as_ref())?),
                    ),
                    "Mark",
                ),
                ReportChange::Assess => (
                    put(
                        format!("{report}/assessment"),
                        body_of(required_body(input.body.as_ref())?),
                    ),
                    "Assess",
                ),
                ReportChange::GrantClearance | ReportChange::RevokeClearance => {
                    unreachable!("handled above")
                }
            };
            let draft = Draft {
                summary: format!("{summary} Report {id}"),
                call,
                scope: rights,
                action,
            };
            Ok((
                draft,
                Preview::Report {
                    id: id.to_owned(),
                    change: input.change,
                },
            ))
        }
    ),
    proposal_tool!(
        "propose_resources_apply",
        "Propose applying several roster records at once (records: a list of \
                      {kind, key, definition}; kind is operations, agents, roles, covers or \
                      assistant, as propose_roster_edit takes them), all or none, at most as \
                      many as the deployment allows. The proposal shows what each record would \
                      create or change and what it loosens. Nothing changes until the person \
                      confirms it in the app. Needs roster.manage.",
        ResourcesApplyArgs,
        |schema| {
            plain_items(schema, "records");
        },
        |input, _| {
            let records = &input.records;
            if records.is_empty() {
                return Err("records is a list of at least one record".to_owned());
            }
            let mut assistant = Vec::new();
            for (index, record) in records.iter().enumerate() {
                checked_id(&record.key, "key")
                    .map_err(|reason| format!("records[{index}].{reason}"))?;
                if record.kind.0 == "assistant" {
                    let definition =
                        serde_json::to_value(&record.definition).expect("a definition is JSON");
                    assistant.push(
                        assistant_record(&record.key, &definition)
                            .map_err(|reason| format!("records[{index}]: {reason}"))?,
                    );
                }
            }
            let draft = Draft {
                summary: format!("Apply {} roster records at once", records.len()),
                call: post(
                    "/v1/user/resources/apply".to_owned(),
                    body_of(&ResourcesBody {
                        records,
                        dry_run: false,
                    }),
                ),
                scope: Scope::Resource("config:roster".to_owned()),
                action: "roster.manage",
            };
            Ok(Planned {
                draft,
                preview: Preview::Apply {
                    records: records.len(),
                },
                assistant,
            })
        }
    ),
    proposal_tool!(
        "propose_sleeper",
        "Propose acting on an Operation's Sleeper: authorize its current \
                      definition, revoke that, fire it now (optionally superseding a Run in \
                      flight), or disable or enable it. Nothing changes until the person \
                      confirms it in the app. Needs mission.control.",
        SleeperArgs,
        |input, _| {
            let operation = checked_id(&input.operation_id, "operation_id")?;
            let name = checked_id(&input.name, "name")?;
            let change = input.change.as_str();
            let body = if matches!(input.change, SleeperAction::Fire) {
                body_of(&FireBody {
                    supersede: input.supersede.unwrap_or(false),
                })
            } else {
                None
            };
            Ok(on_operation(
                operation,
                "mission.control",
                post(
                    format!(
                        "/v1/user/operations/{}/sleepers/{}/{change}",
                        encode(operation),
                        encode(name)
                    ),
                    body,
                ),
                format!("{change} Sleeper {name} in Operation {operation}"),
            ))
        }
    ),
];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{MORE, opaque};

    #[test]
    fn open_request_bodies_reach_the_gateway_as_supplied() {
        for (tool, mut input, body) in [
            (
                "propose_agent_change",
                json!({"operation_id":"G","change":"set_role","role":"reader"}),
                json!({"id":"reader","purpose":null,"deliverables":["branch",7],"extra":{"count":1.0}}),
            ),
            (
                "propose_compartment_change",
                json!({"id":"readers","change":"put"}),
                json!({"description":"Readers","actions":false,"limits":{"new":[true,null]}}),
            ),
            (
                "propose_green_ink",
                json!({"operation_id":"G","request_id":"green","change":"approve"}),
                json!({"note":"Approved","expires_in_secs":"later","option":null,"extra":true}),
            ),
            (
                "propose_report_change",
                json!({"id":"r1","change":"mark"}),
                json!({"classification":null,"compartments":["readers",7],"tearline":{"text":"Summary","new":true}}),
            ),
        ] {
            input["body"] = body.clone();
            let draft = MORE
                .iter()
                .find(|entry| entry.name == tool)
                .unwrap()
                .draft(&input, "p1", None)
                .unwrap();
            assert_eq!(draft.call.body, Some(opaque(body)), "{tool}");
        }
    }

    #[test]
    fn proposal_text_keeps_literal_data_uris() {
        let draft = MORE.iter().find(|entry| entry.name == "propose_mission_decision").unwrap()
            .draft(
                &json!({"operation_id":"G","mission_id":"mission","change":"withdraw","note":"data:;base64,QQ=="}),
                "p1",
                None,
            )
            .unwrap();
        assert_eq!(
            draft.call.body,
            Some(opaque(json!({"note":"data:;base64,QQ=="})))
        );
    }
}
