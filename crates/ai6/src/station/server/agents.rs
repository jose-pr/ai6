//! The Station's side of the roster lifecycle: choosing Agents that are neither quarantined
//! nor retired, the clearance each works at, and counting each Mission's outcome and each
//! incident charged to its Agent.

use crate::TimelineDetailKey;
use std::collections::BTreeMap;

use super::promotion::{PROMOTION_RUN, promotion_mission, promotion_target};
use super::{DaemonState, medical};
use crate::directorates::m::mission::{Mission, MissionState};
use crate::directorates::m::promotion::CLEARANCE_KIND;
use crate::directorates::m::roster::clearance_rank;
use crate::directorates::m::roster::{Agent, AgentQuery, Retirement, Roster, RosterError};
use crate::directorates::registry::agent_records::{AgentOutcome, AgentOutcomeReport};
use crate::directorates::registry::approvals::{ApprovalStatus, Decision, EXPIRY_SIGNER};
use crate::directorates::registry::clearance::ClearanceGrant;
use crate::directorates::registry::timeline::TimelineEvent;
use crate::station::plugins::Plugins;

/// The highest-priority Agent posted to `operation` for `role` and `tags` whose handler is
/// among `handlers` (any when `None`), passing over quarantined and retired Agents and those
/// in `excluded`.
pub(super) fn select(
    state: &DaemonState,
    operation: Option<&str>,
    role: Option<&str>,
    tags: &[String],
    handlers: Option<&[String]>,
    excluded: &[String],
) -> Result<Agent, RosterError> {
    let mut passed_over = medical::quarantined_agents(state, operation);
    passed_over.extend(super::stewardship::held_agents(state, operation));
    passed_over.extend_from_slice(excluded);
    state.roster.select_agent(
        &AgentQuery::new()
            .operation(operation)
            .role(role)
            .tags(tags)
            .handlers(handlers)
            .excluding(&passed_over)
            .at(state.clock.now()),
    )
}

/// The Agent as it works in `operation` now: configured, with the clearance it holds there.
///
/// A grant that cannot be read counts as one holding the Agent at `desk`, and a raise its
/// approval does not back counts for nothing: a clearance that cannot be shown is not assumed.
pub(super) fn effective(
    state: &DaemonState,
    operation: Option<&str>,
    key: &str,
) -> Result<Agent, RosterError> {
    let mut agent = state.roster.agent(operation, key)?;
    if let Some(operation) = operation {
        let operation = state.roster.operation(operation)?;
        let now = state.clock.now();
        let grant = working_grant(state, &operation.id, &agent.id);
        agent.clearance = agent.effective_clearance(operation, grant.as_ref(), now);
    }
    Ok(agent)
}

/// The grant the Station works the Agent under in `operation`: its grant when it can be read
/// and, for a raise, is backed by its approval ([`is_backed`]); a `desk` lower when it cannot
/// be read; `None` otherwise.
fn working_grant(state: &DaemonState, operation: &str, agent: &str) -> Option<ClearanceGrant> {
    match grant_of(state, operation, agent) {
        Some(grant) => grant.filter(|grant| is_backed(state, grant)),
        None => Some(unreadable(state, operation, agent)),
    }
}

/// The grant an unreadable one counts as: the Agent held at `desk`.
fn unreadable(state: &DaemonState, operation: &str, agent: &str) -> ClearanceGrant {
    ClearanceGrant::lower(
        agent,
        operation,
        "desk",
        format!("station:{}", state.station_id),
        state.clock.now() as f64,
    )
    .because("grant unreadable")
}

/// Whether a grant may be applied: a lower always; a raise only when its approval is M's
/// promotion request for exactly this Agent, clearance and Operation, approved by a person
/// (not a class authorisation, not an expiry), spent, and not revoked.
pub(super) fn is_backed(state: &DaemonState, grant: &ClearanceGrant) -> bool {
    backing(state, grant).unwrap_or(false)
}

/// [`is_backed`], with a failed read of the approval told apart from an approval that does not back
/// the grant.
fn backing(state: &DaemonState, grant: &ClearanceGrant) -> std::io::Result<bool> {
    let Some(id) = &grant.approval else {
        return Ok(true);
    };
    let now = state.clock.now() as f64;
    let Some(ApprovalStatus::Decided(approval)) =
        state.intake.approval(&grant.operation, id, now)?
    else {
        return Ok(false);
    };
    let request = &approval.request;
    Ok(approval.decision == Decision::Approved
        && approval.revoked.is_none()
        && approval.spent_at.is_some()
        && approval.signer != EXPIRY_SIGNER
        && !approval.signer.starts_with("class:")
        && request.id == *id
        && request.agent == grant.agent
        && request.operation == grant.operation
        && request.run.as_str() == PROMOTION_RUN
        && request.mission.as_str() == promotion_mission(&grant.agent)
        && request.scope.kind == CLEARANCE_KIND
        && request.scope.target
            == promotion_target(&grant.agent, &grant.clearance, &grant.operation))
}

/// The Agent's grant in `operation`; `None` (logged) when it cannot be read. A codename that
/// is not a Registry key has no grant.
pub(super) fn grant_of(
    state: &DaemonState,
    operation: &str,
    agent: &str,
) -> Option<Option<ClearanceGrant>> {
    match state.intake.clearance_grant(operation, agent) {
        Ok(grant) => Some(grant),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => Some(None),
        Err(error) => {
            eprintln!(
                "ai6: clearance grant of Agent {agent:?} in {operation:?} unreadable: {error}"
            );
            None
        }
    }
}

/// The clearance the Registry shows the Agent `key` works at in `operation` now; `None` when a read
/// failed. [`effective`] holds such an Agent at `desk`, which is right for what is about to start:
/// here it would stop every running harness on one Registry hiccup.
fn clearance_shown(state: &DaemonState, operation: &str, key: &str) -> Option<String> {
    let agent = state.roster.agent(Some(operation), key).ok()?;
    let operation = state.roster.operation(operation).ok()?;
    let grant = grant_of(state, &operation.id, &agent.id)?;
    let grant = match grant {
        Some(grant) => match backing(state, &grant) {
            Ok(true) => Some(grant),
            Ok(false) => None,
            Err(error) => {
                eprintln!(
                    "ai6: the approval behind Agent {key:?}'s clearance is unreadable: {error}"
                );
                return None;
            }
        },
        None => None,
    };
    Some(agent.effective_clearance(operation, grant.as_ref(), state.clock.now()))
}

/// Stops each running harness launched at more than its Agent's clearance shows now: a harness's
/// tools are fixed at launch, so a lowered clearance, desk duty or a retirement reaches it no other
/// way. A harness a runner kept counts from the clearance it was launched at, whenever this Station
/// took it up.
pub(super) fn enforce_clearances(state: &DaemonState) {
    let running: Vec<_> = state.runs.lock().map_or_else(
        |_| Vec::new(),
        |runs| {
            runs.iter()
                .map(|(mission_id, operation)| {
                    (
                        mission_id.clone(),
                        operation.clearance.clone(),
                        operation.run.clone(),
                    )
                })
                .collect()
        },
    );
    let rank = |clearance: &str| clearance_rank(clearance).unwrap_or(0);
    for (mission_id, launched, run) in running {
        let Some((operation, agent)) = state.missions.lock().ok().and_then(|missions| {
            let mission = missions.get(&mission_id)?;
            Some((mission.operation_id.clone()?, mission.agent_id.clone()?))
        }) else {
            continue;
        };
        let Some(now) = clearance_shown(state, &operation, &agent) else {
            continue;
        };
        if rank(&now) < rank(&launched) {
            super::stop_for_clearance(state, &mission_id, &operation, &run, &launched, &now);
        }
    }
}

/// Why `agent` may take no new work now, when it is retired.
pub(super) fn retired(state: &DaemonState, agent: &Agent) -> Option<String> {
    agent.is_retired(state.clock.now()).then(|| {
        format!(
            "Agent {:?} retired on {}",
            agent.id,
            agent.retire_on.as_deref().unwrap_or_default()
        )
    })
}

/// Gives a queued Mission whose Agent is quarantined, retired, held or no longer holds the Mission's role to
/// the next qualified Agent.
///
/// Returns `false` when it must wait: its Agent may not work and no other can take it.
pub(super) fn reassign_if_unavailable(state: &DaemonState, mission: &Mission) -> bool {
    let Some(agent) = mission.agent_id.as_deref() else {
        return true;
    };
    let operation = mission.operation_id.as_deref();
    let retired = state
        .roster
        .agent(operation, agent)
        .ok()
        .and_then(|agent| retired(state, &agent));
    let unavailable = retired
        .or_else(|| role_lost(state, mission))
        .or_else(|| {
            medical::is_quarantined(state, agent, operation)
                .then(|| format!("Agent {agent:?} is quarantined"))
        })
        .or_else(|| {
            super::stewardship::held_agents(state, operation)
                .iter()
                .any(|held| held == agent)
                .then(|| format!("Agent {agent:?} is held"))
        });
    let Some(unavailable) = unavailable else {
        // A routed Agent's wait is its start's to settle: it may still have no route with room.
        let routed = state
            .roster
            .agent(operation, agent)
            .is_ok_and(|agent| agent.is_routed());
        if mission.waiting.is_some() && !routed {
            note_waiting(state, mission, None);
        }
        return true;
    };
    let handlers = super::available_handlers(state);
    let Ok(backup) = select(
        state,
        operation,
        mission.role_id.as_deref(),
        &[],
        Some(&handlers),
        &[],
    ) else {
        note_waiting(
            state,
            mission,
            Some(format!(
                "{unavailable}; no other qualified Agent can take it"
            )),
        );
        return false;
    };
    state.missions.lock().ok().is_some_and(|mut missions| {
        missions
            .reassign(mission.mission_id.as_str(), backup.id)
            .is_ok()
    })
}

/// Why the Mission's pinned Agent no longer holds the Mission's role, when it does not.
fn role_lost(state: &DaemonState, mission: &Mission) -> Option<String> {
    let role = mission.role_id.as_deref()?;
    let agent = mission.agent_id.as_deref()?;
    let held = state
        .roster
        .agent(mission.operation_id.as_deref(), agent)
        .ok()?;
    (!held.has_role(role)).then(|| format!("Agent {agent:?} no longer holds role {role:?}"))
}

/// What became of a Mission whose Agent lost its role.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Repost {
    /// Queued again for the next qualified Agent, which is named.
    Moved(String),
    /// No Agent holds the role: the Mission is blocked, re-postable, with the reason.
    Blocked,
    /// Nothing to do: its Agent holds the role, or it is not in a state this moves.
    Unchanged,
}

/// Marks a Mission blocked because no Agent holds its role, so a later pass finds it again.
const NO_QUALIFIED: &str = "no Agent holds role ";

/// Moves a Mission that is claimed or working, whose pinned Agent no longer holds its role, to
/// the next qualified Agent as at mint, or blocks it re-postable when none qualifies; it is
/// never failed for this. A blocked one is re-posted when an Agent holds the role again.
pub(super) fn repost_unqualified(state: &DaemonState, mission: &Mission) -> Repost {
    let waiting_for_agent = mission.state == MissionState::Blocked
        && mission
            .blocked_reason
            .as_deref()
            .is_some_and(|reason| reason.starts_with(NO_QUALIFIED));
    if !waiting_for_agent
        && !matches!(
            mission.state,
            MissionState::Working | MissionState::Stalled | MissionState::Parked
        )
    {
        return Repost::Unchanged;
    }
    let Some(role) = mission.role_id.as_deref() else {
        return Repost::Unchanged;
    };
    let Some(was) = mission.agent_id.as_deref() else {
        return Repost::Unchanged;
    };
    if !waiting_for_agent && role_lost(state, mission).is_none() {
        return Repost::Unchanged;
    }
    let mission_id = mission.mission_id.as_str();
    let handlers = super::available_handlers(state);
    match select(
        state,
        mission.operation_id.as_deref(),
        Some(role),
        &[],
        Some(&handlers),
        &[],
    ) {
        Ok(backup) => {
            if !waiting_for_agent {
                medical::halt_run(state, mission_id);
            }
            let moved = state.missions.lock().ok().is_some_and(|mut missions| {
                missions.requeue_for(mission_id, backup.id.clone()).is_ok()
            });
            if !moved {
                return Repost::Unchanged;
            }
            super::sync_run_record(state, mission_id);
            tell(
                state,
                mission,
                "reposted",
                format!(
                    "Agent {was:?} no longer holds role {role:?}; moved to {}",
                    backup.id
                ),
            );
            Repost::Moved(backup.id)
        }
        Err(_) => {
            if waiting_for_agent {
                return Repost::Blocked;
            }
            medical::halt_run(state, mission_id);
            let reason = format!("{NO_QUALIFIED}{role:?} (was {was}): re-post when one does");
            let blocked = state
                .missions
                .lock()
                .ok()
                .is_some_and(|mut missions| missions.block_for(mission_id, &reason).is_ok());
            if blocked {
                super::sync_run_record(state, mission_id);
                tell(state, mission, "blocked", reason);
                Repost::Blocked
            } else {
                Repost::Unchanged
            }
        }
    }
}

/// Re-posts every Mission of this Station whose Agent lost its role, or blocks it.
pub(super) fn repost_unqualified_all(state: &DaemonState) {
    let missions = state
        .missions
        .lock()
        .map(|missions| missions.list())
        .unwrap_or_default();
    for mission in missions {
        repost_unqualified(state, &mission);
    }
}

fn tell(state: &DaemonState, mission: &Mission, action: &str, reason: String) {
    let mission_id = mission.mission_id.as_str();
    eprintln!("ai6: Mission {mission_id:?} {action}: {reason}");
    let Some(operation) = &mission.operation_id else {
        return;
    };
    let event = TimelineEvent::new("mission", action, operation, state.clock.now() as f64)
        .station(state.station_id.clone())
        .mission(mission_id)
        .detail(TimelineDetailKey::Reason, reason);
    if let Err(error) = state.intake.record_event(&event) {
        eprintln!("ai6: timeline event of Mission {mission_id:?} was not written: {error}");
    }
}

/// Records on the Mission why it waits, and tells the timeline once per new reason.
pub(super) fn note_waiting(state: &DaemonState, mission: &Mission, reason: Option<String>) {
    let mission_id = mission.mission_id.as_str();
    let changed = state
        .missions
        .lock()
        .ok()
        .and_then(|mut missions| missions.set_waiting(mission_id, reason.clone()).ok())
        .unwrap_or(false);
    let (true, Some(reason), Some(operation)) = (changed, reason, &mission.operation_id) else {
        return;
    };
    eprintln!("ai6: Mission {mission_id:?} waits: {reason}");
    let event = TimelineEvent::new("mission", "waiting", operation, state.clock.now() as f64)
        .station(state.station_id.clone())
        .mission(mission_id)
        .detail(TimelineDetailKey::Reason, reason);
    if let Err(error) = state.intake.record_event(&event) {
        eprintln!("ai6: timeline event of Mission {mission_id:?} was not written: {error}");
    }
}

/// The codenames of the roster's retired Agents, as Operation `operation` resolves them.
pub(super) fn retired_agents(state: &DaemonState, operation: &str) -> Vec<String> {
    let now = state.clock.now();
    let posted = state.roster.agents_for_operation(operation);
    posted
        .unwrap_or_default()
        .into_iter()
        .filter(|agent| agent.is_retired(now))
        .map(|agent| agent.id)
        .collect()
}

/// The roster's Agents whose retirement is due or near at `now`, for the check-in and the
/// log: `{agent, retire_on, on_retire, status}` each.
pub(super) fn retirements(roster: &Roster, now: i64) -> Vec<serde_json::Value> {
    roster
        .agent_ids()
        .filter_map(|id| roster.agent(None, id).ok())
        .filter_map(|agent| {
            let status = agent.retirement(now);
            (status != Retirement::Serving).then(|| {
                serde_json::json!({
                    "agent": agent.id,
                    "retire_on": agent.retire_on,
                    "on_retire": agent.on_retire.as_str(),
                    "status": status.as_str(),
                })
            })
        })
        .collect()
}

/// The clearance each posted Agent works at in each Operation now, beside its configured
/// one, with its aliases, for the check-in: `{OPERATION: {AGENT: {clearance, configured,
/// aliases, unreadable?}}}`. A grant that cannot be read shows `desk` and `unreadable: true`,
/// as the Station works the Agent.
pub(super) fn clearances(
    state: &DaemonState,
) -> BTreeMap<String, BTreeMap<String, crate::wire::AgentClearance>> {
    let now = state.clock.now();
    // One read of every grant: a read for each Agent in each Operation costs a round trip apiece.
    let reads = state.intake.clearance_grant_reads();
    if let Err(error) = &reads {
        eprintln!("ai6: clearance grants unreadable: {error}");
    }
    let mut operations = BTreeMap::new();
    for operation in state.roster.operations() {
        let posted = state.roster.agents_for_operation(&operation.id);
        let mut agents = BTreeMap::new();
        for agent in posted.unwrap_or_default() {
            let read = match &reads {
                Ok(reads) => match reads.get(&(operation.id.clone(), agent.id.clone())) {
                    Some(Ok(grant)) => Some(Some(grant.clone())),
                    Some(Err(error)) => {
                        eprintln!(
                            "ai6: clearance grant of Agent {:?} in {:?} unreadable: {error}",
                            agent.id, operation.id
                        );
                        None
                    }
                    None => Some(None),
                },
                Err(_) => None,
            };
            let grant = match &read {
                Some(grant) => grant.clone().filter(|grant| is_backed(state, grant)),
                None => Some(unreadable(state, &operation.id, &agent.id)),
            };
            let entry = crate::wire::AgentClearance {
                clearance: Some(agent.effective_clearance(operation, grant.as_ref(), now)),
                configured: Some(agent.clearance),
                aliases: agent.aliases,
                unreadable: read.is_none(),
            };
            agents.insert(agent.id, entry);
        }
        operations.insert(operation.id.clone(), agents);
    }
    operations
}

/// Logs each Agent whose retirement is due or near at `now`.
/// Each way an Agent's `handler_settings` are looser than its handler's default, as the handler
/// says. An Agent whose handler this Station cannot build is left out: a field runner hosting that
/// handler logs the same lines at each launch, and starting a Run reports settings that do
/// not read.
pub(super) fn handler_weakenings(plugins: &Plugins, roster: &Roster) -> Vec<String> {
    let mut weakened = Vec::new();
    for id in roster.agent_ids() {
        let Ok(agent) = roster.agent(None, id) else {
            continue;
        };
        for route in agent.route_list() {
            if route.handler_settings.is_empty() {
                continue;
            }
            let Ok(handler) = plugins.handler_with(&route.handler, &route.handler_settings) else {
                continue;
            };
            for line in handler.weakenings().unwrap_or_default() {
                weakened.push(format!("Agent {id:?} is weakened: {line}"));
            }
        }
    }
    weakened
}

/// Reports handler settings that widen reach, including failures to obtain a report.
pub(super) fn handler_notices(
    plugins: &Plugins,
    roster: &Roster,
) -> Vec<crate::station::settings_status::SettingsNotice> {
    use crate::station::settings_status::SettingsNotice;
    let mut notices = Vec::new();
    for id in roster.agent_ids() {
        let Ok(agent) = roster.agent(None, id) else {
            continue;
        };
        for route in agent.route_list() {
            if route.handler_settings.is_empty() {
                continue;
            }
            let scope = format!("Agent {id:?} handler {:?}", route.handler);
            match plugins.handler_with(&route.handler, &route.handler_settings) {
                Ok(handler) => match handler.weakenings() {
                    Ok(lines) => notices.extend(
                        lines
                            .iter()
                            .map(|line| SettingsNotice::handler(line).in_context(&scope)),
                    ),
                    Err(error) => notices.push(
                        SettingsNotice::fallback(format!("settings report unavailable: {error}"))
                            .in_context(&scope),
                    ),
                },
                Err(reason) => notices.push(
                    SettingsNotice::fallback(format!(
                        "cannot apply handler settings here: {reason}"
                    ))
                    .in_context(&scope),
                ),
            }
        }
    }
    notices
}

pub(super) fn log_retirements(roster: &Roster, now: i64) {
    for notice in retirements(roster, now) {
        eprintln!(
            "ai6: Agent {} {} on {} (on_retire {})",
            notice["agent"],
            match notice["status"].as_str() {
                Some("retiring") => "retires",
                _ => "retired",
            },
            notice["retire_on"].as_str().unwrap_or_default(),
            notice["on_retire"].as_str().unwrap_or_default(),
        );
    }
}

/// The outcome a Mission's state counts as, if any.
fn mission_outcome(state: MissionState) -> Option<AgentOutcome> {
    Some(match state {
        MissionState::Done => AgentOutcome::Done,
        MissionState::Failed => AgentOutcome::Failed,
        MissionState::Blown => AgentOutcome::Blown,
        MissionState::Abandoned => AgentOutcome::Abandoned,
        MissionState::Stalled => AgentOutcome::Stalled,
        _ => return None,
    })
}

/// The Mission and the model its Run was launched with.
fn launched(state: &DaemonState, mission_id: &str) -> Option<(Mission, Option<String>)> {
    let missions = state.missions.lock().ok()?;
    let mission = missions.get(mission_id).cloned()?;
    let model = missions
        .operation(mission_id)
        .and_then(|manifest| manifest.model);
    Some((mission, model))
}

/// Counts the Mission's state into its Agent's record when it is a finished or stalled one,
/// for Run `run`, which this Station holds. The Mission, the run and the outcome
/// name the event, so a state seen twice, or by the Station that adopted the Run, counts
/// once. Chief of Staff reviews are not the Agent's own work and are not counted.
pub(super) fn count_mission(state: &DaemonState, mission_id: &str, attempt: u32) {
    let Some((mission, launched)) = launched(state, mission_id) else {
        return;
    };
    if mission.trial.is_some() || super::vetting::is_review_mission(&mission) {
        return;
    }
    let (Some(outcome), Some(agent)) = (mission_outcome(mission.state), &mission.agent_id) else {
        return;
    };
    count(
        state,
        agent,
        mission.operation_id.as_deref(),
        outcome,
        format!("{mission_id}#{attempt}#{}", outcome.as_str()),
        launched,
    );
}

/// Counts Run `run` of a Mission as lost with its Station or runner: the
/// infrastructure's doing, never charged as the Agent's failure, even when the Mission fails.
pub(super) fn count_lost(state: &DaemonState, mission_id: &str, attempt: u32) {
    let Some((mission, launched)) = launched(state, mission_id) else {
        return;
    };
    let Some(agent) = &mission.agent_id else {
        return;
    };
    if mission.trial.is_some() || super::vetting::is_review_mission(&mission) {
        return;
    }
    count(
        state,
        agent,
        mission.operation_id.as_deref(),
        AgentOutcome::Lost,
        format!("{mission_id}#{attempt}#lost"),
        launched,
    );
}

/// Counts `outcome` for `agent` in `operation`, at the clearance it works at, for a Run
/// launched with `model` (`None`: the handler's default); `key` names the event. A record that
/// cannot be written is logged: counting never stops work.
pub(super) fn count(
    state: &DaemonState,
    agent: &str,
    operation: Option<&str>,
    outcome: AgentOutcome,
    key: String,
    model: Option<String>,
) {
    let mut report = AgentOutcomeReport::new(
        agent,
        operation.map(str::to_owned),
        outcome,
        key,
        state.clock.now() as f64,
    )
    .with_model(model);
    if let Ok(working) = effective(state, operation, agent) {
        report = report.at_clearance(working.clearance);
    }
    if let Err(error) = state.intake.record_agent_outcome(&report) {
        eprintln!(
            "ai6: {} of Agent {agent:?} was not counted: {error}",
            outcome.as_str()
        );
    }
}

/// The Agent a retry that names none goes to, chosen again from the roster as it is now: the
/// best posted Agent qualified for the Mission's role and its brief's tags, not quarantined,
/// held or retired, whose handler this Station can run. The Agent the Mission had keeps it when
/// it still qualifies and ranks as high.
pub(super) fn retry_agent(state: &DaemonState, mission: &Mission) -> Result<String, String> {
    let operation = mission.operation_id.as_deref();
    let role = mission.role_id.as_deref();
    let tags = state
        .intake
        .filed_brief(mission.mission_id.as_str())
        .ok()
        .flatten()
        .map(|filed| filed.brief.tags)
        .unwrap_or_default();
    let handlers = super::available_handlers(state);
    let best = select(state, operation, role, &tags, Some(&handlers), &[])
        .map_err(|error| format!("no Agent can take the retry: {error}"))?;
    let kept = mission.agent_id.as_deref().filter(|current| {
        *current != best.id
            && select(
                state,
                operation,
                role,
                &tags,
                Some(&handlers),
                &others(state, operation, current),
            )
            .is_ok_and(|agent| agent.id == *current && agent.priority == best.priority)
    });
    Ok(kept.map_or(best.id, str::to_owned))
}

/// Every Agent of the roster but `kept`, so a selection can only find `kept`.
fn others(state: &DaemonState, operation: Option<&str>, kept: &str) -> Vec<String> {
    state
        .roster
        .agent_ids()
        .filter(|id| *id != kept)
        .filter_map(|id| state.roster.agent(operation, id).ok().map(|agent| agent.id))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::tests::test_state;
    use super::super::{Clock, apply_event_state, resolve_brief_assignment};
    use super::handler_weakenings;
    use crate::MissionId;
    use crate::directorates::m::mission::{LaunchManifest, MissionState, RunHold};
    use crate::directorates::registry::runs::NewRun;
    use crate::directorates::registry::store::Brief;
    use coqui_acp_provider::AgentEvent;

    /// 2027-01-31T00:01:00Z, a minute into the retirement day.
    const AFTER_RETIREMENT: i64 = 1_801_353_660;

    const RETIRING: &str = "[role.case-officer]\npurpose = \"Run a Mission.\"\npolicy = \"Report back.\"\n[agent.007]\nhandler = \"mock-agent\"\nroles = [\"case-officer\"]\nclearance = \"00\"\npriority = 10\nretire_on = \"2027-01-31\"\non_retire = \"retired\"\n[agent.008]\nhandler = \"mock-agent\"\nroles = [\"case-officer\"]\nclearance = \"field\"\npriority = 5\nretire_on = \"2027-01-31\"\n";

    #[test]
    fn an_agents_handler_settings_are_reported_as_its_handlers_weakenings() {
        let root = tempfile::tempdir().unwrap();
        let state = test_state(
            root.path(),
            "",
            "[agent.007]\nhandler = \"mock-denied\"\n             [agent.007.handler_settings]\nallowed_tools = [\"WebFetch\"]\n             [agent.008]\nhandler = \"mock-denied\"\n             [agent.009]\nhandler = \"not-on-this-station\"\n             [agent.009.handler_settings]\nallowed_tools = [\"WebFetch\"]\n",
        );
        assert_eq!(
            handler_weakenings(&state.plugins, &state.roster),
            ["Agent \"007\" is weakened: allowed_tools = [\"WebFetch\"]"]
        );
    }

    fn brief(role: &str, agent: Option<&str>) -> Brief {
        serde_json::from_value(serde_json::json!({
            "title": "Inspect", "id": "b-1", "operation": "G", "role": role, "agent": agent,
        }))
        .unwrap()
    }

    #[test]
    fn a_brief_for_an_operation_with_nowhere_to_work_is_refused_naming_it() {
        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), "parent = \"P\"\n[operation.P]\n", RETIRING);
        let for_parent: Brief = serde_json::from_value(serde_json::json!({
            "title": "Inspect", "id": "b-2", "operation": "P", "role": "case-officer",
        }))
        .unwrap();
        assert_eq!(
            resolve_brief_assignment(&state, &for_parent).unwrap_err(),
            "Operation \"P\" has nowhere to work"
        );
        assert_eq!(state.roster.parent("G"), Some("P"));
        assert!(resolve_brief_assignment(&state, &brief("case-officer", None)).is_ok());
    }

    #[test]
    fn a_check_in_carries_every_operations_lineage() {
        let root = tempfile::tempdir().unwrap();
        let state = test_state(
            root.path(),
            "parent = \"P\"\n[operation.P]\nparent = \"ROOT\"\n[operation.ROOT]\n",
            RETIRING,
        );
        super::super::publish_station_check_in(&state);
        let stations = state.intake.stations(std::time::Duration::MAX).unwrap();
        assert_eq!(
            stations[0].info()["operation_lineage"],
            serde_json::json!({"G": ["P", "ROOT"], "P": ["ROOT"], "ROOT": []})
        );
        // Only an Operation with a name is listed.
        assert_eq!(stations[0].info()["operation_names"], serde_json::json!({}));
    }

    #[test]
    fn retired_agents_pass_their_work_to_the_backup_and_desk_duty_caps_clearance() {
        let root = tempfile::tempdir().unwrap();
        let mut state = test_state(root.path(), "clearance = \"00\"\n", RETIRING);
        state.clock = Clock(Arc::new(|| AFTER_RETIREMENT));

        let mission = state
            .missions
            .lock()
            .unwrap()
            .get("mission-1")
            .cloned()
            .unwrap();
        assert!(super::reassign_if_unavailable(&state, &mission));
        let reassigned = state
            .missions
            .lock()
            .unwrap()
            .get("mission-1")
            .cloned()
            .unwrap();
        assert_eq!(reassigned.agent_id.as_deref(), Some("008"));
        assert_eq!(
            super::effective(&state, Some("G"), "008")
                .unwrap()
                .clearance,
            "desk",
            "008 is on desk duty"
        );
        assert_eq!(
            resolve_brief_assignment(&state, &brief("case-officer", Some("007"))).unwrap_err(),
            "Agent \"007\" retired on 2027-01-31"
        );
        let statuses: Vec<_> = super::retirements(&state.roster, state.clock.now())
            .into_iter()
            .map(|notice| notice["status"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(statuses, ["retired", "desk_duty"]);

        // A role whose only Agent is retired fails assignment, naming it.
        let alone = tempfile::tempdir().unwrap();
        let only = RETIRING.split("[agent.008]").next().unwrap();
        let mut state = test_state(alone.path(), "clearance = \"00\"\n", only);
        state.clock = Clock(Arc::new(|| AFTER_RETIREMENT));
        assert_eq!(
            resolve_brief_assignment(&state, &brief("case-officer", None)).unwrap_err(),
            "no qualified Agent for role \"case-officer\"; 007 retired on 2027-01-31"
        );
        let mission = state
            .missions
            .lock()
            .unwrap()
            .get("mission-1")
            .cloned()
            .unwrap();
        assert!(
            !super::reassign_if_unavailable(&state, &mission),
            "its queued Mission waits"
        );
        let waiting = state
            .missions
            .lock()
            .unwrap()
            .get("mission-1")
            .cloned()
            .unwrap();
        assert_eq!(
            waiting.waiting.as_deref(),
            Some("Agent \"007\" retired on 2027-01-31; no other qualified Agent can take it")
        );
        assert!(!super::reassign_if_unavailable(&state, &waiting));
        let told: Vec<_> = state
            .intake
            .timeline_events("G")
            .unwrap()
            .into_iter()
            .filter(|event| event.kind == "mission" && event.action == "waiting")
            .collect();
        assert_eq!(told.len(), 1, "told once per reason");
    }

    const AGENTS: &str =
        "[agent.007]\nhandler = \"mock-agent\"\nmodel = \"opus\"\nclearance = \"field\"\n";

    fn event(kind: &str) -> AgentEvent {
        AgentEvent {
            kind: kind.to_owned(),
            text: None,
            data: None,
            limit: None,
            tools: Vec::new(),
            report: None,
        }
    }

    fn work(state: &super::DaemonState, mission: &str) {
        state
            .missions
            .lock()
            .unwrap()
            .transition(mission, MissionState::Working)
            .unwrap();
    }

    /// Gives `mission` a Run record held by this Station, run `run`, launched with
    /// `model`.
    fn launch(state: &super::DaemonState, mission: &str, model: &str, attempt: u32) {
        let record = state
            .intake
            .open_run(
                NewRun::new(format!("s-{mission}-{attempt}"), mission, "test")
                    .with_number(attempt, None),
                std::time::Duration::from_secs(600),
            )
            .unwrap();
        let manifest = LaunchManifest {
            pool: None,
            handler_provider: "mock-agent".to_owned(),
            terminal_provider: "mock-terminal".to_owned(),
            working_directory: std::env::temp_dir().to_string_lossy().into_owned(),
            model: Some(model.to_owned()),
            effort: None,
            cover: None,
            station_id: Some("test".to_owned()),
            theater_id: None,
            mode: Default::default(),
            run: Some(RunHold {
                id: record.id,
                number: record.number,
                fence: record.fence,
            }),
            runner: None,
            clearance: None,
            overlays: Vec::new(),
        };
        state
            .missions
            .lock()
            .unwrap()
            .set_operation(mission, manifest)
            .unwrap();
    }

    fn create(state: &super::DaemonState, mission: &str, role: Option<&str>) {
        state
            .missions
            .lock()
            .unwrap()
            .create(
                MissionId::try_new(mission).unwrap(),
                Some("G".to_owned()),
                "more work".to_owned(),
                Some("007".to_owned()),
                role.map(str::to_owned),
            )
            .unwrap();
    }

    fn tally(
        state: &super::DaemonState,
    ) -> crate::directorates::registry::agent_records::OperationRecord {
        state
            .intake
            .agent_record("007")
            .unwrap()
            .unwrap_or_else(|| {
                crate::directorates::registry::agent_records::AgentRecord::new("007")
            })
            .in_operation("G")
    }

    #[test]
    fn a_re_attached_mission_that_ends_with_a_core_tool_refused_is_failed_not_done() {
        use crate::directorates::m::mission::Denial;
        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), "", AGENTS);
        let refuse = |mission: &str, tool: &str, reattached: bool| {
            create(&state, mission, None);
            work(&state, mission);
            state
                .missions
                .lock()
                .unwrap()
                .note_denials(mission, vec![Denial::named(tool, None, "rules")])
                .unwrap();
            if reattached {
                super::super::REATTACHED
                    .lock()
                    .unwrap()
                    .insert((super::super::daemon_key(&state), mission.to_owned()));
            }
            apply_event_state(&state, mission, &event("completed"));
            state.missions.lock().unwrap().get(mission).unwrap().state
        };
        assert_eq!(refuse("m-1", "Bash", true), MissionState::Failed);
        let missions = state.missions.lock().unwrap();
        let said = missions.get("m-1").unwrap().reported_failure.clone();
        drop(missions);
        assert!(said.unwrap().contains("Bash refused"));
        assert_eq!(
            refuse("m-2", "Bash", false),
            MissionState::Done,
            "a Run started here is judged as it always was"
        );
        assert_eq!(
            refuse("m-3", "WebFetch", true),
            MissionState::Done,
            "a tool no work depends on"
        );
    }

    #[test]
    fn a_held_run_counts_once_per_run_and_outcome_under_its_launch_model() {
        let root = tempfile::tempdir().unwrap();
        // The roster now names sonnet; the Runs were launched with opus.
        let state = test_state(root.path(), "", &AGENTS.replace("opus", "sonnet"));
        launch(&state, "mission-1", "opus", 1);
        work(&state, "mission-1");
        apply_event_state(&state, "mission-1", &event("completed"));
        launch(&state, "mission-2", "opus", 1);
        work(&state, "mission-2");
        apply_event_state(&state, "mission-2", &event("stalled"));
        apply_event_state(&state, "mission-2", &event("completed"));
        super::count_mission(&state, "mission-2", 1);

        let record = tally(&state);
        assert_eq!(
            (record.tally.done, record.tally.stalled, record.tally.failed),
            (2, 1, 0)
        );
        assert_eq!(record.by_clearance["field"].done, 2);
        assert!(record.last_mission_at.is_some());
        let models: Vec<_> = record
            .model_history
            .iter()
            .map(|tenure| tenure.model.as_deref())
            .collect();
        assert_eq!(models, [Some("opus")], "the launch record names the model");

        // A Mission this Station holds no Run for, or no longer holds, counts nothing.
        create(&state, "mission-3", None);
        work(&state, "mission-3");
        apply_event_state(&state, "mission-3", &event("completed"));
        create(&state, "mission-4", None);
        launch(&state, "mission-4", "opus", 1);
        {
            let mut missions = state.missions.lock().unwrap();
            let mut manifest = missions.operation("mission-4").unwrap();
            let hold = manifest.run.as_mut().unwrap();
            hold.fence += 1;
            missions.set_operation("mission-4", manifest).unwrap();
        }
        work(&state, "mission-4");
        apply_event_state(&state, "mission-4", &event("completed"));
        assert_eq!(
            tally(&state).tally.done,
            2,
            "fenced out or unheld: not counted"
        );

        // The next occupant's Runs open a second tenure.
        create(&state, "mission-5", None);
        launch(&state, "mission-5", "sonnet", 1);
        work(&state, "mission-5");
        apply_event_state(&state, "mission-5", &event("completed"));
        let record = tally(&state);
        assert_eq!(record.tally.done, 3);
        assert_eq!(record.tally_of_model(Some("sonnet")).done, 1);
    }

    #[test]
    fn a_run_record_names_its_agent_and_how_its_mission_ended() {
        use crate::directorates::registry::runs::RunStatus;

        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), "", AGENTS);
        let run = |mission: &str| {
            state
                .intake
                .run(&format!("s-{mission}-1"))
                .unwrap()
                .unwrap()
        };
        for mission in ["mission-1", "mission-2"] {
            launch(&state, mission, "opus", 1);
            work(&state, mission);
        }
        super::super::recovery::record_launch(&state, "mission-1");
        assert_eq!(
            run("mission-1")
                .launch
                .and_then(|launch| launch.agent)
                .as_deref(),
            Some("007"),
            "the codename the Mission was posted to"
        );

        apply_event_state(&state, "mission-1", &event("completed"));
        let done = run("mission-1");
        assert_eq!(done.status, RunStatus::Ended);
        assert_eq!(done.result.as_ref().unwrap().state, "done");
        assert!(done.closed_at.is_some());

        apply_event_state(&state, "mission-2", &event("stalled"));
        let stalled = run("mission-2");
        assert_eq!(stalled.status, RunStatus::Active, "a stall can resume");
        assert_eq!(stalled.result.unwrap().state, "stalled");
        assert_eq!(
            crate::directorates::m::scorecard::judge(&done),
            crate::directorates::m::scorecard::Judgment::Done
        );
    }

    #[test]
    fn a_run_record_keeps_how_many_changes_its_safe_house_reported() {
        use crate::directorates::q::safehouse::SafeHouseReport;

        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), "", AGENTS);
        let report = |changes: &[&str]| SafeHouseReport {
            path: "/w".to_owned(),
            branch: Some("mission".to_owned()),
            base: None,
            kept: !changes.is_empty(),
            changes: changes.iter().map(|line| (*line).to_owned()).collect(),
        };
        create(&state, "mission-3", None);
        for mission in ["mission-1", "mission-2", "mission-3"] {
            launch(&state, mission, "opus", 1);
            work(&state, mission);
        }
        let mut missions = state.missions.lock().unwrap();
        missions
            .set_safe_house("mission-1", report(&["first change", "second change"]))
            .unwrap();
        missions.set_safe_house("mission-2", report(&[])).unwrap();
        drop(missions);

        for mission in ["mission-1", "mission-2", "mission-3"] {
            apply_event_state(&state, mission, &event("completed"));
        }
        let changes = |mission: &str| {
            state
                .intake
                .run(&format!("s-{mission}-1"))
                .unwrap()
                .unwrap()
                .result
                .unwrap()
                .changes
        };
        assert_eq!(changes("mission-1"), Some(2));
        assert_eq!(changes("mission-2"), Some(0), "none made, and it said so");
        assert_eq!(changes("mission-3"), None, "no safe house reported");
    }

    #[test]
    fn an_unreadable_grant_is_desk_in_the_check_in_as_at_work() {
        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), "", AGENTS);
        let grants = root.path().join("registry/clearance-grants/G");
        std::fs::create_dir_all(&grants).unwrap();
        std::fs::write(grants.join("007.json"), b"{ not a grant").unwrap();
        assert_eq!(
            super::effective(&state, Some("G"), "007")
                .unwrap()
                .clearance,
            "desk"
        );
        let shown = &super::clearances(&state)["G"]["007"];
        assert_eq!(shown.clearance.as_deref(), Some("desk"));
        assert_eq!(shown.configured.as_deref(), Some("field"));
        assert!(shown.unreadable);
    }

    #[test]
    fn a_lost_run_is_not_the_agents_failure_and_reviews_do_not_count() {
        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), "", AGENTS);
        launch(&state, "mission-1", "opus", 2);
        work(&state, "mission-1");
        super::super::recovery::give_up(&state, "mission-1", None, "runner gone");
        let failed = state
            .missions
            .lock()
            .unwrap()
            .get("mission-1")
            .cloned()
            .unwrap();
        assert_eq!(
            failed.state,
            MissionState::Failed,
            "no brief to queue again"
        );
        let record = tally(&state);
        assert_eq!((record.tally.lost, record.tally.failed), (1, 0));
        assert_eq!(record.tally.failure_rate(), None);

        let review = "G-2".to_owned();
        create(
            &state,
            &review,
            Some(crate::directorates::m::vetting::CHIEF_OF_STAFF_ROLE),
        );
        let reviewing = crate::directorates::registry::bona_fides::Provenance::new(
            crate::directorates::registry::bona_fides::Origin::Review,
            &brief("chief-of-staff", None),
            "hq",
            1,
        );
        state
            .missions
            .lock()
            .unwrap()
            .record_provenance(&review, reviewing)
            .unwrap();
        launch(&state, &review, "opus", 1);
        work(&state, &review);
        apply_event_state(&state, &review, &event("completed"));
        assert_eq!(
            tally(&state).tally.done,
            0,
            "a review is not the Agent's own work"
        );
    }

    const LOST_ROLE: &str = "[role.case-officer]\npurpose = \"Run a Mission.\"\npolicy = \"Report back.\"\n[role.reviewer]\npurpose = \"Review.\"\npolicy = \"Report back.\"\n[agent.007]\nhandler = \"mock-agent\"\nroles = [\"reviewer\"]\npriority = 10\n[agent.008]\nhandler = \"mock-agent\"\nroles = [\"case-officer\"]\npriority = 5\n";

    /// A Mission of Operation G for `case-officer`, pinned to 007 and working.
    fn working_for_007(state: &super::super::DaemonState) {
        let mut missions = state.missions.lock().unwrap();
        missions
            .create(
                MissionId::try_new("m-role").unwrap(),
                Some("G".to_owned()),
                "work".to_owned(),
                Some("007".to_owned()),
                Some("case-officer".to_owned()),
            )
            .unwrap();
        missions
            .transition("m-role", MissionState::Working)
            .unwrap();
    }

    fn held(state: &super::super::DaemonState) -> crate::directorates::m::mission::Mission {
        state
            .missions
            .lock()
            .unwrap()
            .get("m-role")
            .cloned()
            .unwrap()
    }

    #[test]
    fn a_claimed_mission_whose_agent_lost_its_role_is_reposted_to_the_next_qualified_agent_not_failed()
     {
        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), "", LOST_ROLE);
        working_for_007(&state);
        super::repost_unqualified_all(&state);
        let moved = held(&state);
        assert_eq!(moved.state, MissionState::Queued);
        assert_eq!(moved.agent_id.as_deref(), Some("008"));
        assert!(moved.failure.is_none());
        let told: Vec<_> = state
            .intake
            .timeline_events("G")
            .unwrap()
            .into_iter()
            .filter(|event| event.action == "reposted")
            .collect();
        assert_eq!(told.len(), 1);
    }

    #[tokio::test]
    async fn a_queued_missions_start_with_an_agent_that_lost_its_role_is_a_conflict_not_a_failure()
    {
        use super::super::{ApiErrorResponse, StartMission, start_mission};
        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), "", LOST_ROLE);
        state
            .missions
            .lock()
            .unwrap()
            .create(
                MissionId::try_new("m-q").unwrap(),
                Some("G".to_owned()),
                "work".to_owned(),
                Some("007".to_owned()),
                Some("case-officer".to_owned()),
            )
            .unwrap();
        let refused = start_mission(
            axum::extract::State(state.clone()),
            axum::extract::Path("m-q".to_owned()),
            axum::Json(StartMission {
                working_directory: None,
                initial_context: Vec::new(),
                environment: Default::default(),
            }),
        )
        .await;
        assert!(matches!(
            refused,
            Err(ApiErrorResponse(axum::http::StatusCode::CONFLICT, _))
        ));
        let queued = state.missions.lock().unwrap().get("m-q").cloned().unwrap();
        assert!(super::reassign_if_unavailable(&state, &queued));
        let queued = state.missions.lock().unwrap().get("m-q").cloned().unwrap();
        assert_eq!(queued.agent_id.as_deref(), Some("008"));
    }

    #[test]
    fn with_no_qualified_agent_it_is_blocked_re_postable_with_the_reason_and_leaves_working() {
        let root = tempfile::tempdir().unwrap();
        let only = LOST_ROLE.replace("[agent.008]", "[agent.009]");
        let only = only.replace("roles = [\"case-officer\"]", "roles = [\"reviewer\"]");
        let mut state = test_state(root.path(), "", &only);
        working_for_007(&state);
        super::repost_unqualified_all(&state);
        let blocked = held(&state);
        assert_eq!(blocked.state, MissionState::Blocked);
        assert!(blocked.failure.is_none());
        assert_eq!(
            blocked.blocked_reason.as_deref(),
            Some("no Agent holds role \"case-officer\" (was 007): re-post when one does")
        );
        // Again, it tells nothing new.
        super::repost_unqualified_all(&state);
        super::repost_unqualified_all(&state);
        let told = state
            .intake
            .timeline_events("G")
            .unwrap()
            .into_iter()
            .filter(|event| event.action == "blocked")
            .count();
        assert_eq!(told, 1);

        // An Agent that holds the role again takes it on the next pass.
        std::fs::write(root.path().join("agents.toml"), LOST_ROLE).unwrap();
        state.roster = Arc::new(crate::directorates::m::roster::Roster::load(root.path()).unwrap());
        super::repost_unqualified_all(&state);
        let moved = held(&state);
        assert_eq!(moved.state, MissionState::Queued);
        assert_eq!(moved.agent_id.as_deref(), Some("008"));
    }
}
