//! What another Operation may read of a Mission, as the Registry holds it: its status, with no
//! text, and its product: the filed outcome, the CX report and the refs.

use serde::{Deserialize, Serialize};

use super::backend::RegistryBackend;
use super::mission_issues::OutboxKind;
use super::outcome::{Kept, MissionOutcome, kept};
use super::runs::{RunRecord, RunStatus};
use super::store::{FiledBrief, Lease};
use crate::bounds::Limit;

/// Marks a text cut at a compartment's `max_product_bytes`.
pub const CUT_MARKER: &str = "… [cut]";

/// What any holder of `mission.status` sees of a Mission: its ID, Operation, state, role, Agent
/// codename, runs, creation time and why it is blocked. Never a brief, a Run ID, a
/// Station, a Theater, a safe house, a launch manifest, usage or cost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionStatus {
    /// The Mission's ID.
    pub mission: String,
    /// The Operation it belongs to.
    pub operation: Option<String>,
    /// `new`, `held`, `claimed`, `done` or `failed`.
    pub state: String,
    /// The role of its Agent.
    pub role: Option<String>,
    /// The Agent codename: the one holding the claim, else the one the outcome names, else the
    /// brief's.
    pub agent: Option<String>,
    /// How many times it was claimed, or the claim's attempt number while claimed.
    pub attempts: u32,
    /// When the brief was created.
    pub created: String,
    /// Why it is not moving: `held`, `parked` or `lost`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
}

/// The keys of a filed outcome another Operation may read, cut. An outcome also holds Run IDs
/// and where the work ran, which are not part of a product.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutcomeProduct {
    /// How it ended.
    pub state: String,
    /// The branch the work is on; `null` when the outcome says there is none.
    #[serde(
        default,
        deserialize_with = "kept",
        skip_serializing_if = "Option::is_none"
    )]
    pub branch: Kept<String>,
    /// Why it did not end well.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What the work did, in a line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// The branch and commit a Mission's work is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductRefs {
    /// The branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The commit of its last checkpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// A Mission's status and what it produced, each text within the reader's limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionProduct {
    /// See [`MissionStatus::mission`].
    pub mission: String,
    /// See [`MissionStatus::operation`].
    pub operation: Option<String>,
    /// See [`MissionStatus::state`].
    pub state: String,
    /// See [`MissionStatus::role`].
    pub role: Option<String>,
    /// See [`MissionStatus::agent`].
    pub agent: Option<String>,
    /// See [`MissionStatus::attempts`].
    pub attempts: u32,
    /// See [`MissionStatus::created`].
    pub created: String,
    /// See [`MissionStatus::blocked`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    /// The filed outcome's readable keys, cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_untrusted: Option<OutcomeProduct>,
    /// The CX report the Mission filed last, cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cx_report_untrusted: Option<String>,
    /// Its branch, and the branch and commit of its last checkpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refs: Option<ProductRefs>,
    /// What every answer holding another Operation's text says of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// What any holder of `mission.status` sees of `filed`.
pub fn mission_status(registry: &dyn RegistryBackend, filed: &FiledBrief) -> MissionStatus {
    let key = filed.brief.key();
    let lease = (filed.state == "claimed")
        .then(|| registry.lease(&key).ok().flatten())
        .flatten();
    let held = lease.as_ref().map(Lease::meta);
    let agent = held
        .and_then(|meta| meta.agent.clone())
        .or_else(|| {
            filed
                .outcome
                .as_ref()
                .and_then(MissionOutcome::agent)
                .map(str::to_owned)
        })
        .or_else(|| filed.brief.agent.clone());
    MissionStatus {
        agent,
        attempts: lease.as_ref().map_or(filed.runs, Lease::number),
        blocked: blocked_reason(registry, filed).map(str::to_owned),
        created: filed.brief.created.clone(),
        mission: key,
        operation: filed.brief.operation.clone(),
        role: held
            .and_then(|meta| meta.role().map(str::to_owned))
            .or_else(|| filed.brief.role.clone()),
        state: filed.state.clone(),
    }
}

/// The latest Run of Mission `key`.
fn latest_run(registry: &dyn RegistryBackend, key: &str) -> Option<RunRecord> {
    registry
        .runs()
        .ok()?
        .into_iter()
        .filter(|run| run.mission_id == key)
        .max_by_key(|run| run.number)
}

/// Why a Mission is not moving, as a word: held by vetting, or its Run parked or lost.
fn blocked_reason(registry: &dyn RegistryBackend, filed: &FiledBrief) -> Option<&'static str> {
    if filed.state == "held" {
        return Some("held");
    }
    if filed.state != "claimed" {
        return None;
    }
    match latest_run(registry, &filed.brief.key())?.status {
        RunStatus::Parked => Some("parked"),
        RunStatus::Lost => Some("lost"),
        _ => None,
    }
}

/// `filed`'s status and what it produced, each text within `limit` bytes: `outcome_untrusted`,
/// `cx_report_untrusted` and `refs` (its branch, and the branch and commit of its last
/// checkpoint). A field the Registry does not hold is left out.
pub fn mission_product(
    registry: &dyn RegistryBackend,
    filed: &FiledBrief,
    limit: Limit,
) -> MissionProduct {
    let key = filed.brief.key();
    let status = mission_status(registry, filed);
    let outcome_untrusted = filed.outcome.as_ref().map(|outcome| {
        let ended = outcome.as_ended();
        OutcomeProduct {
            branch: ended.and_then(|ended| {
                ended
                    .branch
                    .as_ref()
                    .map(|branch| branch.as_deref().map(|branch| cut(branch, limit)))
            }),
            reason: outcome.reason().map(|reason| cut(reason, limit)),
            state: cut(outcome.state(), limit),
            summary: ended
                .and_then(|ended| ended.summary.as_deref())
                .map(|summary| cut(summary, limit)),
        }
    });
    let report = registry
        .outbox_entries(Some(&key))
        .unwrap_or_default()
        .into_iter()
        .rfind(|entry| entry.kind == OutboxKind::Report);
    let mut refs = ProductRefs {
        branch: filed
            .outcome
            .as_ref()
            .and_then(MissionOutcome::branch)
            .map(str::to_owned),
        commit: None,
    };
    if let Some(checkpoint) = latest_run(registry, &key).and_then(|run| run.checkpoint) {
        refs.branch = Some(checkpoint.branch);
        refs.commit = Some(checkpoint.commit);
    }
    MissionProduct {
        agent: status.agent,
        attempts: status.attempts,
        blocked: status.blocked,
        created: status.created,
        cx_report_untrusted: report.map(|report| cut(&report.body, limit)),
        mission: status.mission,
        note: None,
        operation: status.operation,
        outcome_untrusted,
        refs: (refs.branch.is_some() || refs.commit.is_some()).then_some(refs),
        role: status.role,
        state: status.state,
    }
}

/// `text` within `limit` bytes, marked when cut.
fn cut(text: &str, limit: Limit) -> String {
    if limit.allows(text.len()) {
        return text.to_owned();
    }
    let mut end = limit.or_max();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{CUT_MARKER}", &text[..end])
}
