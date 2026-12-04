//! The bodies a person sends to create, rename, verify and give a verdict on a Mission, and what
//! the gateway answers, each declared once for Universal Exports and `ai6ctl`.

use serde::{Deserialize, Serialize};

use crate::{MissionVerdict, ReviewChoice};

/// The item a Mission follows up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FollowedIssue {
    /// The tracker instance, a key under the Operation's `sources`.
    pub tracker: String,
    /// The provider-local item ID.
    pub item: String,
}

/// The issue a Mission is created with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewMissionIssue {
    /// The tracker instance to create it in.
    pub tracker: String,
    /// Its title; the Mission's title when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Its body; the Mission's instructions when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

/// What `POST /v1/user/operations/{operation_id}/missions` takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateMission {
    /// The brief's title.
    pub title: String,
    /// The brief's instructions.
    pub prompt: String,
    /// The Agent that takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// The role it asks for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Its tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// The Stations it is limited to; empty adds no limit.
    #[serde(default)]
    pub stations: Vec<String>,
    /// The review policy per gate, `none` included; naming one needs `mission.review`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewChoice>,
    /// An item of one of the Operation's Sources, with a Mission of its own, that this Mission
    /// follows up: it is numbered by the item and linked to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<FollowedIssue>,
    /// An issue to create for this Mission, which then enters numbered by it and linked to it;
    /// needs `issue.create`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create_issue: Option<NewMissionIssue>,
    /// What the Mission is to deliver, each `kind` or `kind:target`, beyond its role's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deliverables: Vec<String>,
    /// The handle the Mission is to have, in place of the Operation's next number. It follows
    /// the rename rules and is refused when any Mission was ever given it; it cannot be asked
    /// for beside `issue` or `create_issue`, which number the Mission by the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
}

/// What creating a Mission answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionCreated {
    /// The Operation.
    pub operation_id: String,
    /// The Mission's UID; none yet while it waits for the issue it is created with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission_id: Option<String>,
    /// What it is called; none yet while it waits for the issue it is created with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    /// The approved issue proposal the Headquarters Station creates the issue from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<String>,
    /// Where the Mission stands, `queued` or `waiting`.
    pub state: String,
}

/// What renaming a Mission takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameMission {
    /// What it is to be called.
    pub handle: String,
}

/// What renaming a Mission answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenamedMission {
    /// The Operation.
    pub operation_id: String,
    /// The Mission's UID, which the rename leaves as it is.
    pub mission_id: String,
    /// What it is called now.
    pub handle: String,
    /// What it was called; it still names the Mission.
    pub previous: String,
}

/// What a verdict on a finished run takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerdictRequest {
    /// `confirmed`, `disputed` or `failed-verification`.
    pub verdict: String,
    /// Why, for the record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A verdict as recorded, with the run it is on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GivenVerdict {
    /// The Operation.
    pub operation_id: String,
    /// The Mission's UID.
    pub mission_id: String,
    /// The run it is on.
    pub number: u32,
    /// AI6's Run ID of that run.
    pub run_id: String,
    /// What was found, by whom and when.
    #[serde(flatten)]
    pub verdict: MissionVerdict,
}

/// What a decision on a verifying Mission takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyRequest {
    /// `done`, `redispatch` or `failed`.
    pub decision: String,
    /// Why, for the record and for the next run when it is redispatched.
    pub reason: String,
    /// For a redispatch, what the next run is told beyond its brief and the reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amendment: Option<String>,
}

/// A decision on a verifying Mission as recorded, with the run it is on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GivenDecision {
    /// The Operation.
    pub operation_id: String,
    /// The Mission's UID.
    pub mission_id: String,
    /// The run it is on.
    pub number: u32,
    /// AI6's Run ID of that run.
    pub run_id: String,
    /// `done`, `redispatch` or `failed`.
    pub decision: String,
    /// Why, by whom and when.
    #[serde(flatten)]
    pub verdict: MissionVerdict,
}

/// A claimed Mission an operator settled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettledMission {
    /// The Operation.
    pub operation_id: String,
    /// The Mission.
    pub mission_id: String,
    /// The Station that held the claim.
    pub station_id: String,
    /// Always `failed`: the brief as filed.
    pub state: String,
}
