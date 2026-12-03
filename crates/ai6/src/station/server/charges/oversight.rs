//! What an Operation's charge reads of its Operation, and nothing else: find Missions, see one
//! with its brief and outcome, its attempts, the briefs held back, its timeline and the green ink
//! waiting.
//!
//! Every tool is read-only and works from the Operation the charge was started for; a Mission of
//! any other Operation answers as one that does not exist, and so does a Mission nobody
//! filed. Text that came from outside the Operation (a brief, an outcome, a held brief's name)
//! is fenced as data and cut at `[oversight] text_bytes`; the reads that cross an Operation are
//! the compartment tools'.

use serde::Serialize;

use super::decide::DecisionDesk;
use crate::bounds::Limit;
use crate::directorates::m::knowledge::fenced;
use crate::directorates::registry::approvals::{ApprovalRequest, ApprovalStatus};
use crate::directorates::registry::products::{MissionStatus, mission_status};
use crate::directorates::registry::runs::RunStatus;
use crate::directorates::registry::store::{BriefSearch, FiledBrief};
use crate::directorates::registry::timeline::TimelineEvent;

/// What every Mission the charge may not read answers, whatever the reason.
const UNKNOWN_MISSION: &str = "unknown Mission";

/// What a search of the charge's Operation asks; every field is optional.
#[derive(Debug, Default)]
pub(in crate::station::server) struct Find {
    pub(in crate::station::server) text: Option<String>,
    pub(in crate::station::server) handle: Option<String>,
    pub(in crate::station::server) ticket: Option<String>,
    pub(in crate::station::server) agent: Option<String>,
    pub(in crate::station::server) state: Option<String>,
    pub(in crate::station::server) limit: Option<usize>,
}

/// Text as a tool shows it: whole, or cut with a mark and the length it had.
#[derive(Serialize)]
#[serde(untagged)]
enum Cut<'a> {
    Whole(&'a str),
    Cut {
        text: &'a str,
        cut: bool,
        bytes: usize,
    },
}

/// `text` within `limit` bytes, with a mark where it was cut.
fn cut(text: &str, limit: Limit) -> Cut<'_> {
    let bytes = limit.or_max();
    if text.len() <= bytes {
        return Cut::Whole(text);
    }
    let mut end = bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Cut::Cut {
        text: &text[..end],
        cut: true,
        bytes: text.len(),
    }
}

/// A Mission's status with the handle and the title a person gave it.
#[derive(Serialize)]
struct Row {
    #[serde(flatten)]
    status: MissionStatus,
    handle: String,
    title_untrusted: String,
}

#[derive(Serialize)]
struct Missions {
    missions: Vec<Row>,
    more: bool,
}

#[derive(Serialize)]
struct MissionRecord<'a> {
    #[serde(flatten)]
    row: Row,
    brief_untrusted: Cut<'a>,
    url: &'a Option<String>,
    outcome_untrusted: Option<Cut<'a>>,
}

#[derive(Serialize)]
struct Attempt<'a> {
    number: u32,
    handle: &'a Option<String>,
    status: RunStatus,
    state: Option<&'a str>,
    agent: Option<&'a str>,
    station: &'a str,
    opened_at: Option<f64>,
    closed_at: Option<f64>,
    lost: &'a Option<String>,
    decided: bool,
}

#[derive(Serialize)]
struct Attempts<'a> {
    mission: &'a str,
    attempts: Vec<Attempt<'a>>,
}

#[derive(Serialize)]
struct Held<'a> {
    mission: String,
    handle: String,
    title_untrusted: String,
    source: &'a str,
    held_at: f64,
    kinds: Vec<String>,
}

#[derive(Serialize)]
struct HeldBriefs<'a> {
    held: Vec<Held<'a>>,
    more: bool,
}

#[derive(Serialize)]
struct Timeline {
    events: Vec<TimelineEvent>,
    more: bool,
}

#[derive(Serialize)]
struct Pending<'a> {
    pending: Vec<RequestRow<'a>>,
}

#[derive(Serialize)]
struct MissionApprovals<'a> {
    mission: &'a str,
    approvals: Vec<StatusRow<'a>>,
}

/// One request of an Agent, as the charge reads it.
#[derive(Serialize)]
struct RequestRow<'a> {
    id: &'a str,
    mission: &'a str,
    agent: &'a str,
    kind: &'a str,
    target: &'a str,
    requested_at: f64,
    expires_at: f64,
}

/// A request with its decision, `null` while it waits.
#[derive(Serialize)]
struct StatusRow<'a> {
    #[serde(flatten)]
    request: RequestRow<'a>,
    decision: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    signer: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<f64>,
}

impl DecisionDesk {
    /// The `[oversight]` table as this Station runs it.
    fn read_limits(&self) -> crate::station::limits::OversightLimits {
        self.state.station.limits().oversight.clone()
    }

    /// The brief of the Mission `name` names (a UID or any handle), when it is the Operation's.
    fn filed(&self, name: &str) -> Result<FiledBrief, String> {
        let intake = &self.state.intake;
        let key = match intake.resolve_mission(name) {
            Ok(Some(found)) => found.mission_id,
            _ => name.to_owned(),
        };
        intake
            .filed_brief(&key)
            .ok()
            .flatten()
            .filter(|filed| filed.brief.operation.as_deref() == Some(self.operation.as_str()))
            .ok_or_else(|| UNKNOWN_MISSION.to_owned())
    }

    fn row(&self, filed: &FiledBrief) -> Row {
        Row {
            status: mission_status(self.state.intake.as_ref(), filed),
            handle: filed.brief.shown_handle(),
            title_untrusted: filed.brief.display_name(256),
        }
    }

    fn page(&self, asked: Option<usize>) -> Result<usize, String> {
        let limits = self.read_limits();
        let page = asked.unwrap_or_else(|| usize::try_from(limits.page).unwrap_or(usize::MAX));
        if page == 0 || !limits.max_page.allows(page) {
            return Err(format!("a page is 1 to {} items", limits.max_page));
        }
        Ok(page)
    }

    /// The Operation's Missions that match, newest first, with their status and no brief.
    pub(in crate::station::server) fn search(&self, find: Find) -> Result<String, String> {
        let limits = self.read_limits();
        let page = self.page(find.limit)?;
        let given = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
        let search = BriefSearch {
            operation: Some(self.operation.clone()),
            text: given(find.text),
            handle: given(find.handle),
            ticket: given(find.ticket),
            agent: given(find.agent),
            state: given(find.state),
            scan: limits.scan,
        };
        if search
            .text
            .as_ref()
            .is_some_and(|text| !limits.text_bytes.allows(text.len()))
        {
            return Err(format!(
                "search text is at most {} bytes",
                limits.text_bytes
            ));
        }
        let found = self
            .state
            .intake
            .search_briefs(&search, page.saturating_add(1))
            .map_err(|error| error.to_string())?;
        let more = found.len() > page;
        let missions: Vec<Row> = found
            .iter()
            .take(page)
            .map(|filed| self.row(filed))
            .collect();
        Ok(fenced("search_missions", &Missions { missions, more }))
    }

    /// One Mission: its status, brief and outcome.
    pub(in crate::station::server) fn mission(&self, name: &str) -> Result<String, String> {
        let limits = self.read_limits();
        let filed = self.filed(name)?;
        let outcome = filed.outcome.as_ref().map(ToString::to_string);
        let answer = MissionRecord {
            row: self.row(&filed),
            brief_untrusted: cut(&filed.brief.body, limits.text_bytes),
            url: &filed.brief.url,
            outcome_untrusted: outcome.as_deref().map(|text| cut(text, limits.text_bytes)),
        };
        Ok(fenced("mission", &answer))
    }

    /// A Mission's attempts: each run's state, Agent and times, oldest first.
    pub(in crate::station::server) fn attempts(&self, name: &str) -> Result<String, String> {
        let filed = self.filed(name)?;
        let key = filed.brief.key();
        let mut runs: Vec<_> = self
            .state
            .intake
            .runs()
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter(|run| run.mission_id == key)
            .collect();
        runs.sort_by_key(|run| run.number);
        let attempts: Vec<Attempt<'_>> = runs
            .iter()
            .map(|run| Attempt {
                number: run.number,
                handle: &run.handle,
                status: run.status,
                state: run.result.as_ref().map(|result| result.state.as_str()),
                agent: run
                    .launch
                    .as_ref()
                    .and_then(|launch| launch.agent.as_deref()),
                station: &run.station,
                opened_at: run.opened_at,
                closed_at: run.closed_at,
                lost: &run.lost,
                decided: run.verdict.is_some(),
            })
            .collect();
        Ok(fenced(
            "mission_attempts",
            &Attempts {
                mission: &key,
                attempts,
            },
        ))
    }

    /// The briefs vetting is holding back for a person, newest first.
    pub(in crate::station::server) fn held(&self, limit: Option<usize>) -> Result<String, String> {
        let page = self.page(limit)?;
        let held = self
            .state
            .intake
            .held_briefs(&self.operation, page.saturating_add(1))
            .map_err(|error| error.to_string())?;
        let more = held.len() > page;
        let held: Vec<Held<'_>> = held
            .iter()
            .take(page)
            .map(|held| Held {
                mission: held.brief.key(),
                handle: held.brief.shown_handle(),
                title_untrusted: held.brief.display_name(256),
                source: &held.brief.source,
                held_at: held.held_at,
                kinds: held
                    .vetting
                    .kinds()
                    .iter()
                    .map(|kind| format!("{kind:?}"))
                    .collect(),
            })
            .collect();
        Ok(fenced("held_briefs", &HeldBriefs { held, more }))
    }

    /// What happened to a Mission, or to the Operation, newest first.
    pub(in crate::station::server) fn timeline(
        &self,
        mission: Option<&str>,
        limit: Option<usize>,
    ) -> Result<String, String> {
        let page = self.page(limit)?;
        let key = match mission {
            Some(name) => Some(self.filed(name)?.brief.key()),
            None => None,
        };
        let mut events = self
            .state
            .intake
            .timeline_events(&self.operation)
            .map_err(|error| error.to_string())?;
        events.retain(|event| {
            key.as_ref()
                .is_none_or(|key| event.mission.as_ref() == Some(key))
        });
        events.sort_by(|a, b| b.at.total_cmp(&a.at));
        let more = events.len() > page;
        events.truncate(page);
        Ok(fenced("timeline", &Timeline { events, more }))
    }

    fn pending(&self) -> Result<Vec<ApprovalRequest>, String> {
        self.state
            .intake
            .pending_approvals(&self.operation, self.state.clock.now() as f64)
            .map_err(|error| error.to_string())
    }

    /// The green ink waiting for a decision in the Operation, or every request a Mission's
    /// Agents made with its decision.
    pub(in crate::station::server) fn approvals(
        &self,
        mission: Option<&str>,
    ) -> Result<String, String> {
        let now = self.state.clock.now() as f64;
        match mission {
            Some(name) => {
                let key = self.filed(name)?.brief.key();
                let statuses = self
                    .state
                    .intake
                    .mission_approvals(&self.operation, &key, now)
                    .map_err(|error| error.to_string())?;
                let approvals = statuses.iter().map(status_row).collect();
                Ok(fenced(
                    "approvals",
                    &MissionApprovals {
                        mission: &key,
                        approvals,
                    },
                ))
            }
            None => {
                let pending = self.pending()?;
                let pending = pending.iter().map(request_row).collect();
                Ok(fenced("approvals", &Pending { pending }))
            }
        }
    }
}

fn request_row(request: &ApprovalRequest) -> RequestRow<'_> {
    RequestRow {
        id: &request.id,
        mission: request.mission.as_str(),
        agent: &request.agent,
        kind: &request.scope.kind,
        target: &request.scope.target,
        requested_at: request.requested_at,
        expires_at: request.expires_at,
    }
}

fn status_row(status: &ApprovalStatus) -> StatusRow<'_> {
    match status {
        ApprovalStatus::Pending(request) => StatusRow {
            request: request_row(request),
            decision: None,
            signer: None,
            at: None,
        },
        ApprovalStatus::Decided(approval) => StatusRow {
            request: request_row(&approval.request),
            decision: Some(approval.decision.as_str()),
            signer: Some(&approval.signer),
            at: Some(approval.at),
        },
    }
}

#[cfg(all(test, feature = "cables-mcp"))]
#[path = "oversight_tests.rs"]
mod tests;
