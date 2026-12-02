//! One-time recovery of historical Mission Reports from records the Registry retained.

use std::{collections::HashSet, io};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::backend::RegistryBackend;
use super::logbook::Severity;
use super::outcome::MissionOutcome;
use super::reports::{Report, ReportFiler, ReportFilter, ReportLink, ReportScope, ReportState};
use super::store::{AuditRecord, FiledBrief, hex_digest};
use crate::directorates::m::identity::RunId;

/// The changes made in one Operation, and the records that could not be filled.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct BackfillSummary {
    /// Finished Missions examined.
    pub missions_scanned: usize,
    /// Historical Reports filed.
    pub reports_created: usize,
    /// Mission links added, including links on newly filed Reports.
    pub links_added: usize,
    /// Gaps in the retained data or writes the Registry refused.
    pub unfilled: Vec<Unfilled>,
}

/// An individual gap, identified without including Report or outcome text.
#[derive(Debug, Serialize, Deserialize)]
pub struct Unfilled {
    /// The Mission ID recorded in the brief or Report.
    pub mission_id: String,
    /// The Report ID, when the gap concerns an existing Report.
    pub report_id: Option<String>,
    /// The reason the record could not be filled.
    pub reason: String,
}

/// Backfills the Reports of finished Missions in `operation`, auditing as `actor` before writing.
///
/// # Errors
/// Returns an error when the audit or a Registry listing fails. Individual gaps are returned
/// in the summary.
pub fn backfill(
    registry: &dyn RegistryBackend,
    operation: &str,
    actor: &str,
    at: f64,
) -> io::Result<BackfillSummary> {
    registry.record_audit(&AuditRecord {
        id: Uuid::new_v4().to_string(),
        actor: actor.to_owned(),
        action: "mission.backfill".to_owned(),
        operation: operation.to_owned(),
        resource: Some(format!("operation:{operation}")),
        target: operation.to_owned(),
        at,
    })?;
    let briefs = registry.filed_briefs(operation, usize::MAX)?;
    let scope = ReportScope::Operation(operation.to_owned());
    let missions: HashSet<String> = briefs.iter().map(|filed| filed.brief.key()).collect();
    let mut summary = BackfillSummary::default();
    repair_links(registry, &scope, &missions, &mut summary)?;
    for filed in briefs
        .iter()
        .filter(|filed| matches!(filed.state.as_str(), "done" | "failed"))
    {
        summary.missions_scanned += 1;
        let mission = filed.brief.key();
        let mut hash = Sha256::new();
        hash.update(operation.as_bytes());
        hash.update([0]);
        hash.update(mission.as_bytes());
        let id = format!("mission-outcome-{}", hex_digest(&hash.finalize()));
        let result = match registry.report(&id) {
            Ok(Some(report)) if report.scope == scope && report.about_mission(&mission) => continue,
            Ok(Some(_)) => Err("the historical Report ID is already in use"),
            Ok(None) => file_outcome(registry, filed, &mission, &id, &scope, at),
            Err(_) => Err("could not read the historical Report"),
        };
        match result {
            Ok(true) => {
                summary.reports_created += 1;
                summary.links_added += 1;
            }
            Ok(false) => {}
            Err(reason) => summary.unfilled.push(Unfilled {
                mission_id: mission,
                report_id: None,
                reason: reason.to_owned(),
            }),
        }
    }
    Ok(summary)
}

fn repair_links(
    registry: &dyn RegistryBackend,
    scope: &ReportScope,
    missions: &HashSet<String>,
    summary: &mut BackfillSummary,
) -> io::Result<()> {
    let filter = ReportFilter::all().in_scope(scope.clone());
    let mut skip = 0;
    loop {
        let page = registry.reports(&filter.clone().skipping(skip))?;
        if page.is_empty() {
            return Ok(());
        }
        skip += page.len();
        for report in page {
            let (ReportFiler::Agent { mission: named, .. }
            | ReportFiler::Review { mission: named }) = &report.filer
            else {
                continue;
            };
            let mission = if missions.contains(named) {
                Some(named.clone())
            } else {
                registry
                    .resolve_mission(named)
                    .ok()
                    .flatten()
                    .map(|handle| handle.mission_id)
                    .filter(|id| missions.contains(id))
            };
            let result = if let Some(mission) = mission {
                if report.about_mission(&mission) {
                    continue;
                }
                match registry.change_report(&report.id, &mut |current| {
                    if current.about_mission(&mission) {
                        return Err(io::ErrorKind::AlreadyExists.into());
                    }
                    current.links.push(ReportLink::mission(&mission));
                    Ok(())
                }) {
                    Ok(_) => {
                        summary.links_added += 1;
                        continue;
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(_) => "the Registry refused the Mission link",
                }
            } else {
                "the Report's Mission could not be resolved in this Operation"
            };
            summary.unfilled.push(Unfilled {
                mission_id: named.clone(),
                report_id: Some(report.id),
                reason: result.to_owned(),
            });
        }
    }
}

fn file_outcome(
    registry: &dyn RegistryBackend,
    filed: &FiledBrief,
    mission: &str,
    id: &str,
    scope: &ReportScope,
    at: f64,
) -> Result<bool, &'static str> {
    // Recover only the final message retained in the Mission's outcome. Current Stations
    // mask credentials there, and earlier archived outcomes are copied as filed.
    let outcome = filed.outcome.as_ref();
    let text = outcome
        .and_then(MissionOutcome::final_report)
        .filter(|text| !text.trim().is_empty())
        .ok_or("the filed outcome has no final report")?;
    let agent = outcome
        .and_then(MissionOutcome::agent)
        .or(filed.brief.agent.as_deref())
        .filter(|agent| !agent.trim().is_empty())
        .ok_or("the filed outcome and brief name no Agent")?;
    let run = outcome
        .and_then(MissionOutcome::as_ended)
        .and_then(|ended| ended.run_ids.as_ref())
        .and_then(|ids| ids.last())
        .map(RunId::as_str)
        .filter(|run| !run.trim().is_empty())
        .unwrap_or(mission);
    let mut report = Report::new(
        id,
        scope.clone(),
        "mission-outcome",
        Severity::Info,
        "Mission outcome",
        text,
        ReportFiler::Agent {
            agent: agent.to_owned(),
            run: run.to_owned(),
            mission: mission.to_owned(),
        },
        at,
    )
    .linked(ReportLink::mission(mission));
    // Historical filings must never enter the Operation's assessment queue.
    report.state = ReportState::Closed;
    report
        .validate(&registry.limits().reports)
        .map_err(|_| "the historical Report exceeds Registry limits or has invalid fields")?;
    match registry.file_historical_report(&report) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => match registry.report(id) {
            Ok(Some(existing)) if existing.scope == *scope && existing.about_mission(mission) => {
                Ok(false)
            }
            _ => Err("the historical Report ID is already in use"),
        },
        Err(_) => Err("the Registry refused the historical Report"),
    }
}

#[cfg(test)]
mod tests {
    use crate::directorates::registry::outcome::Ended;

    use super::*;
    use crate::bounds::{Limit, TimeLimit};
    use crate::directorates::registry::backend::MissionEntry;
    use crate::directorates::registry::limits::{RegistryLimits, ReportLimits};
    use crate::directorates::registry::suite::{Store, backend_tests, brief};

    backend_tests!(
        backfill_recovers_reports_and_links_once_with_an_audit,
        backfill_files_more_reports_than_the_agent_rate_window_allows
    );

    fn finish(
        store: &dyn RegistryBackend,
        operation: &str,
        id: &str,
        outcome: MissionOutcome,
    ) -> String {
        let mut source = brief(id);
        source.operation = Some(operation.to_owned());
        let source = store
            .enter_brief(&source, &MissionEntry::person(Some(operation)))
            .unwrap();
        let id = source.key();
        let claimed = store.claim_new(Some(&id)).unwrap().unwrap();
        store.finish(&claimed, &outcome, true, None, None).unwrap();
        id
    }

    fn backfill_files_more_reports_than_the_agent_rate_window_allows(store: &dyn Store) {
        // The rate window bounds what Agents file now; a recovery of old work is not that.
        let registry = store.handle_with(RegistryLimits {
            reports: ReportLimits {
                per_operation: Limit::at(1),
                per_run: Limit::at(1),
                ..ReportLimits::default()
            },
            ..RegistryLimits::default()
        });
        let store = registry.as_ref();
        let outcome = MissionOutcome::Done(Ended {
            agent: Some(Some("007".to_owned())),
            final_report: Some("Done.".to_owned()),
            ..Ended::default()
        });
        let missions: Vec<String> = ["one", "two", "three"]
            .into_iter()
            .map(|id| finish(store, "G", id, outcome.clone()))
            .collect();
        let first = backfill(store, "G", "person:operator", 100.0).unwrap();
        assert_eq!(first.reports_created, 3, "{:?}", first.unfilled);
        assert!(first.unfilled.is_empty());
        for mission in &missions {
            assert_eq!(
                store
                    .reports(&ReportFilter::all().about_mission(mission))
                    .unwrap()
                    .len(),
                1
            );
        }
        let second = backfill(store, "G", "person:operator", 101.0).unwrap();
        assert_eq!((second.reports_created, second.links_added), (0, 0));
    }

    fn backfill_recovers_reports_and_links_once_with_an_audit(store: &dyn Store) {
        let registry = store.handle_with(RegistryLimits {
            reports: ReportLimits {
                keep_closed: TimeLimit::secs(100),
                ..ReportLimits::default()
            },
            ..RegistryLimits::default()
        });
        let store = registry.as_ref();
        let outcome = MissionOutcome::Done(Ended {
            agent: Some(Some("007".to_owned())),
            run_ids: Some(vec![RunId::try_new("old-run").unwrap()]),
            final_report: Some("The recovered message.".to_owned()),
            ..Ended::default()
        });
        let mission = finish(store, "G", "finished", outcome.clone());
        let missing = finish(store, "G", "unrecorded", MissionOutcome::bare(true));
        let outside = finish(store, "L", "outside", outcome);
        let old_handle = store
            .filed_brief(&mission)
            .unwrap()
            .unwrap()
            .brief
            .shown_handle();
        store.rename_mission(&mission, "G-finished").unwrap();
        let mut legacy = Report::new(
            "legacy",
            ReportScope::Operation("G".into()),
            "finding",
            Severity::Info,
            "Existing Report",
            "Keep this text.",
            ReportFiler::Review {
                mission: old_handle,
            },
            1.0,
        );
        store.file_report(&legacy).unwrap();
        let mut outside_report = legacy.clone();
        outside_report.id = "outside-report".to_owned();
        outside_report.scope = ReportScope::Operation("L".into());
        outside_report.state = ReportState::Closed;
        store.file_report(&outside_report).unwrap();

        assert!(backfill(store, "G", "", 100_000_000.0).is_err());
        assert!(
            store
                .reports(&ReportFilter::all().about_mission(&mission))
                .unwrap()
                .is_empty()
        );
        let first = backfill(store, "G", "person:operator", 100_000_000.0).unwrap();
        assert_eq!(first.missions_scanned, 2);
        assert_eq!(first.reports_created, 1);
        assert_eq!(first.links_added, 2);
        assert_eq!(first.unfilled.len(), 1);
        assert_eq!(first.unfilled[0].mission_id, missing);
        let reports = store
            .reports(&ReportFilter::all().about_mission(&mission))
            .unwrap();
        assert_eq!(reports.len(), 2);
        assert!(
            reports
                .iter()
                .any(|report| report.text == "The recovered message."
                    && report.filer.run() == Some("old-run"))
        );
        legacy.links.push(ReportLink::mission(&mission));
        assert_eq!(store.report("legacy").unwrap().unwrap(), legacy);
        assert_eq!(
            store.report("outside-report").unwrap().unwrap(),
            outside_report
        );
        assert!(
            store
                .reports(&ReportFilter::all().about_mission(outside))
                .unwrap()
                .is_empty()
        );

        let second = backfill(store, "G", "person:operator", 100_000_001.0).unwrap();
        assert_eq!((second.reports_created, second.links_added), (0, 0));
        assert_eq!(
            reports,
            store
                .reports(&ReportFilter::all().about_mission(&mission))
                .unwrap()
        );
        let audit = store.audit_records().unwrap();
        assert_eq!(audit.len(), 2);
        assert!(audit.iter().all(|row| row.action == "mission.backfill"
            && row.operation == "G"
            && row.actor == "person:operator"));
    }
}
