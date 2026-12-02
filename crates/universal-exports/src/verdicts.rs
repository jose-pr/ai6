//! A person's verdict on a Mission's outcome: the latest run that ended done or held is marked
//! confirmed, disputed or failed verification, under `mission.verify`.
//!
//! The scorecard reads it from the Run record; a Station settles a held Mission by it. A
//! verdict is audited with its word and never its note, and goes on the Operation's timeline.
//!
//! A Mission whose Run ended done is `verifying`, and nothing but a decision settles it: the
//! same action asks the Station to probe what it was to deliver (`probe`) and decides it (`verify`:
//! done, redispatch as the next run, or failed), each with its reason.

use ai6::directorates::registry::backend::RegistryBackend;
use ai6::directorates::registry::decisions::{self, VerifyingDecision};
use ai6::{AuditRecord, MissionVerdict, OutcomeVerdict, RunError, RunRecord, TimelineEvent};
use ai6_diptel::OperationId;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::refused::{self, Refused};
use crate::{
    ApiError, Gateway, authorize_operation_action, bearer, ensure_operation_registered,
    named_mission, resolve_user, unix_timestamp,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VerdictRequest {
    /// `confirmed`, `disputed` or `failed-verification`.
    verdict: String,
    /// Why, for the record.
    note: Option<String>,
}

/// A verdict as recorded, with the run it is on.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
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

/// As [`refused_by`], except that a Registry that cannot be read or written is unavailable, with
/// the reason, not a bare 500.
fn refused_unavailable(error: RunError) -> Refused {
    match error {
        RunError::Io(error) if error.kind() != std::io::ErrorKind::InvalidInput => {
            eprintln!("ai6: the Registry could not take the request: {error}");
            refused::refused(
                StatusCode::SERVICE_UNAVAILABLE,
                format!("the Registry could not take the request: {error}"),
            )
        }
        other => refused_by(other),
    }
}

fn refused_by(error: RunError) -> Refused {
    match error {
        RunError::NotFound => ApiError::not_found().into(),
        RunError::Unsettled(_) => refused::refused(StatusCode::CONFLICT, error.to_string()),
        RunError::Io(error) if error.kind() == std::io::ErrorKind::InvalidInput => {
            refused::refused(StatusCode::BAD_REQUEST, error.to_string())
        }
        _ => ApiError::internal().into(),
    }
}

/// Files the brief of a Mission whose closed Run just took a verdict when its claim is still
/// held by a Station that does not answer, so a dark Station does not strand it. A Station that
/// answers settles its own claim.
fn settle_dark_claim(
    registry: &dyn RegistryBackend,
    operation: &str,
    key: &str,
    verdict: &MissionVerdict,
    record: &RunRecord,
) -> std::io::Result<()> {
    let Some(filed) = registry.filed_brief(key)? else {
        return Ok(());
    };
    if filed.state != "claimed" || filed.brief.operation.as_deref() != Some(operation) {
        return Ok(());
    }
    let Some(lease) = registry.lease(key)? else {
        return Ok(());
    };
    if crate::orders::station_answers(registry, &lease)? {
        return Ok(());
    }
    let done = verdict.verdict == OutcomeVerdict::Confirmed;
    let ended = ai6::Ended {
        mission_id: Some(key.to_owned()),
        verdict: Some(verdict.clone()),
        station: Some(lease.station().to_owned()),
        run_id: Some(record.provider_id.clone()),
        ..ai6::Ended::default()
    };
    let outcome = if done {
        ai6::MissionOutcome::Done(ended)
    } else {
        ai6::MissionOutcome::Failed(ended)
    };
    crate::orders::finish_claimed(registry, &lease, done, &outcome)?;
    Ok(())
}

/// `POST /v1/user/operations/{operation_id}/missions/{mission_id}/verdict` with
/// `{"verdict", "note"?}`: `mission.verify`. A later verdict replaces it. A refusal is
/// `{"error": TEXT}`: 409 when the latest run has not ended done or held.
pub(crate) async fn give(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, mission_id)): Path<(String, String)>,
    Json(request): Json<VerdictRequest>,
) -> Result<Json<GivenVerdict>, Refused> {
    let word = OutcomeVerdict::from_name(&request.verdict)
        .filter(|word| *word != OutcomeVerdict::Redispatch)
        .ok_or_else(|| {
            refused::refused(
                StatusCode::BAD_REQUEST,
                "a verdict is confirmed, disputed or failed-verification".to_owned(),
            )
        })?;
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(&gateway, person.clone(), &operation, "mission.verify").await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    ensure_operation_registered(&registry, &operation).await?;
    let uid = named_mission(&gateway, &mission_id).await?.mission_id;
    let at = unix_timestamp()?;
    let verdict = MissionVerdict::new(word, person.id.clone(), at, request.note);
    let audit = AuditRecord {
        id: Uuid::new_v4().to_string(),
        actor: crate::actor_of(&person),
        action: "mission.verdict".to_owned(),
        operation: operation.to_string(),
        resource: Some(format!("mission:{uid}")),
        target: format!("{uid} {}", word.as_str()),
        at,
    };
    let (key, recorded) = (operation.to_string(), verdict.clone());
    let store = registry.clone();
    let record = tokio::task::spawn_blocking(move || {
        // Audited first: a verdict that cannot be audited is not given.
        check_settled(&store.latest_run(&uid)?, &key)?;
        store.record_audit(&audit)?;
        let record = store.record_verdict(&key, &uid, &recorded)?;
        if record.status.is_closed()
            && let Err(error) = settle_dark_claim(store.as_ref(), &key, &uid, &recorded, &record)
        {
            eprintln!("ai6: Mission {uid:?}: its claim was not settled with the verdict: {error}");
        }
        Ok::<_, RunError>(record)
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(refused_by)?;
    let event = TimelineEvent::new("verdict", word.as_str(), operation.to_string(), at)
        .mission(record.mission_id.clone())
        .run(record.id.clone())
        .actor(person.id);
    // A timeline entry that fails is left out; the audit record and the verdict stand.
    let _ = tokio::task::spawn_blocking(move || registry.record_event(&event)).await;
    Ok(Json(GivenVerdict {
        operation_id: operation.to_string(),
        mission_id: record.mission_id,
        number: record.number,
        run_id: record.id,
        verdict,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VerifyRequest {
    /// `done`, `redispatch` or `failed`.
    decision: String,
    /// Why, for the record and for the next run when it is redispatched.
    reason: String,
    /// For a redispatch, what the next run is told beyond its brief and the reason.
    amendment: Option<String>,
}

/// A decision on a verifying Mission as recorded, with the run it is on.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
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

/// `POST /v1/user/operations/{operation_id}/missions/{mission_id}/verify` with
/// `{"decision", "reason", "amendment"?}`: `mission.verify`. It decides a Mission whose latest
/// run is verifying; its Station then settles it done or failed, or queues the next run.
/// 409 when the latest run is not verifying.
pub(crate) async fn verify(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, mission_id)): Path<(String, String)>,
    Json(request): Json<VerifyRequest>,
) -> Result<Json<GivenDecision>, Refused> {
    let Some(word) = VerifyingDecision::verdict_named(&request.decision) else {
        return Err(refused::refused(
            StatusCode::BAD_REQUEST,
            "a decision is done, redispatch or failed".to_owned(),
        ));
    };
    if request.reason.trim().is_empty()
        || (request.amendment.is_some() && word != OutcomeVerdict::Redispatch)
    {
        return Err(refused::refused(
            StatusCode::BAD_REQUEST,
            "a decision needs its reason, and only a redispatch takes an amendment".to_owned(),
        ));
    }
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(&gateway, person.clone(), &operation, "mission.verify").await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    ensure_operation_registered(&registry, &operation).await?;
    let uid = named_mission(&gateway, &mission_id).await?.mission_id;
    let at = unix_timestamp()?;
    let verdict = MissionVerdict::new(word, person.id.clone(), at, Some(request.reason.clone()))
        .with_amendment(request.amendment.clone());
    let key = operation.to_string();
    let (reason, amendment, by) = (request.reason, request.amendment, person.id);
    let record = tokio::task::spawn_blocking(move || {
        decisions::decide(
            registry.as_ref(),
            &VerifyingDecision::new(&key, &uid, word, &reason, &by, at)
                .with_amendment(amendment.as_deref()),
        )
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(refused_by)?;
    Ok(Json(GivenDecision {
        operation_id: operation.to_string(),
        mission_id: record.mission_id,
        number: record.number,
        run_id: record.id,
        decision: request.decision,
        verdict,
    }))
}

/// A request for probes as recorded.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProbeRequested {
    /// The Operation.
    pub operation_id: String,
    /// The Mission's UID.
    pub mission_id: String,
    /// The run whose deliverables will be probed.
    pub number: u32,
    /// AI6's Run ID of that run.
    pub run_id: String,
    /// When it was asked for, as Unix seconds.
    pub requested_at: f64,
}

/// `POST /v1/user/operations/{operation_id}/missions/{mission_id}/probe`: `mission.verify`. Asks
/// the Station holding a verifying Mission to read back what it was to deliver; the findings
/// appear as the latest run's `evidence` in the Mission's detail, and `probe_requested`
/// clears when they have. 409 when the latest run is not verifying.
pub(crate) async fn probe(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, mission_id)): Path<(String, String)>,
) -> Result<Json<ProbeRequested>, Refused> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(&gateway, person.clone(), &operation, "mission.verify").await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    ensure_operation_registered(&registry, &operation).await?;
    let uid = named_mission(&gateway, &mission_id).await?.mission_id;
    let at = unix_timestamp()?;
    let audit = AuditRecord {
        id: Uuid::new_v4().to_string(),
        actor: crate::actor_of(&person),
        action: "mission.probe".to_owned(),
        operation: operation.to_string(),
        resource: Some(format!("mission:{uid}")),
        target: uid.clone(),
        at,
    };
    let key = operation.to_string();
    let record = tokio::task::spawn_blocking(move || {
        decisions::check_verifying(&registry.latest_run(&uid)?, &key)?;
        registry.record_audit(&audit)?;
        registry.request_probe(&key, &uid, at)
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(refused_unavailable)?;
    Ok(Json(ProbeRequested {
        operation_id: operation.to_string(),
        mission_id: record.mission_id,
        number: record.number,
        run_id: record.id,
        requested_at: at,
    }))
}

/// Why `latest`, the latest run at a Mission, cannot take a verdict in `operation`.
fn check_settled(latest: &Option<RunRecord>, operation: &str) -> Result<(), RunError> {
    match latest {
        Some(record) if record.operation.as_deref() == Some(operation) => record.takes_verdict(),
        _ => Err(RunError::NotFound),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ai6::directorates::m::scorecard::{self, Judgment, ScorecardPolicy};
    use ai6::directorates::registry::backend::*;
    use ai6::{NewRun, RunLaunch, RunResult, RunUpdate};

    use crate::controls::tests::{Served, served_with};

    const ROLES: &str = r#"
        [role.viewer]
        actions = ["mission.read", "mission.control", "mission.create", "approval.decide"]

        [role.checker]
        actions = ["mission.read", "mission.verify", "audit.read"]

        [[rule]]
        subject = "person:viewer-007"
        scope = "operation:G"
        role = "viewer"

        [[rule]]
        subject = "person:operator-007"
        scope = "operation:G"
        role = "checker"
    "#;

    fn ended(served: &Served, mission: &str, state: &str) {
        let opened = served
            .registry
            .open_run(
                NewRun::new(format!("{mission}-1"), mission, "worker")
                    .with_operation("G")
                    .with_launch(
                        RunLaunch::new("claude", "pipe", "/w").with_agent(Some("007".to_owned())),
                    ),
                Duration::from_secs(60),
            )
            .unwrap();
        served
            .registry
            .update_run(
                &opened.id,
                "worker",
                opened.fence,
                RunUpdate::default().result(RunResult::new(state)),
            )
            .unwrap();
    }

    async fn verdict(
        served: &Served,
        token: &str,
        mission: &str,
        body: serde_json::Value,
    ) -> reqwest::Response {
        reqwest::Client::new()
            .post(format!(
                "{}/v1/user/operations/G/missions/{mission}/verdict",
                served.base
            ))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_verdict_changes_the_scorecard_and_is_audited() {
        let served = served_with(ROLES).await;
        ended(&served, "m-done", "done");
        let card = |served: &Served| {
            scorecard::from_registry(
                &served.registry,
                "G",
                &ScorecardPolicy::default(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs_f64()
                    + 1.0,
            )
            .unwrap()
        };
        assert_eq!(card(&served).agents[0].standing.failure_rate, Some(0.0));

        let given = verdict(
            &served,
            &served.operator,
            "m-done",
            serde_json::json!({
                "verdict": "failed-verification",
                "note": "the tag was never pushed",
            }),
        )
        .await;
        assert_eq!(given.status(), 200);
        let given: serde_json::Value = given.json().await.unwrap();
        assert_eq!(given["mission_id"], "m-done");
        assert_eq!(given["number"], 1);
        assert_eq!(given["verdict"], "failed-verification");
        assert_eq!(given["by"], "operator-007", "the signer is the caller");

        let standing = card(&served).agents[0].standing.clone();
        assert_eq!(standing.count(Judgment::Disputed), 1);
        assert_eq!(standing.failure_rate, Some(1.0));

        let audit = served.registry.audit_records().unwrap();
        let record = audit
            .iter()
            .find(|record| record.action == "mission.verdict")
            .unwrap();
        assert_eq!(record.actor, "operator-007");
        assert_eq!(record.target, "m-done failed-verification");
        assert!(
            !record.target.contains("tag"),
            "the note stays out of the audit"
        );
        let timeline = served.registry.timeline_events("G").unwrap();
        assert!(
            timeline
                .iter()
                .any(|event| event.kind == "verdict" && event.action == "failed-verification"),
            "{timeline:?}"
        );

        // A person changes their mind, and the Agent gets its credit back.
        let confirmed = verdict(
            &served,
            &served.operator,
            "m-done",
            serde_json::json!({ "verdict": "confirmed" }),
        )
        .await;
        assert_eq!(confirmed.status(), 200);
        assert_eq!(card(&served).agents[0].standing.failure_rate, Some(0.0));
    }

    #[tokio::test]
    async fn only_mission_verify_gives_a_verdict_and_only_on_an_outcome() {
        let served = served_with(ROLES).await;
        ended(&served, "m-done", "done");
        ended(&served, "m-working", "working");
        let body = serde_json::json!({ "verdict": "disputed" });

        let denied = verdict(&served, &served.viewer, "m-done", body.clone()).await;
        assert_eq!(denied.status(), 403);
        assert_eq!(
            served.registry.run("m-done-1").unwrap().unwrap().verdict,
            None
        );

        let working = verdict(&served, &served.operator, "m-working", body.clone()).await;
        assert_eq!(working.status(), 409);
        let refused: serde_json::Value = working.json().await.unwrap();
        assert!(
            refused["error"].as_str().unwrap().contains("working"),
            "{refused}"
        );

        let unknown = verdict(&served, &served.operator, "m-none", body.clone()).await;
        assert_eq!(unknown.status(), 404);

        let word = verdict(
            &served,
            &served.operator,
            "m-done",
            serde_json::json!({ "verdict": "wrong" }),
        )
        .await;
        assert_eq!(word.status(), 400);
        let unknown_field = verdict(
            &served,
            &served.operator,
            "m-done",
            serde_json::json!({ "verdict": "disputed", "reason": "x" }),
        )
        .await;
        assert_eq!(unknown_field.status(), 422);
        let blank = verdict(
            &served,
            &served.operator,
            "m-done",
            serde_json::json!({ "verdict": "disputed", "note": "  " }),
        )
        .await;
        assert_eq!(blank.status(), 400);
    }

    async fn act(
        served: &Served,
        token: &str,
        mission: &str,
        action: &str,
        body: Option<serde_json::Value>,
    ) -> reqwest::Response {
        let request = reqwest::Client::new()
            .post(format!(
                "{}/v1/user/operations/G/missions/{mission}/{action}",
                served.base
            ))
            .bearer_auth(token);
        match body {
            Some(body) => request.json(&body).send().await.unwrap(),
            None => request.send().await.unwrap(),
        }
    }

    #[tokio::test]
    async fn a_decision_on_a_verifying_mission_is_audited_and_recorded_with_its_reason() {
        let served = served_with(ROLES).await;
        ended(&served, "m-verifying", "verifying");
        ended(&served, "m-done", "done");

        let denied = act(
            &served,
            &served.viewer,
            "m-verifying",
            "verify",
            Some(serde_json::json!({ "decision": "done", "reason": "ok" })),
        )
        .await;
        assert_eq!(denied.status(), 403);

        // Only a run being verified is decided here.
        let not_verifying = act(
            &served,
            &served.operator,
            "m-done",
            "verify",
            Some(serde_json::json!({ "decision": "done", "reason": "ok" })),
        )
        .await;
        assert_eq!(not_verifying.status(), 409);

        for (body, status) in [
            (
                serde_json::json!({ "decision": "maybe", "reason": "x" }),
                400,
            ),
            (
                serde_json::json!({ "decision": "done", "reason": "  " }),
                400,
            ),
            (
                serde_json::json!({ "decision": "failed", "reason": "x", "amendment": "y" }),
                400,
            ),
            (serde_json::json!({ "decision": "done" }), 422),
        ] {
            let refused = act(
                &served,
                &served.operator,
                "m-verifying",
                "verify",
                Some(body),
            )
            .await;
            assert_eq!(refused.status(), status);
        }
        assert_eq!(
            served
                .registry
                .run("m-verifying-1")
                .unwrap()
                .unwrap()
                .verdict,
            None,
            "a refused decision leaves nothing"
        );

        let given = act(
            &served,
            &served.operator,
            "m-verifying",
            "verify",
            Some(serde_json::json!({
                "decision": "redispatch",
                "reason": "no branch on the remote",
                "amendment": "Push the branch.",
            })),
        )
        .await;
        assert_eq!(given.status(), 200);
        let given: serde_json::Value = given.json().await.unwrap();
        assert_eq!(given["decision"], "redispatch");
        assert_eq!(given["verdict"], "redispatch");
        assert_eq!(given["note"], "no branch on the remote");
        assert_eq!(given["amendment"], "Push the branch.");
        assert_eq!(given["by"], "operator-007");

        let verdict = served
            .registry
            .run("m-verifying-1")
            .unwrap()
            .unwrap()
            .verdict
            .unwrap();
        assert_eq!(verdict.verdict, ai6::OutcomeVerdict::Redispatch);
        assert_eq!(verdict.amendment.as_deref(), Some("Push the branch."));
        let audit = served.registry.audit_records().unwrap();
        let record = audit
            .iter()
            .find(|record| record.action == "mission.verify")
            .unwrap();
        assert_eq!(record.target, "m-verifying redispatch");
        assert!(
            !record.target.contains("branch"),
            "the reason stays out of the audit"
        );
        let timeline = served.registry.timeline_events("G").unwrap();
        assert!(
            timeline
                .iter()
                .any(|event| event.kind == "verify" && event.action == "redispatch"),
            "{timeline:?}"
        );

        // The verdict route does not redispatch: that needs the reason and the next run.
        let word = verdict_route_redispatch(&served).await;
        assert_eq!(word, 400);
    }

    async fn verdict_route_redispatch(served: &Served) -> u16 {
        verdict(
            served,
            &served.operator,
            "m-verifying",
            serde_json::json!({ "verdict": "redispatch" }),
        )
        .await
        .status()
        .as_u16()
    }

    #[tokio::test]
    async fn an_operation_on_a_remote_theater_is_accepted_and_one_no_station_can_run_is_not() {
        let roles = r#"
            [role.checker]
            actions = ["mission.read", "mission.verify"]

            [[rule]]
            subject = "person:operator-007"
            scope = "operation:R"
            role = "checker"

            [[rule]]
            subject = "person:operator-007"
            scope = "operation:N"
            role = "checker"
        "#;
        let served = served_with(roles).await;
        // Station `station-b` has no checkout of R: it runs it on a Theater it reaches. N is
        // listed by no Station at all.
        served
            .registry
            .check_in(
                "station-b",
                std::collections::BTreeMap::from([
                    ("operations".to_owned(), serde_json::json!([])),
                    ("runnable_operations".to_owned(), serde_json::json!(["R"])),
                ]),
            )
            .unwrap();
        for operation in ["R", "N"] {
            let opened = served
                .registry
                .open_run(
                    NewRun::new(
                        format!("{operation}-1"),
                        format!("{operation}-mission"),
                        "w",
                    )
                    .with_operation(operation),
                    Duration::from_secs(60),
                )
                .unwrap();
            served
                .registry
                .update_run(
                    &opened.id,
                    "w",
                    opened.fence,
                    RunUpdate::default().result(RunResult::new("verifying")),
                )
                .unwrap();
        }
        let probe = |operation: &'static str| {
            let served = &served;
            async move {
                reqwest::Client::new()
                    .post(format!(
                        "{}/v1/user/operations/{operation}/missions/{operation}-mission/probe",
                        served.base
                    ))
                    .bearer_auth(&served.operator)
                    .send()
                    .await
                    .unwrap()
                    .status()
                    .as_u16()
            }
        };
        assert_eq!(probe("R").await, 200);
        assert_eq!(probe("N").await, 404);
    }

    #[tokio::test]
    async fn a_verdict_on_a_run_whose_station_is_dark_settles_its_claimed_brief() {
        let served = served_with(ROLES).await;
        let brief: ai6::Brief = serde_json::from_value(serde_json::json!({
            "title": "Crash on save", "body": "words", "id": "org/repo#9",
            "source": "source:github", "operation": "G",
        }))
        .unwrap();
        served.registry.submit_brief(&brief).unwrap();
        let key = brief.key();
        served
            .registry
            .claim_with_lease(
                Some(&key),
                "gone-station",
                Duration::from_secs(60),
                Default::default(),
            )
            .unwrap()
            .unwrap();
        let opened = served
            .registry
            .open_run(
                NewRun::new(format!("{key}-1"), key.as_str(), "gone-station").with_operation("G"),
                Duration::from_secs(60),
            )
            .unwrap();
        served
            .registry
            .update_run(
                &opened.id,
                "gone-station",
                opened.fence,
                RunUpdate::default()
                    .result(RunResult::new("done"))
                    .status(ai6::RunStatus::Ended),
            )
            .unwrap();
        let given = act(
            &served,
            &served.operator,
            &key,
            "verdict",
            Some(serde_json::json!({"verdict": "confirmed"})),
        )
        .await;
        assert_eq!(given.status(), 200, "{:?}", given.text().await);
        let filed = served.registry.filed_brief(&key).unwrap().unwrap();
        assert_eq!(filed.state, "done", "the dark Station's claim is settled");
    }

    #[tokio::test]
    async fn a_probe_the_registry_cannot_record_is_unavailable_not_a_500() {
        let served = served_with(ROLES).await;
        ended(&served, "m-verifying", "verifying");
        std::fs::write(
            served.directory.path().join("runs").join("broken.json"),
            "{",
        )
        .unwrap();
        let asked = act(&served, &served.operator, "m-verifying", "probe", None).await;
        assert_eq!(asked.status(), 503);
        let body: serde_json::Value = asked.json().await.unwrap();
        assert!(
            body["error"].as_str().unwrap().contains("Registry"),
            "{body}"
        );
    }

    #[tokio::test]
    async fn a_probe_is_asked_for_by_a_person_with_mission_verify_on_a_verifying_run() {
        let served = served_with(ROLES).await;
        ended(&served, "m-verifying", "verifying");
        ended(&served, "m-done", "done");

        let denied = act(&served, &served.viewer, "m-verifying", "probe", None).await;
        assert_eq!(denied.status(), 403);
        let settled = act(&served, &served.operator, "m-done", "probe", None).await;
        assert_eq!(settled.status(), 409);
        assert_eq!(
            served
                .registry
                .run("m-verifying-1")
                .unwrap()
                .unwrap()
                .probe_requested,
            None
        );

        let asked = act(&served, &served.operator, "m-verifying", "probe", None).await;
        assert_eq!(asked.status(), 200);
        let on_board = served.registry.run("record-g").unwrap().unwrap();
        served
            .registry
            .update_run(
                "record-g",
                "worker",
                on_board.fence,
                RunUpdate::default().result(RunResult::new("verifying")),
            )
            .unwrap();
        let board = act(&served, &served.operator, "mission-g", "probe", None).await;
        assert_eq!(board.status(), 200);
        let asked: serde_json::Value = asked.json().await.unwrap();
        assert_eq!(asked["number"], 1);
        let requested = served
            .registry
            .run("m-verifying-1")
            .unwrap()
            .unwrap()
            .probe_requested;
        assert_eq!(requested, asked["requested_at"].as_f64());
        assert!(
            served
                .registry
                .audit_records()
                .unwrap()
                .iter()
                .any(|record| record.action == "mission.probe" && record.target == "m-verifying")
        );

        // The Station's findings appear in the detail of a Mission on the board.
        let opened = served.registry.run("record-g").unwrap().unwrap();
        served
            .registry
            .update_run(
                "record-g",
                "worker",
                opened.fence,
                RunUpdate::default()
                    .deliverables(vec![
                        ai6::directorates::m::deliverables::Deliverable::parse(
                            "branch:never-pushed",
                        )
                        .unwrap(),
                    ])
                    .evidence(vec![ai6::Evidence::new(
                        ai6::directorates::m::deliverables::Deliverable::parse(
                            "branch:never-pushed",
                        )
                        .unwrap(),
                        ai6::ProbeResult::Missing,
                        "branch never-pushed is not on the remote",
                        2.0,
                    )])
                    .probed(),
            )
            .unwrap();
        let detail: serde_json::Value = reqwest::Client::new()
            .get(format!(
                "{}/v1/operations/G/missions/mission-g",
                served.base
            ))
            .bearer_auth(&served.operator)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let attempt = &detail["history"][0];
        assert_eq!(
            attempt["deliverables"][0], "branch:never-pushed",
            "{detail}"
        );
        assert_eq!(attempt["evidence"][0]["result"], "missing");
        assert!(
            attempt["evidence"][0]["detail"]
                .as_str()
                .unwrap()
                .contains("never-pushed")
        );
        assert!(attempt.get("probe_requested").is_none(), "answered");
    }

    #[tokio::test]
    async fn the_board_shows_a_verdict_and_the_detail_the_final_report() {
        let served = served_with(ROLES).await;
        let opened = served.registry.run("record-g").unwrap().unwrap();
        served
            .registry
            .update_run(
                "record-g",
                "worker",
                opened.fence,
                RunUpdate::default().result(RunResult::new("done")),
            )
            .unwrap();
        served
            .registry
            .file_final_report(&ai6::FinalReport::new(
                "record-g",
                "mission-g",
                "All merged.",
                1.0,
                ai6::Limit::UNBOUNDED,
            ))
            .unwrap();
        verdict(
            &served,
            &served.operator,
            "mission-g",
            serde_json::json!({ "verdict": "disputed", "note": "not on main" }),
        )
        .await;

        let client = reqwest::Client::new();
        let detail: serde_json::Value = client
            .get(format!(
                "{}/v1/operations/G/missions/mission-g",
                served.base
            ))
            .bearer_auth(&served.operator)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let attempt = &detail["history"][0];
        assert_eq!(attempt["verdict"]["verdict"], "disputed", "{detail}");
        assert_eq!(attempt["verdict"]["note"], "not on main");
        assert_eq!(attempt["final_report"], "All merged.");

        let board: serde_json::Value = client
            .get(format!("{}/v1/missions", served.base))
            .bearer_auth(&served.operator)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let listed = board
            .as_array()
            .unwrap()
            .iter()
            .find(|mission| mission["mission_id"] == "mission-g")
            .map(|mission| &mission["history"][0])
            .unwrap();
        assert_eq!(listed["verdict"]["verdict"], "disputed", "{board}");
        assert!(
            listed.get("final_report").is_none(),
            "only the detail has it"
        );
    }
}
