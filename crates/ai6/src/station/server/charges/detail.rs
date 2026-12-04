//! What a charge's events say: one struct for each kind of event, so the Agent is shown named
//! fields in a fixed order, and the Station reads them as such.

use std::fmt;

use serde::Serialize;

use super::super::resources;
use super::area::{AreaSummary, ReportDuty, StuckDetail};
use crate::directorates::m::deliverables::Deliverable;
use crate::directorates::registry::cables::CableDelivery;
use crate::directorates::registry::runs::{Evidence, MissionVerdict};

/// A reply as a tool answers it: one line of JSON.
#[cfg(feature = "cables-mcp")]
pub(super) fn reply<T: Serialize + ?Sized>(value: &T) -> Result<String, String> {
    serde_json::to_string(value).map_err(|error| error.to_string())
}

/// What an event is about; the kind of event says which it is.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(in crate::station::server) enum Detail {
    /// A Cable delivered to the charge.
    Cable(Delivered),
    /// An Operation's request of a Station, or a Station's answer.
    Request(resources::Detail),
    /// A person's word, or a restart.
    Control(Control),
    /// A Mission that entered `verifying`.
    Verifying(RunDetail),
    /// A Mission, or a charge, judged stuck.
    Stuck(StuckDetail),
    /// A condition of the Station, the Sources or an Agent.
    Health(Health),
    /// The open Reports to assess.
    Reports(ReportDuty),
    /// The timer's look at the area.
    Timer(Timer),
    /// A last turn that failed.
    Retry(Retry),
    /// Why triage woke the charge's own Agent.
    Triage(Triage),
}

/// A delivered Cable, which has no `Debug` of its own.
#[derive(Serialize)]
#[serde(transparent)]
pub(in crate::station::server) struct Delivered(pub(super) CableDelivery);

impl fmt::Debug for Delivered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Delivered({})", self.0.cable_id)
    }
}

/// What a control said.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(in crate::station::server) enum Control {
    /// A person asked for the standing Run to end and the next turn to start fresh.
    Restart {
        by: String,
        restart: bool,
        asked_at: f64,
    },
    /// A person's word, or a plain wake.
    Note {
        by: String,
        note: String,
        asked_at: f64,
    },
}

/// A Run as a charge reads it to verify: its brief and final report (untrusted text), what it was
/// to deliver, what the probes found, and what has been decided or recommended.
#[derive(Debug, Clone, Serialize)]
pub(in crate::station::server) struct RunDetail {
    pub(super) mission: String,
    pub(super) handle: Option<String>,
    pub(super) number: u32,
    pub(super) station: String,
    pub(super) state: Option<String>,
    pub(super) agent: Option<String>,
    pub(super) brief: Option<BriefText>,
    pub(super) final_report: Option<String>,
    pub(super) deliverables: Vec<Deliverable>,
    pub(super) evidence: Vec<Evidence>,
    pub(super) verdict: Option<MissionVerdict>,
    pub(super) recommendation: Option<MissionVerdict>,
}

/// The title and the body of a brief.
#[derive(Debug, Clone, Serialize)]
pub(super) struct BriefText {
    pub(super) title: String,
    pub(super) body: String,
}

/// A condition a charge is told of; `flag` names it and `tool` the tool that answers it.
#[derive(Debug, Serialize)]
#[serde(tag = "flag", rename_all = "kebab-case")]
pub(in crate::station::server) enum Health {
    /// A Run that has made no progress for the charge's `stall_after`.
    RunStalled {
        mission: String,
        operation: Option<String>,
        agent: Option<String>,
        state: &'static str,
        quiet_secs: Option<u64>,
        tool: &'static str,
    },
    /// A Source poll that is not finishing.
    SourcePollFrozen {
        source: String,
        since: f64,
        why: String,
        tool: &'static str,
    },
    /// A Sleeper's approved order with a window unfired.
    SleeperUnsettled {
        operation: String,
        sleeper: String,
        since: f64,
        window: i64,
        why: String,
        tool: &'static str,
    },
    /// A tracker instance that does not take writes.
    SourceWriteFailing {
        source: String,
        since: f64,
        why: String,
        tool: &'static str,
    },
    /// An Agent held back.
    Quarantine {
        agent: String,
        operation: Option<String>,
        reason: String,
        by: String,
        lanes: Vec<Lane>,
    },
    /// A Station that stopped checking in.
    StationDark { station: String, last_check_in: f64 },
}

/// A Mission a quarantine holds, with the Sleeper whose standing Mission it is.
#[derive(Debug, Serialize)]
pub(super) struct Lane {
    pub(super) mission: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) sleeper: Option<String>,
}

/// The timer's look at the area.
#[derive(Debug, Serialize)]
pub(in crate::station::server) struct Timer {
    pub(super) since: f64,
    pub(super) open_work: bool,
    pub(super) area: Option<AreaSummary>,
}

/// A last turn that failed.
#[derive(Debug, Serialize)]
pub(in crate::station::server) struct Retry {
    pub(super) why: &'static str,
    pub(super) failed_turns: u32,
    pub(super) ended: String,
}

/// Why triage woke the charge's own Agent.
#[derive(Debug, Serialize)]
pub(in crate::station::server) struct Triage {
    pub(super) agent: Option<String>,
    pub(super) why: String,
}
