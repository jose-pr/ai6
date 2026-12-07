//! Promotion at Headquarters: M puts Agents up for a higher clearance and carries out the
//! promotions a person signs.
//!
//! Each round, for every Agent posted to an Operation, M reads its record there. When it
//! meets the Operation's promotion step, M files a green ink request of kind `clearance`
//! (target `AGENT:CLEARANCE@OPERATION`) on the Agent's behalf: Mission `promotion-AGENT`,
//! Run `m`. Filing again finds the same request, so there is one per step until the
//! record meets the step's Mission count once more. A request a person approved is spent,
//! then becomes a clearance grant for the model and configured clearance the Agent has, so
//! removing the grant is final. A quarantine takes away a raised grant (the Registry removes
//! it with the quarantine; a round finding one left takes it back): the Agent goes back to its
//! configured clearance and must earn the step again. Nothing here raises a clearance without
//! a person's signature.

use super::{DaemonState, agents, medical};
use crate::TimelineDetailKey;
use crate::directorates::m::approvals::ActionScope;
use crate::directorates::m::promotion::{CLEARANCE_KIND, PromotionSubject};
use crate::directorates::m::roster::{Operation, Retirement};
use crate::directorates::m::scorecard::{self, Judgment};
use crate::directorates::registry::agent_records::{AgentTally, NO_OPERATION};
use crate::directorates::registry::approvals::{
    ApprovalRequest, ApprovalStatus, Decision, EXPIRY_SIGNER,
};
use crate::directorates::registry::clearance::ClearanceGrant;
use crate::directorates::registry::runs::RunRecord;
use crate::directorates::registry::store::AuditRecord;
use crate::directorates::registry::timeline::TimelineEvent;
use crate::{MissionId, RunId};

/// The Run M files promotion requests under.
pub(super) const PROMOTION_RUN: &str = "m";
const TIMELINE_KIND: &str = "clearance";

/// The Mission a promotion request for `agent` is filed under.
pub(super) fn promotion_mission(agent: &str) -> String {
    format!("promotion-{agent}")
}

/// The green ink target of a request to raise `agent` to `clearance` in `operation`.
pub(super) fn promotion_target(agent: &str, clearance: &str, operation: &str) -> String {
    format!("{agent}:{clearance}@{operation}")
}

/// One promotion round over every Operation of the roster. Runs on the Headquarters Station.
pub(super) fn round(state: &DaemonState) {
    let records = match state.intake.agent_records() {
        Ok(records) => records,
        Err(error) => {
            tracing::warn!(%error, "Agent records unreadable; no promotion round");
            return;
        }
    };
    let runs = match state.intake.runs() {
        Ok(runs) => runs,
        Err(error) => {
            tracing::warn!(%error, "Run records unreadable; no promotion round");
            return;
        }
    };
    for operation in state.roster.operations() {
        let posted = state.roster.agents_for_operation(&operation.id);
        for agent in posted.unwrap_or_default() {
            let record = records.iter().find(|record| record.agent == agent.id);
            consider(state, operation, &agent, record, &runs);
        }
    }
}

/// `counted` with each of the Agent's Runs a person disputed moved from done to failed.
///
/// The Agent's record counts a Mission done when it ends, and a verdict written later changes
/// the Run and the scorecard only, so promotion would still credit a done the person
/// disputed. The stored record is left as written; a later `confirmed` verdict makes the
/// Run count as done again, so the credit returns on the next round. Only Runs of the
/// occupying `model` that ended in the current tenure (from `since`) are in `counted`.
fn credited(
    mut counted: AgentTally,
    runs: &[RunRecord],
    operation: &str,
    agent: &str,
    model: Option<&str>,
    since: f64,
) -> AgentTally {
    let disputed = runs
        .iter()
        .filter(|run| run.operation.as_deref() == Some(operation))
        .filter(|run| {
            run.launch.as_ref().is_some_and(|launch| {
                launch.agent.as_deref() == Some(agent) && launch.model.as_deref() == model
            })
        })
        .filter(|run| run.closed_at.or(run.opened_at).is_none_or(|at| at >= since))
        .filter(|run| {
            run.result
                .as_ref()
                .is_some_and(|result| result.state == "done")
        })
        .filter(|run| scorecard::judge(run) == Judgment::Disputed)
        .count() as u64;
    let moved = disputed.min(counted.done);
    counted.done -= moved;
    counted.failed += moved;
    counted
}

fn consider(
    state: &DaemonState,
    operation: &Operation,
    agent: &crate::directorates::m::roster::Agent,
    record: Option<&crate::directorates::registry::agent_records::AgentRecord>,
    runs: &[RunRecord],
) {
    let Some(grant) = agents::grant_of(state, &operation.id, &agent.id) else {
        return;
    };
    let now = state.clock.now();
    if medical::is_quarantined(state, &agent.id, Some(&operation.id)) {
        if let Some(grant) = grant.filter(ClearanceGrant::raises) {
            take_back(state, &grant, "the Agent was quarantined");
        }
        return;
    }
    // An operator's lower grant is a decision M does not argue with.
    if grant
        .as_ref()
        .is_some_and(|grant| !grant.raises() && grant.is_live(now as f64))
        || agent.retirement(now) != Retirement::Serving
    {
        return;
    }
    let Some(record) = record else {
        return;
    };
    let backed = grant
        .clone()
        .filter(|grant| agents::is_backed(state, grant));
    let current = agent.effective_clearance(operation, backed.as_ref(), now);
    // Missions count only for the model that occupies the codename now; incidents of any
    // model, and quarantines of every Operation, keep the quiet period.
    let here = record.in_operation(&operation.id);
    let occupant_model = agent.occupant_model();
    let counted = credited(
        here.tally_of_model(occupant_model.as_deref()),
        runs,
        &operation.id,
        &agent.id,
        occupant_model.as_deref(),
        here.model_history.last().map_or(0.0, |tenure| tenure.from),
    );
    let elsewhere = record.in_operation(NO_OPERATION);
    let incidents = [&here.tally, &elsewhere.tally];
    let Some(promotion) = operation.promotion.due(
        &current,
        &operation.clearance,
        &counted,
        &incidents,
        now as f64,
    ) else {
        return;
    };
    let occupant = agent.occupant_model();
    let brief = operation.promotion.brief(
        &promotion,
        &PromotionSubject {
            agent: &agent.id,
            model: occupant.as_deref(),
            operation: &operation.id,
            ceiling: &operation.clearance,
        },
        &counted,
        &incidents,
        now as f64,
    );
    let target = promotion_target(&agent.id, &promotion.to, &operation.id);
    let request = match promotion_request(state, operation, &agent.id, &target, &promotion, brief) {
        Ok(request) => request,
        Err(error) => {
            tracing::warn!("promotion of Agent {:?} not filed: {error}", agent.id);
            return;
        }
    };
    match state.intake.request_approval(&request) {
        Ok(ApprovalStatus::Pending(stored)) => {
            if stored.requested_at == request.requested_at {
                tracing::info!(
                    "Agent {:?} put up for {} in {:?}: green ink {}",
                    agent.id,
                    promotion.to,
                    operation.id,
                    stored.id
                );
                record_event(state, &stored, "requested", "m");
                audit(state, "agent.promotion.requested", "m", &stored, now as f64);
            }
        }
        Ok(ApprovalStatus::Decided(approval)) => {
            let signed_by_a_person = approval.decision == Decision::Approved
                && approval.request.run.as_str() == PROMOTION_RUN
                && approval.request.scope.kind == CLEARANCE_KIND
                && approval.request.scope.target == target
                && approval.signer != EXPIRY_SIGNER
                && !approval.signer.starts_with("class:");
            if !signed_by_a_person || !approval.is_live(now as f64) || approval.spent_at.is_some() {
                return;
            }
            raise(
                state,
                &approval.request,
                &promotion.to,
                &approval.signer,
                agent,
                grant,
            );
        }
        Err(error) => tracing::warn!("promotion of Agent {:?} not filed: {error}", agent.id),
    }
}

fn promotion_request(
    state: &DaemonState,
    operation: &Operation,
    agent: &str,
    target: &str,
    promotion: &crate::directorates::m::promotion::Promotion,
    brief: String,
) -> std::io::Result<ApprovalRequest> {
    let invalid = |_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid identity");
    // The brief is the signer's whole picture; one too large for the Registry's reason bound
    // falls back to the one-clause summary.
    let reason = if state
        .intake
        .limits()
        .approvals
        .reason_bytes
        .allows(brief.len())
    {
        brief
    } else {
        tracing::info!(
            "promotion brief for Agent {agent:?} is longer than a request's reason may be; \
             filing the summary"
        );
        promotion.reason.clone()
    };
    let request = ApprovalRequest::try_new(
        operation.id.clone(),
        MissionId::try_new(promotion_mission(agent)).map_err(invalid)?,
        RunId::try_new(PROMOTION_RUN).map_err(invalid)?,
        agent,
        ActionScope::try_new(CLEARANCE_KIND, target)?,
        reason,
        &format!("{target}#{}", promotion.round),
        &state.intake.limits().approvals,
    )?;
    Ok(request.expiring(state.clock.now() as f64, operation.green_ink.request_ttl()))
}

/// The heading of a promotion brief, or the reason itself when it is not one.
fn summary_of(reason: &str) -> String {
    reason
        .lines()
        .find_map(|line| line.strip_prefix("# "))
        .unwrap_or(reason)
        .to_owned()
}

/// Spends the approval, then writes the grant it earned for the Agent's current occupant, but
/// only if the Agent's grant is still `current`, the one this round read: a lower an operator
/// wrote meanwhile stands. Spending first means a grant removed later (revoked, taken back by
/// a quarantine) is never written again.
fn raise(
    state: &DaemonState,
    request: &ApprovalRequest,
    clearance: &str,
    signer: &str,
    agent: &crate::directorates::m::roster::Agent,
    current: Option<ClearanceGrant>,
) {
    let now = state.clock.now() as f64;
    match state
        .intake
        .spend_approval(&request.operation, &request.id, now)
    {
        Ok(true) => {}
        Ok(false) => return,
        Err(error) => {
            tracing::error!("promotion approval {:?} not spent: {error}", request.id);
            return;
        }
    }
    let grant = ClearanceGrant::raise(
        request.agent.clone(),
        request.operation.clone(),
        clearance,
        request.id.clone(),
        signer,
        now,
    )
    .for_occupant(agent.occupant_model(), agent.clearance.clone())
    .because(summary_of(&request.reason));
    match state
        .intake
        .replace_clearance_grant(current.as_ref(), &grant)
    {
        Ok(true) => {
            tracing::info!(
                "Agent {:?} raised to {clearance} in {:?}, signed by {signer}",
                request.agent,
                request.operation
            );
            record_event(state, request, "raised", signer);
            audit(state, "agent.clearance.raised", signer, request, now);
            // A quarantine stored after this write removes the raise itself; one stored
            // between this round's check and the write is caught here.
            if medical::is_quarantined(state, &request.agent, Some(&request.operation)) {
                take_back(state, &grant, "the Agent was quarantined");
            }
        }
        Ok(false) => tracing::info!(
            "Agent {:?} not raised in {:?}: its clearance grant changed meanwhile",
            request.agent,
            request.operation
        ),
        Err(error) => tracing::warn!("clearance of Agent {:?} not raised: {error}", request.agent),
    }
}

/// Removes a raised grant, and withdraws its approval while that is still live.
fn take_back(state: &DaemonState, grant: &ClearanceGrant, why: &str) {
    let by = format!("station:{}", state.station_id);
    let now = state.clock.now() as f64;
    match state
        .intake
        .remove_clearance_grant(&grant.operation, &grant.agent)
    {
        Ok(Some(_)) => {}
        Ok(None) => return,
        Err(error) => {
            tracing::error!(
                "raised clearance of Agent {:?} not taken back: {error}",
                grant.agent
            );
            return;
        }
    }
    if let Some(approval) = &grant.approval {
        let _ = state.intake.revoke_approval(
            &grant.operation,
            approval,
            &crate::directorates::registry::approvals::Revocation::new(&by, now, None),
        );
    }
    tracing::info!(
        "Agent {:?} back at its configured clearance in {:?}: {why}",
        grant.agent,
        grant.operation
    );
    let record = AuditRecord {
        id: format!("agent.clearance.revoked-{}", uuid::Uuid::new_v4().simple()),
        actor: by,
        action: "agent.clearance.revoked".to_owned(),
        operation: grant.operation.clone(),
        resource: None,
        target: format!("{} {}", grant.agent, grant.clearance),
        at: now,
    };
    if let Err(error) = state.intake.record_audit(&record) {
        tracing::error!(%error, "clearance audit record was not written");
    }
}

fn record_event(state: &DaemonState, request: &ApprovalRequest, action: &str, actor: &str) {
    let event = TimelineEvent::new(
        TIMELINE_KIND,
        action,
        &request.operation,
        state.clock.now() as f64,
    )
    .actor(actor)
    .detail(TimelineDetailKey::Agent, &request.agent)
    .detail(TimelineDetailKey::Target, &request.scope.target)
    .detail(TimelineDetailKey::Request, &request.id);
    if let Err(error) = state.intake.record_event(&event) {
        tracing::warn!(%error, "clearance timeline event was not written");
    }
}

fn audit(state: &DaemonState, action: &str, actor: &str, request: &ApprovalRequest, at: f64) {
    let record = AuditRecord {
        id: format!("{action}-{}", uuid::Uuid::new_v4().simple()),
        actor: actor.to_owned(),
        action: action.to_owned(),
        operation: request.operation.clone(),
        resource: None,
        target: format!("{} {}", request.id, request.scope.target),
        at,
    };
    if let Err(error) = state.intake.record_audit(&record) {
        tracing::error!(%error, "clearance audit record {action} was not written");
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::test_state;
    use super::super::{DaemonState, agents, medical};
    use crate::directorates::registry::agent_records::{AgentOutcome, AgentOutcomeReport};
    use crate::directorates::registry::approvals::Ruling;
    use crate::directorates::registry::clearance::ClearanceGrant;
    use crate::directorates::registry::runs::{
        MissionVerdict, NewRun, OutcomeVerdict, RunLaunch, RunResult, RunStatus, RunUpdate,
    };
    use std::time::Duration;

    const SETTINGS: &str = "clearance = \"00\"\n[operation.L]\nclearance = \"00\"\n";
    const AGENTS: &str = "[agent.007]\nhandler = \"mock-agent\"\nclearance = \"desk\"\n";

    fn done(state: &DaemonState, missions: u32) {
        let now = state.clock.now() as f64;
        for mission in 0..missions {
            state
                .intake
                .record_agent_outcome(&AgentOutcomeReport::new(
                    "007",
                    Some("G".to_owned()),
                    AgentOutcome::Done,
                    format!("m-{mission}#3"),
                    now - 100.0,
                ))
                .unwrap();
        }
    }

    fn clearance_in(state: &DaemonState, operation: &str) -> String {
        agents::effective(state, Some(operation), "007")
            .unwrap()
            .clearance
    }

    fn pending(state: &DaemonState) -> Vec<String> {
        state
            .intake
            .pending_approvals("G", state.clock.now() as f64)
            .unwrap()
            .into_iter()
            .map(|request| request.scope.target)
            .collect()
    }

    #[test]
    fn a_promotion_request_is_a_brief_a_person_can_decide_from() {
        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), SETTINGS, AGENTS);
        done(&state, 12);
        super::round(&state);
        let now = state.clock.now() as f64;
        let request = state.intake.pending_approvals("G", now).unwrap().remove(0);
        let brief = &request.reason;
        assert!(
            brief.starts_with("---\nkind: \"clearance_promotion\"\n"),
            "{brief}"
        );
        for wanted in [
            "agent: \"007\"",
            "operation: \"G\"",
            "from: \"desk\"",
            "to: \"field\"",
            "# Raise 007 from desk to field in G",
            "| Threshold | Required | Record | Met |",
            "| Missions done | at least 10 | 12 | yes |",
            "## What approval grants",
            "## If you refuse",
            "app:/missions?operation_id=G",
        ] {
            assert!(brief.contains(wanted), "{wanted:?} missing from\n{brief}");
        }
        state
            .intake
            .decide_approval(
                "G",
                &request.id,
                &Ruling::approve("alice", now, now + 3600.0),
            )
            .unwrap();
        super::round(&state);
        let grant = state.intake.clearance_grant("G", "007").unwrap().unwrap();
        assert_eq!(
            grant.reason.as_deref(),
            Some("Raise 007 from desk to field in G"),
            "the grant keeps the heading, not the whole brief"
        );
    }

    #[test]
    fn a_record_that_meets_the_step_files_one_request_and_only_a_signature_raises() {
        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), SETTINGS, AGENTS);
        done(&state, 9);
        super::round(&state);
        assert!(pending(&state).is_empty(), "nine Missions are not enough");

        done(&state, 10);
        super::round(&state);
        super::round(&state);
        assert_eq!(pending(&state), ["007:field@G"], "one request, filed once");
        assert_eq!(clearance_in(&state, "G"), "desk", "nothing is automatic");

        let now = state.clock.now() as f64;
        let request = state.intake.pending_approvals("G", now).unwrap().remove(0);
        assert_eq!(request.mission.as_str(), "promotion-007");
        state
            .intake
            .decide_approval(
                "G",
                &request.id,
                &Ruling::approve("alice", now, now + 3600.0),
            )
            .unwrap();
        super::round(&state);
        let grant = state.intake.clearance_grant("G", "007").unwrap().unwrap();
        assert_eq!(
            (grant.clearance.as_str(), grant.signer.as_str()),
            ("field", "alice")
        );
        assert_eq!(clearance_in(&state, "G"), "field");
        assert_eq!(clearance_in(&state, "L"), "desk", "in that Operation only");

        // Revoking returns the configured clearance, and the spent approval raises nothing.
        state.intake.remove_clearance_grant("G", "007").unwrap();
        super::round(&state);
        assert_eq!(clearance_in(&state, "G"), "desk");
        assert!(state.intake.clearance_grant("G", "007").unwrap().is_none());
    }

    /// Earns 007 its `field` step in G, signed by alice, and returns the grant it got.
    fn promoted(state: &DaemonState) -> ClearanceGrant {
        done(state, 10);
        super::round(state);
        let now = state.clock.now() as f64;
        let request = state.intake.pending_approvals("G", now).unwrap().remove(0);
        state
            .intake
            .decide_approval(
                "G",
                &request.id,
                &Ruling::approve("alice", now, now + 3600.0),
            )
            .unwrap();
        super::round(state);
        state.intake.clearance_grant("G", "007").unwrap().unwrap()
    }

    #[test]
    fn a_quarantine_takes_a_raise_back_at_once_and_a_lower_grant_holds() {
        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), SETTINGS, AGENTS);
        promoted(&state);
        assert_eq!(clearance_in(&state, "G"), "field");
        medical::quarantine_agent(&state, "007", Some("G"), "looping", "operator");
        // Gone with the quarantine, before any round and whether or not it is released.
        assert!(state.intake.clearance_grant("G", "007").unwrap().is_none());
        assert!(state.intake.release_quarantine("007", Some("G")).unwrap());
        super::round(&state);
        assert_eq!(clearance_in(&state, "G"), "desk");

        // An operator's lower grant only lowers, and M files no promotion past it.
        let fresh = tempfile::tempdir().unwrap();
        let state = test_state(
            fresh.path(),
            SETTINGS,
            &AGENTS.replace("\"desk\"", "\"field\""),
        );
        let now = state.clock.now() as f64;
        state
            .intake
            .put_clearance_grant(&ClearanceGrant::lower("007", "L", "desk", "bob", now))
            .unwrap();
        assert_eq!(clearance_in(&state, "L"), "desk");
        assert_eq!(clearance_in(&state, "G"), "field");
        state
            .intake
            .put_clearance_grant(&ClearanceGrant::lower("007", "G", "00", "bob", now))
            .unwrap();
        assert_eq!(
            clearance_in(&state, "G"),
            "field",
            "a lower grant never raises"
        );
        done(&state, 30);
        super::round(&state);
        assert!(pending(&state).is_empty());
        state.intake.remove_clearance_grant("G", "007").unwrap();
        super::round(&state);
        assert_eq!(
            pending(&state),
            ["007:00@G"],
            "without it, the record earns 00"
        );
    }

    #[test]
    fn a_raise_belongs_to_its_occupant_and_needs_its_signed_approval() {
        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), SETTINGS, AGENTS);
        let grant = promoted(&state);
        assert_eq!(
            (grant.model.as_deref(), grant.base.as_deref()),
            (None, Some("desk"))
        );
        assert_eq!(clearance_in(&state, "G"), "field");

        // A new model in the slot does not inherit the raise, and starts its count afresh.
        let state = test_state(
            root.path(),
            SETTINGS,
            &format!("{AGENTS}model = \"next\"\n"),
        );
        assert_eq!(clearance_in(&state, "G"), "desk");
        super::round(&state);
        assert!(
            pending(&state).is_empty(),
            "the next model has done nothing yet"
        );

        // Another configured clearance takes it away too: the configured one applies.
        let state = test_state(root.path(), SETTINGS, AGENTS);
        assert_eq!(clearance_in(&state, "G"), "field");
        let state = test_state(
            root.path(),
            "clearance = \"00\"\n",
            &AGENTS.replace("\"desk\"", "\"field\""),
        );
        assert_eq!(
            clearance_in(&state, "G"),
            "field",
            "configured, not the raise"
        );

        // A raise its approval does not back counts for nothing.
        let forged = tempfile::tempdir().unwrap();
        let state = test_state(forged.path(), SETTINGS, AGENTS);
        let now = state.clock.now() as f64;
        state
            .intake
            .put_clearance_grant(
                &ClearanceGrant::raise("007", "G", "00", "green-ink-x", "alice", now)
                    .for_occupant(None, "desk"),
            )
            .unwrap();
        assert_eq!(clearance_in(&state, "G"), "desk");
    }

    #[test]
    fn a_quarantine_stored_between_the_check_and_the_raise_still_takes_it_back() {
        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), SETTINGS, AGENTS);
        done(&state, 10);
        super::round(&state);
        let now = state.clock.now() as f64;
        let request = state.intake.pending_approvals("G", now).unwrap().remove(0);
        state
            .intake
            .decide_approval(
                "G",
                &request.id,
                &Ruling::approve("alice", now, now + 3600.0),
            )
            .unwrap();
        // The round found 007 free; the quarantine lands before the raise is written.
        medical::quarantine_agent(&state, "007", Some("G"), "looping", "operator");
        let agent = state.roster.agent(Some("G"), "007").unwrap();
        super::raise(&state, &request, "field", "alice", &agent, None);
        assert!(state.intake.clearance_grant("G", "007").unwrap().is_none());
        assert!(state.intake.release_quarantine("007", Some("G")).unwrap());
        assert_eq!(clearance_in(&state, "G"), "desk");
    }

    #[test]
    fn a_raise_does_not_overwrite_a_lower_written_meanwhile_and_is_applied_once() {
        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), SETTINGS, AGENTS);
        done(&state, 10);
        super::round(&state);
        let now = state.clock.now() as f64;
        let request = state.intake.pending_approvals("G", now).unwrap().remove(0);
        state
            .intake
            .decide_approval(
                "G",
                &request.id,
                &Ruling::approve("alice", now, now + 3600.0),
            )
            .unwrap();
        // The round read no grant; an operator lowers 007 before the raise is written.
        let lower = ClearanceGrant::lower("007", "G", "desk", "bob", now);
        state.intake.put_clearance_grant(&lower).unwrap();
        let agent = state.roster.agent(Some("G"), "007").unwrap();
        super::raise(&state, &request, "field", "alice", &agent, None);
        assert_eq!(
            state.intake.clearance_grant("G", "007").unwrap(),
            Some(lower)
        );
        // Its approval is spent: removing the lower does not bring the raise back.
        state.intake.remove_clearance_grant("G", "007").unwrap();
        super::round(&state);
        assert!(state.intake.clearance_grant("G", "007").unwrap().is_none());
        assert_eq!(clearance_in(&state, "G"), "desk");
    }

    /// Run `m-{mission}.3` of 007 in G, ended done and then judged by `verdict`.
    fn judged_run(state: &DaemonState, mission: u32, verdict: OutcomeVerdict) {
        let run = format!("m-{mission}.3");
        let opened = state
            .intake
            .open_run(
                NewRun::builder(&run, format!("m-{mission}"), "station-a")
                    .operation("G")
                    .number(3, None)
                    .build(),
                Duration::from_secs(60),
            )
            .unwrap();
        state
            .intake
            .update_run(
                &opened.id,
                "station-a",
                opened.fence,
                RunUpdate::default()
                    .launch(
                        RunLaunch::new("mock-agent", "pipe", "/w").agent(Some("007".to_owned())),
                    )
                    .status(RunStatus::Ended)
                    .result(RunResult::new("done")),
            )
            .unwrap();
        let now = state.clock.now() as f64;
        state
            .intake
            .record_verdict(
                "G",
                &format!("m-{mission}"),
                &MissionVerdict::new(verdict, "alice", now, None),
            )
            .unwrap();
    }

    #[test]
    fn a_disputed_done_is_not_credited_until_a_person_confirms_it() {
        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), SETTINGS, AGENTS);
        // Ten Missions done, one of them disputed: nine are credited, one short of the step.
        done(&state, 10);
        judged_run(&state, 0, OutcomeVerdict::Disputed);
        super::round(&state);
        assert!(
            pending(&state).is_empty(),
            "a disputed done does not count towards a promotion"
        );

        // The stored record is as it was written; only the pass corrects it.
        let record = state.intake.agent_records().unwrap().remove(0);
        let stored = record.in_operation("G").tally_of_model(None);
        assert_eq!((stored.done, stored.failed), (10, 0));
        let runs = state.intake.runs().unwrap();
        let corrected = super::credited(stored, &runs, "G", "007", None, 0.0);
        assert_eq!((corrected.done, corrected.failed), (9, 1));

        // A person changes their mind: the credit is back on the next round.
        let now = state.clock.now() as f64;
        state
            .intake
            .record_verdict(
                "G",
                "m-0",
                &MissionVerdict::new(OutcomeVerdict::Confirmed, "alice", now, None),
            )
            .unwrap();
        super::round(&state);
        assert_eq!(pending(&state), ["007:field@G"]);
    }

    #[test]
    fn a_disputed_done_raises_the_failure_rate_a_step_reads() {
        let root = tempfile::tempdir().unwrap();
        let state = test_state(root.path(), SETTINGS, AGENTS);
        done(&state, 4);
        let record = state.intake.agent_records().unwrap().remove(0);
        let stored = record.in_operation("G").tally_of_model(None);
        assert_eq!(stored.failure_rate(), Some(0.0));
        judged_run(&state, 0, OutcomeVerdict::FailedVerification);
        judged_run(&state, 1, OutcomeVerdict::Disputed);
        let runs = state.intake.runs().unwrap();
        let corrected = super::credited(stored, &runs, "G", "007", None, 0.0);
        assert_eq!(corrected.failure_rate(), Some(0.5));
        // Another model's, another Agent's and another Operation's Runs are not its own.
        let stored = record.in_operation("G").tally_of_model(None);
        for (operation, agent, model) in [
            ("L", "007", None),
            ("G", "006", None),
            ("G", "007", Some("opus")),
        ] {
            let same = super::credited(stored.clone(), &runs, operation, agent, model, 0.0);
            assert_eq!(same.done, 4, "{operation} {agent} {model:?}");
        }
    }
}
