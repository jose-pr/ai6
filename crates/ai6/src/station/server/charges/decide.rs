//! The tools an Operation's charge decides with: what its Missions stand at, what a verifying one
//! was to deliver and what the probes found, and the decision itself.
//!
//! The charge is the Operation's 00 Agent in charge, so it verifies and the Station only provides.
//! A decision takes the path a person's does ([`decisions::decide`]): audited, recorded as the
//! run's verdict, on the timeline, and applied by the Mission's Station, which counts it on
//! the scorecard. A charge whose clearance has been lowered to `desk` recommends instead, and a
//! person confirms. A person's decision replaces a charge's, and a charge never replaces a person's.

use std::collections::BTreeMap;

use serde::Serialize;

use super::super::compartments::Reader;
use super::super::reports::{AssessCall, ReportDesk};
use super::super::{DaemonState, agents, verification};
use super::detail::reply;
use crate::directorates::m::approvals::DEFAULT_REQUEST_TTL;
use crate::directorates::m::deliverables::Deliverable;
use crate::directorates::m::knowledge::fenced;
use crate::directorates::m::mission::MissionState;
use crate::directorates::medical::exposure::ExposureGate;
use crate::directorates::registry::decisions::{self, VerifyingDecision};
use crate::directorates::registry::reports::{
    Report, ReportAssessment, ReportFiler, ReportFilter, ReportLink, ReportScope, ReportState,
};
use crate::directorates::registry::runs::{Evidence, OutcomeVerdict, ProbeResult, RunRecord};
use crate::directorates::registry::source_items::{self, ITEM_KIND};
use crate::directorates::registry::store::AuditRecord;

/// The prefix of the name a charge's decisions are recorded under.
const BY_PREFIX: &str = "charge:operation:";

/// An Operation's charge at work on its Missions.
#[derive(Clone)]
pub(in crate::station::server) struct DecisionDesk {
    pub(in crate::station::server) state: DaemonState,
    pub(in crate::station::server) operation: String,
    agent: String,
    /// The charge's Run name, which its proposals name as their parent.
    key: String,
    /// M's charge: it decides the Missions of every Operation, not one Operation's.
    any: bool,
}

impl DecisionDesk {
    pub(in crate::station::server) fn new(
        state: DaemonState,
        operation: String,
        agent: String,
        key: String,
    ) -> Self {
        Self {
            state,
            operation,
            agent,
            key,
            any: false,
        }
    }

    /// The desk of M's charge, kept by `agent`: it decides the Missions of every Operation.
    pub(in crate::station::server) fn for_m(
        state: DaemonState,
        agent: String,
        key: String,
    ) -> Self {
        Self {
            state,
            operation: String::new(),
            agent,
            key,
            any: true,
        }
    }

    /// Whether the desk is M's.
    pub(in crate::station::server) fn is_any(&self) -> bool {
        self.any
    }

    /// The Operation a decision on `record` is made in.
    fn operation_of(&self, record: &RunRecord) -> Result<String, String> {
        if self.any {
            record
                .operation
                .clone()
                .ok_or_else(|| "that Mission belongs to no Operation".to_owned())
        } else {
            Ok(self.operation.clone())
        }
    }

    fn operation_only(&self) -> Result<(), String> {
        if self.any {
            Err("M's charge has no Operation of its own; the Operation's 00 does this".to_owned())
        } else {
            Ok(())
        }
    }

    pub(in crate::station::server) fn key(&self) -> &str {
        &self.key
    }

    fn by(&self) -> String {
        if self.any {
            "charge:m".to_owned()
        } else {
            format!("{BY_PREFIX}{}", self.operation)
        }
    }

    /// The latest run at the Mission `name` names (a UID or a handle), when the Operation is
    /// the charge's.
    fn latest(&self, name: &str) -> Result<RunRecord, String> {
        let intake = &self.state.intake;
        let latest = match intake.latest_run(name).ok().flatten() {
            Some(record) => Some(record),
            None => {
                let handle = intake
                    .resolve_mission(name)
                    .map_err(|error| error.to_string())?
                    .ok_or("no Mission goes by that name")?;
                intake
                    .latest_run(&handle.mission_id)
                    .map_err(|error| error.to_string())?
            }
        };
        latest
            .filter(|record| {
                self.any || record.operation.as_deref() == Some(self.operation.as_str())
            })
            .ok_or_else(|| "that is not a Mission of your Operation".to_owned())
    }

    /// Your Operation's Missions that are not settled: the latest run of each, with its state.
    pub(in crate::station::server) fn missions(&self) -> Result<String, String> {
        let mut latest: BTreeMap<String, RunRecord> = BTreeMap::new();
        for record in self
            .state
            .intake
            .runs()
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter(|record| {
                self.any || record.operation.as_deref() == Some(self.operation.as_str())
            })
        {
            match latest.get(&record.mission_id) {
                Some(held) if held.number >= record.number => {}
                _ => {
                    latest.insert(record.mission_id.clone(), record);
                }
            }
        }
        let open: Vec<RunRecord> = latest
            .into_values()
            .filter(|record| !record.status.is_closed())
            .collect();
        let rows: Vec<MissionRow<'_>> = open
            .iter()
            .map(|record| MissionRow {
                mission: &record.mission_id,
                handle: &record.handle,
                number: record.number,
                state: record.result.as_ref().map(|result| result.state.as_str()),
                agent: record
                    .launch
                    .as_ref()
                    .and_then(|launch| launch.agent.as_deref()),
                decided: record.verdict.is_some(),
                recommended: record.recommendation.is_some(),
            })
            .collect();
        Ok(fenced("operation_missions", &rows))
    }

    /// One Mission's latest run: its brief, its final report, what it was to deliver, what
    /// the probes found and what has been decided.
    pub(in crate::station::server) fn detail(&self, name: &str) -> Result<String, String> {
        let record = self.latest(name)?;
        Ok(fenced(
            "mission_detail",
            &super::run_detail(&self.state, &record),
        ))
    }

    /// What the Mission was to deliver.
    pub(in crate::station::server) fn deliverables(&self, name: &str) -> Result<String, String> {
        let record = self.latest(name)?;
        Ok(fenced(
            "deliverables",
            &Deliverables {
                mission: &record.mission_id,
                number: record.number,
                deliverables: &record.deliverables,
            },
        ))
    }

    /// Reads every deliverable of the verifying run back and keeps what was found as its
    /// evidence. A Mission another Station holds is asked of that Station, which answers on its
    /// next pass.
    pub(in crate::station::server) fn probe(&self, name: &str) -> Result<String, String> {
        let record = self.latest(name)?;
        let operation = self.operation_of(&record)?;
        decisions::check_verifying(&Some(record.clone()), &operation)
            .map_err(|error| error.to_string())?;
        let now = unix_seconds();
        let audit = AuditRecord {
            id: uuid::Uuid::new_v4().to_string(),
            actor: self.by(),
            action: "mission.probe".to_owned(),
            operation: operation.clone(),
            resource: Some(format!("mission:{}", record.mission_id)),
            target: record.mission_id.clone(),
            at: now,
        };
        self.state
            .intake
            .record_audit(&audit)
            .map_err(|error| error.to_string())?;
        let here = self.state.missions.lock().ok().and_then(|missions| {
            missions
                .get(&record.mission_id)
                .map(|mission| mission.state)
        }) == Some(MissionState::Verifying);
        if !here {
            self.state
                .intake
                .request_probe(&operation, &record.mission_id, now)
                .map_err(|error| error.to_string())?;
            return reply(&Asked {
                asked: true,
                note: "the Station holding this Mission reads its deliverables on its next \
                       pass; mission_detail then shows what it found",
            });
        }
        let found = verification::probe_and_record(&self.state, &record.mission_id)?;
        let evidence = self
            .latest(&record.mission_id)
            .map(|record| record.evidence)
            .unwrap_or_default();
        let fresh = evidence.len().saturating_sub(found);
        Ok(fenced(
            "deliverable_probe",
            &Found {
                mission: &record.mission_id,
                found: &evidence[fresh..],
            },
        ))
    }

    /// Refuses `done` for a Mission whose declared deliverables the probes do not find: each is
    /// read back now (a Mission another Station holds is asked to), and one that is missing, or
    /// whose look failed, holds the Mission for a person or a redispatch. A kind this Station
    /// cannot look at does not hold it.
    fn hold_unless_delivered(&self, record: &RunRecord, operation: &str) -> Result<(), String> {
        if record.deliverables.is_empty() {
            return Ok(());
        }
        let here = self.state.missions.lock().ok().and_then(|missions| {
            missions
                .get(&record.mission_id)
                .map(|mission| mission.state)
        }) == Some(MissionState::Verifying);
        let latest = |evidence: &[crate::directorates::registry::runs::Evidence], wanted: &_| {
            evidence
                .iter()
                .rev()
                .find(|found| &found.deliverable == wanted)
                .map(|found| found.result)
        };
        let mut evidence = record.evidence.clone();
        // What the charge already read back and found stands; anything else is read now.
        if here
            && record.deliverables.iter().any(|wanted| {
                !matches!(
                    latest(&evidence, wanted),
                    Some(ProbeResult::Found | ProbeResult::Unprobed)
                )
            })
        {
            verification::probe_and_record(&self.state, &record.mission_id)?;
            evidence = self.latest(&record.mission_id)?.evidence;
        }
        let mut open = Vec::new();
        for wanted in &record.deliverables {
            match evidence
                .iter()
                .rev()
                .find(|found| &found.deliverable == wanted)
            {
                None => open.push(format!("{wanted}: not read back yet")),
                Some(found)
                    if matches!(found.result, ProbeResult::Missing | ProbeResult::Failed) =>
                {
                    open.push(format!(
                        "{wanted}: {} ({})",
                        found.result.as_str(),
                        found.detail
                    ));
                }
                Some(_) => {}
            }
        }
        if open.is_empty() {
            return Ok(());
        }
        if !here {
            self.state
                .intake
                .request_probe(operation, &record.mission_id, unix_seconds())
                .map_err(|error| error.to_string())?;
        }
        eprintln!(
            "ai6: Mission {:?} is held, not passed: {}",
            record.mission_id,
            open.join("; ")
        );
        Err(format!(
            "held, not passed: what the Mission was to deliver is not all there: {}. Redispatch \
             or fail it, or leave it to a person",
            open.join("; ")
        ))
    }

    /// Decides the verifying Mission `done` or `failed`, or redispatches it with `amendment`.
    /// Held at `desk` clearance, the charge records a recommendation a person confirms instead.
    pub(in crate::station::server) fn decide(
        &self,
        name: &str,
        word: &str,
        reason: &str,
        amendment: Option<&str>,
    ) -> Result<String, String> {
        let verdict = VerifyingDecision::verdict_named(word)
            .ok_or("a decision is done, failed or redispatch")?;
        if reason.trim().is_empty() {
            return Err("a decision needs its reason".to_owned());
        }
        if amendment.is_some() && verdict != OutcomeVerdict::Redispatch {
            return Err("only a redispatch takes an amendment".to_owned());
        }
        let record = self.latest(name)?;
        if let Some(by) = record
            .verdict
            .as_ref()
            .map(|given| given.by.as_str())
            .filter(|by| !by.starts_with("charge:"))
        {
            return Err(format!("{by} has already decided this Mission"));
        }
        let operation = self.operation_of(&record)?;
        if verdict == OutcomeVerdict::Confirmed {
            self.hold_unless_delivered(&record, &operation)?;
        }
        let clearance = agents::effective(
            &self.state,
            (!self.any).then_some(self.operation.as_str()),
            &self.agent,
        )
        .map_err(|error| error.to_string())?
        .clearance;
        let by = self.by();
        let at = unix_seconds();
        let decision =
            VerifyingDecision::new(&operation, &record.mission_id, verdict, reason, &by, at)
                .with_amendment(amendment);
        let store = self.state.intake.as_ref();
        if clearance == "desk" {
            decisions::recommend(store, &decision).map_err(|error| error.to_string())?;
            return reply(&Recommended {
                recommended: word,
                settled: false,
                note: "your clearance is desk, so this is a recommendation a person confirms",
            });
        }
        decisions::decide(store, &decision).map_err(|error| error.to_string())?;
        reply(&Decided {
            decided: word,
            number: record.number,
            note: "the Mission's Station settles it, or queues the next run, on its next pass",
        })
    }
}

impl DecisionDesk {
    /// The Operation's Source items that wait for a decision, the longest waiting first.
    pub(in crate::station::server) fn items(&self) -> Result<String, String> {
        self.operation_only()?;
        let open = self
            .state
            .intake
            .reports(
                &ReportFilter::all()
                    .in_scope(ReportScope::Operation(self.operation.clone()))
                    .of_kind(ITEM_KIND)
                    .in_state(ReportState::Open),
            )
            .map_err(|error| error.to_string())?;
        let mut rows: Vec<&Report> = open.iter().collect();
        rows.sort_by(|a, b| a.created.total_cmp(&b.created));
        let rows: Vec<ItemRow<'_>> = rows.into_iter().map(item_row).collect();
        Ok(fenced("source_items", &rows))
    }

    /// One Source item as the Source reported it, with the words of the item.
    pub(in crate::station::server) fn item(&self, id: &str) -> Result<String, String> {
        self.operation_only()?;
        let report = source_items::item_report(self.state.intake.as_ref(), &self.operation, id)
            .map_err(|error| error.to_string())?;
        let row = ItemDetail {
            row: item_row(&report),
            text: &report.text,
            labels: report.item.as_ref().map(|item| item.labels.as_slice()),
            author: report.item.as_ref().and_then(|item| item.author.as_deref()),
            links: &report.links,
            assessment: &report.assessment,
        };
        Ok(fenced("source_item", &row))
    }

    /// Assesses an open Report of the Operation: `mission`, `duplicate`, `related`, `no_action`,
    /// `awaiting`, `later` or `decision`, as the call says, with the credibility, priority and
    /// judgement it states. A `mission` of a Source item is queued by the Station that polls the
    /// Source, vetted as any brief is. At `desk` clearance the charge assesses nothing and a
    /// person does.
    pub(in crate::station::server) fn assess(&self, call: AssessCall) -> Result<String, String> {
        if self.any {
            // M's charge decides what is proposed to the global scope, as a person with
            // `memory.write` on `config:memory` may.
            return ReportDesk::for_m(self.state.clone()).assess(
                &self.reader(),
                &call,
                &self.by(),
                DEFAULT_REQUEST_TTL,
            );
        }
        let clearance = agents::effective(&self.state, Some(&self.operation), &self.agent)
            .map_err(|error| error.to_string())?
            .clearance;
        if clearance == "desk" {
            return Err("your clearance is desk, so a person assesses a report".to_owned());
        }
        let ttl = self
            .state
            .roster
            .operation(&self.operation)
            .map_or(DEFAULT_REQUEST_TTL, |operation| {
                operation.green_ink.request_ttl()
            });
        ReportDesk::new(self.state.clone()).assess(&self.reader(), &call, &self.by(), ttl)
    }

    /// Opens an assessed or closed Report of the Operation again, for the reason given.
    pub(in crate::station::server) fn reopen(&self, id: &str, why: &str) -> Result<String, String> {
        self.operation_only()?;
        ReportDesk::new(self.state.clone()).reopen(&self.reader(), id, why, &self.by())
    }

    /// The charge as a reader of its own Operation's Reports.
    fn reader(&self) -> Reader {
        Reader {
            agent: self.agent.clone(),
            operation: self.operation.clone(),
            mission: None,
            exposure: ExposureGate::default(),
        }
    }
}

/// An item Report as a row of a list.
fn item_row(report: &Report) -> ItemRow<'_> {
    let item = report.item.as_ref();
    ItemRow {
        report: &report.id,
        source: match &report.filer {
            ReportFiler::Source { source, .. } => Some(source.as_str()),
            _ => None,
        },
        item: item.map(|item| item.id.as_str()),
        url: item.and_then(|item| item.url.as_deref()),
        title: &report.title,
        state: report.state.as_str(),
        decision: report
            .assessment
            .as_ref()
            .map(|assessment| assessment.verdict.as_str()),
        filed: report.created,
        changed: report.updated,
    }
}

/// One Mission with an open Run.
#[derive(Serialize)]
struct MissionRow<'a> {
    mission: &'a str,
    handle: &'a Option<String>,
    number: u32,
    state: Option<&'a str>,
    agent: Option<&'a str>,
    decided: bool,
    recommended: bool,
}

/// What the Mission was to deliver.
#[derive(Serialize)]
struct Deliverables<'a> {
    mission: &'a str,
    number: u32,
    deliverables: &'a [Deliverable],
}

/// A probe asked of the Station that holds the Mission.
#[derive(Serialize)]
struct Asked {
    asked: bool,
    note: &'static str,
}

/// What a probe found, newest last.
#[derive(Serialize)]
struct Found<'a> {
    mission: &'a str,
    found: &'a [Evidence],
}

/// A recommendation a person confirms.
#[derive(Serialize)]
struct Recommended<'a> {
    recommended: &'a str,
    settled: bool,
    note: &'static str,
}

/// A decision taken.
#[derive(Serialize)]
struct Decided<'a> {
    decided: &'a str,
    number: u32,
    note: &'static str,
}

/// An item Report as a row of a list.
#[derive(Serialize)]
struct ItemRow<'a> {
    report: &'a str,
    source: Option<&'a str>,
    item: Option<&'a str>,
    url: Option<&'a str>,
    title: &'a str,
    state: &'a str,
    decision: Option<&'a str>,
    filed: f64,
    changed: f64,
}

/// An item Report with the words of the item.
#[derive(Serialize)]
struct ItemDetail<'a> {
    #[serde(flatten)]
    row: ItemRow<'a>,
    text: &'a str,
    labels: Option<&'a [String]>,
    author: Option<&'a str>,
    links: &'a [ReportLink],
    assessment: &'a Option<ReportAssessment>,
}

fn unix_seconds() -> f64 {
    super::super::unix_now()
}

#[cfg(all(test, feature = "cables-mcp"))]
#[path = "decide_tests.rs"]
mod tests;
