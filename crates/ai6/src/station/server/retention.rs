//! The retention purge, at Headquarters: settled Missions that have been kept as long as their
//! Operation keeps them are deleted, so a long-running deployment sheds old records without a
//! person deleting each.
//!
//! An Operation with no `[retention]` time is never touched. Each pass reads what is due in
//! every Operation (at most `max_per_pass` each, oldest first), writes one audit record naming
//! the pass and how many Missions each Operation loses, and then deletes them one by one through
//! [`PurgeStore::delete_mission`]: spend is kept and a tombstone is left, as for any delete. Only
//! the elected Headquarters Station purges, so two Stations never run a pass at once.

use crate::TimelineDetailKey;
use std::collections::BTreeMap;

use super::DaemonState;
use crate::directorates::registry::purge::{Due, PurgeError};
use crate::directorates::registry::store::AuditRecord;
use crate::directorates::registry::timeline::TimelineEvent;

/// The audit action and timeline action of a pass.
const ACTION: &str = "retention.purge";

/// What a pass took out of one Operation.
#[derive(Debug, Default, PartialEq, Eq)]
struct Removal {
    missions: u64,
    skipped: u64,
    counts: BTreeMap<String, u64>,
}

/// One pass over every Operation; does nothing unless this Station is Headquarters.
pub(super) fn tend(state: &DaemonState, is_headquarters: bool) {
    if !is_headquarters {
        return;
    }
    let now = state.clock.now() as f64;
    let mut plan: Vec<(String, Vec<Due>)> = Vec::new();
    for operation in state.roster.operations() {
        let Some(cutoff) = operation.retention.cutoff(now) else {
            continue;
        };
        match state
            .intake
            .settled_before(&operation.id, cutoff, operation.retention.max_per_pass)
        {
            Ok((due, _)) if !due.is_empty() => plan.push((operation.id.clone(), due)),
            Ok(_) => {}
            Err(error) => eprintln!(
                "ai6: retention of {:?} could not read its Missions: {error}",
                operation.id
            ),
        }
    }
    if plan.is_empty() {
        return;
    }

    let station = state.station_id.as_str();
    let named: Vec<String> = plan
        .iter()
        .map(|(operation, due)| format!("{operation}={}", due.len()))
        .collect();
    let record = AuditRecord {
        id: format!("{ACTION}-{}", uuid::Uuid::new_v4().simple()),
        actor: format!("station:{station}"),
        action: ACTION.to_owned(),
        operation: String::new(),
        resource: Some(format!("station:{station}")),
        target: bounded(&named.join(",")),
        at: now,
    };
    // Written before anything is deleted: a pass that cannot be recorded does not run.
    if let Err(error) = state.intake.record_audit(&record) {
        eprintln!("ai6: retention pass was not run, its audit record was not written: {error}");
        return;
    }
    for (operation, due) in plan {
        let removal = purge(state, &due);
        let mut event = TimelineEvent::new("control", "retention.done", &operation, now)
            .station(station)
            .actor(format!("station:{station}"))
            .detail(TimelineDetailKey::Pass, &record.id)
            .detail(TimelineDetailKey::Missions, removal.missions.to_string())
            .detail(TimelineDetailKey::Skipped, removal.skipped.to_string());
        if !removal.counts.is_empty() {
            let counts: Vec<String> = removal
                .counts
                .iter()
                .map(|(kind, count)| format!("{kind}={count}"))
                .collect();
            event = event.detail(TimelineDetailKey::Removed, counts.join(","));
        }
        if let Err(error) = state.intake.record_event(&event) {
            eprintln!("ai6: retention result of {operation:?} was not recorded: {error}");
        }
    }
}

/// Deletes each Mission of `due`. One that is gone, working again or changed is left, and a
/// Registry that fails ends the Operation's part of the pass.
fn purge(state: &DaemonState, due: &[Due]) -> Removal {
    let mut removal = Removal::default();
    for mission in due {
        match state.intake.delete_mission(&mission.mission_id, None) {
            Ok(removed) => {
                removal.missions += 1;
                for (kind, count) in removed.counts {
                    *removal.counts.entry(kind).or_default() += count;
                }
            }
            Err(PurgeError::NotFound | PurgeError::Unsettled(_) | PurgeError::Changed { .. }) => {
                removal.skipped += 1;
            }
            Err(error) => {
                eprintln!(
                    "ai6: retention could not delete {}: {error}",
                    mission.handle
                );
                break;
            }
        }
    }
    removal
}

/// `text` cut to what an audit target holds.
fn bounded(text: &str) -> String {
    const MOST: usize = 480;
    if text.len() <= MOST {
        return text.to_owned();
    }
    let mut end = MOST;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}

#[cfg(test)]
#[path = "retention_tests.rs"]
mod tests;
