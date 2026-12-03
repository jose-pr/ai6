//! Green ink through Universal Exports: the requests waiting for a person, the decision on
//! each, and class authorisations (standing approvals of a kind of step).
//!
//! Decisions are written to the shared Registry; the Station holding the Mission reads them
//! and tells the Agent. The signer is always the authenticated person, never request text.
//! Deciding needs `approval.decide` on the Operation; class authorisations need
//! `approval.class`, and approving a promotion (kind `clearance`) also `agent.configure`.
//! Neither is implied by `mission.create` or `mission.control`. Each change
//! is audited with the step it concerns, never the Agent's reason.

use ai6::TimelineDetailKey;
use std::sync::Arc;
use std::time::Duration;

use ai6::directorates::registry::backend::*;
use ai6::{
    Amendment, Approval, ApprovalAnswers, ApprovalRequest, ApprovalStatus, AuditRecord,
    CLEARANCE_KIND, ClassAuthorization, DEFAULT_APPROVAL_TTL, Decision, Rearming, Revocation,
    Ruling, ThreadKind, TimelineEvent,
};
use ai6_diptel::OperationId;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    ApiError, Gateway, GatewayError, authorize_operation_action, bearer,
    ensure_operation_registered, resolve_user, unix_timestamp,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ApproveRequest {
    /// Seconds the approval lasts; one hour when omitted.
    expires_in_secs: Option<u64>,
    /// What to tell the Agent.
    note: Option<String>,
    /// Which offered option to approve, when the request offers options.
    option: Option<String>,
    /// Typed answers for the request's form, if any.
    answers: Option<ApprovalAnswers>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AnswerRequest {
    /// Typed answers matching the request's form schema.
    answers: ApprovalAnswers,
    /// Seconds an approved step lasts when answering a green ink request with a form.
    expires_in_secs: Option<u64>,
    /// What to tell the Agent, when deciding a green ink request.
    note: Option<String>,
    /// Which offered option to approve, when the request also offers options.
    option: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RejectRequest {
    /// Why, for the Agent.
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RevokeRequest {
    /// Why, for the record.
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReworkRequest {
    /// What the Agent is to change before it asks again.
    note: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SayRequest {
    /// What to say to the Agent about the request.
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RearmRequest {
    /// Seconds it waits for a decision again; as long as it first waited when omitted.
    expires_in_secs: Option<u64>,
    /// Why, for the record.
    note: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExpiredQuery {
    /// The earliest expiry to list, as Unix seconds; `[text] green_ink_expired_window` ago when
    /// omitted.
    since: Option<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClassRequest {
    kinds: Vec<String>,
    target_pattern: String,
    #[serde(default)]
    agents: Vec<String>,
    #[serde(default)]
    roles: Vec<String>,
    /// For kind `proposal`: roles a proposed Mission may ask for besides its parent's own.
    #[serde(default)]
    proposed_roles: Vec<String>,
    clearance_min: Option<String>,
    max_uses: Option<u32>,
    expires_in_secs: u64,
}

fn registry_error(error: std::io::Error) -> ApiError {
    match error.kind() {
        std::io::ErrorKind::NotFound => ApiError::not_found(),
        std::io::ErrorKind::AlreadyExists => ApiError::from(GatewayError::Conflict),
        std::io::ErrorKind::InvalidInput => ApiError::invalid(error.to_string()),
        _ => ApiError::internal(),
    }
}

fn valid_id(id: &str) -> Result<(), ApiError> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    {
        return Err(ApiError::bad_request());
    }
    Ok(())
}

pub(crate) fn grant(seconds: u64, most: ai6::TimeLimit) -> Result<f64, ApiError> {
    if seconds == 0 || !most.allows(Duration::from_secs(seconds)) {
        return Err(ApiError::bad_request());
    }
    Ok(seconds as f64)
}

fn note(text: Option<String>, chars: ai6::Limit) -> Result<Option<String>, ApiError> {
    let Some(text) = text.map(|text| text.trim().to_owned()) else {
        return Ok(None);
    };
    if text.is_empty()
        || !chars.allows(text.chars().count())
        || text
            .chars()
            .any(|character| character.is_control() && character != '\n')
    {
        return Err(ApiError::invalid(format!(
            "the note must be 1 to {chars} characters, with no control characters other than newlines"
        )));
    }
    Ok(Some(text))
}

/// Resolves the caller, checks `action` on the Operation and that the Operation exists.
async fn authorized(
    gateway: &Gateway,
    headers: &HeaderMap,
    operation_id: String,
    action: &'static str,
) -> Result<(ai6::Person, OperationId, Arc<dyn RegistryBackend>), ApiError> {
    let person = resolve_user(gateway, bearer(headers)?).await?;
    let operation = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(gateway, person.clone(), &operation, action).await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    ensure_operation_registered(&registry, &operation).await?;
    Ok((person, operation, registry))
}

/// An audit target naming a request and its step: `ID KIND TARGET`.
pub(crate) fn step_target(request: &ApprovalRequest) -> String {
    format!(
        "{} {} {}",
        request.id, request.scope.kind, request.scope.target
    )
}

/// An audit target naming a class authorisation and what it covers: `ID KINDS PATTERN`.
fn class_target(record: &ClassAuthorization) -> String {
    format!(
        "{} {} {}",
        record.id,
        record.kinds.join(","),
        record.target_pattern
    )
}

async fn audit(
    registry: Arc<dyn RegistryBackend>,
    actor: String,
    action: &'static str,
    operation: &OperationId,
    target: String,
    at: f64,
) -> Result<(), ApiError> {
    let record = AuditRecord {
        id: Uuid::new_v4().to_string(),
        actor,
        action: action.to_owned(),
        operation: operation.to_string(),
        resource: None,
        target,
        at,
    };
    tokio::task::spawn_blocking(move || registry.record_audit(&record))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    Ok(())
}

/// `GET /v1/user/operations/{operation_id}/green-ink`: the requests waiting for a decision,
/// oldest first.
pub(crate) async fn pending(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(operation_id): Path<String>,
) -> Result<Json<Vec<ApprovalRequest>>, ApiError> {
    let (_, operation, registry) =
        authorized(&gateway, &headers, operation_id, "approval.decide").await?;
    let now = unix_timestamp()?;
    let operation = operation.to_string();
    let requests = tokio::task::spawn_blocking(move || registry.pending_approvals(&operation, now))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(registry_error)?;
    Ok(Json(requests))
}

/// `GET /v1/user/operations/{operation_id}/green-ink/questions`: pending `ask_person` questions,
/// oldest first, readable by anyone with `mission.read` on the Operation.
pub(crate) async fn questions(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(operation_id): Path<String>,
) -> Result<Json<Vec<ApprovalRequest>>, ApiError> {
    let (_, operation, registry) =
        authorized(&gateway, &headers, operation_id, "mission.read").await?;
    let now = unix_timestamp()?;
    let operation = operation.to_string();
    let requests = tokio::task::spawn_blocking(move || registry.pending_approvals(&operation, now))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(registry_error)?
        .into_iter()
        .filter(|request| request.question)
        .collect();
    Ok(Json(requests))
}

/// `GET /v1/user/operations/{operation_id}/green-ink/{request_id}/document`: the request as a
/// document, pending or decided: the Agent's reason is the body, the step and who decided it
/// the frontmatter. Needs `approval.decide`, as the list does.
pub(crate) async fn document(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, request_id)): Path<(String, String)>,
) -> Result<axum::response::Response, ApiError> {
    valid_id(&request_id)?;
    let (person, operation, registry) =
        authorized(&gateway, &headers, operation_id, "approval.decide").await?;
    let now = unix_timestamp()?;
    let wanted = (operation.to_string(), request_id);
    let status = tokio::task::spawn_blocking(move || registry.approval(&wanted.0, &wanted.1, now))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(registry_error)?
        .ok_or_else(ApiError::not_found)?;
    let request = status.request();
    let mut draft = crate::documents::Draft::new("green_ink", Some(operation.as_str()))
        .with("operation", operation.to_string())
        .with("id", request.id.clone())
        .with("state", status.name())
        .with("mission", request.mission.to_string())
        .with("run", request.run.to_string())
        .with("agent", request.agent.clone())
        .with("step", request.scope.kind.clone())
        .with("target", request.scope.target.clone())
        .with("requested_at", request.requested_at)
        .with("expires_at", request.expires_at)
        .with("proposed_role", request.proposed_role.clone())
        .with_serialized("rearmed", &request.rearmed)
        .with_serialized("links", &request.links);
    let mut body = request.reason.clone();
    if let ApprovalStatus::Decided(approval) = &status {
        draft = draft
            .with("signer", approval.signer.clone())
            .with("decided_at", approval.at)
            .with("decision_expires_at", approval.expires_at)
            .with("notified_at", approval.notified_at)
            .with("spent_at", approval.spent_at)
            .with_serialized("revoked", &approval.revoked);
        if let Some(note) = approval.note.as_deref().filter(|note| !note.is_empty()) {
            body.push_str(&format!("\n\n## Note from {}\n\n{note}\n", approval.signer));
        }
    }
    let document = crate::documents::compose(&gateway, person, draft.body(body)).await?;
    Ok(crate::documents::respond(&headers, document))
}

/// `GET /v1/user/operations/{operation_id}/green-ink/sources`: where the Operation's Sources are
/// read on the web, so the page can link what a reason names. Empty on a gateway with no roster.
pub(crate) async fn sources(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(operation_id): Path<String>,
) -> Result<Json<Vec<ai6::SourcePage>>, ApiError> {
    let (_, operation, _) = authorized(&gateway, &headers, operation_id, "approval.decide").await?;
    let Some(roster) = gateway.roster.clone() else {
        return Ok(Json(Vec::new()));
    };
    let wanted = operation.to_string();
    let worker = gateway.clone();
    let pages = tokio::task::spawn_blocking(move || {
        let snapshot = roster.load("").ok()?;
        let facts = worker.instance_facts(snapshot.roster.operation(&wanted).ok()?);
        Some(ai6::source_pages(
            facts
                .iter()
                .map(|(provider, facts)| (provider.as_str(), facts)),
        ))
    })
    .await
    .map_err(|_| ApiError::internal())?;
    Ok(Json(pages.unwrap_or_default()))
}

/// `GET /v1/user/operations/{operation_id}/green-ink/rejected?since=`: the requests a person
/// rejected, the newest first. Reopening one (the re-arm route) takes it out of the list.
pub(crate) async fn rejected(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(operation_id): Path<String>,
    Query(query): Query<ExpiredQuery>,
) -> Result<Json<Vec<Approval>>, ApiError> {
    if query.since.is_some_and(|since| !since.is_finite()) {
        return Err(ApiError::bad_request());
    }
    let (_, operation, registry) =
        authorized(&gateway, &headers, operation_id, "approval.decide").await?;
    let now = unix_timestamp()?;
    let window = gateway.config.unex().text.green_ink_expired_window;
    let since = query.since.unwrap_or_else(|| {
        window
            .get()
            .map_or(0.0, |window| now - window.as_secs_f64())
    });
    let operation = operation.to_string();
    let found = tokio::task::spawn_blocking(move || registry.rejected_approvals(&operation, since))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(registry_error)?;
    Ok(Json(found))
}

/// `GET /v1/user/operations/{operation_id}/green-ink/expired?since=`: the requests that expired
/// undecided, the newest first. Re-arming one takes it out of the list.
pub(crate) async fn expired(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(operation_id): Path<String>,
    Query(query): Query<ExpiredQuery>,
) -> Result<Json<Vec<Approval>>, ApiError> {
    if query.since.is_some_and(|since| !since.is_finite()) {
        return Err(ApiError::bad_request());
    }
    let (_, operation, registry) =
        authorized(&gateway, &headers, operation_id, "approval.decide").await?;
    let now = unix_timestamp()?;
    let window = gateway.config.unex().text.green_ink_expired_window;
    let since = query.since.unwrap_or_else(|| {
        window
            .get()
            .map_or(0.0, |window| now - window.as_secs_f64())
    });
    let operation = operation.to_string();
    let requests =
        tokio::task::spawn_blocking(move || registry.expired_approvals(&operation, since, now))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(registry_error)?;
    Ok(Json(requests))
}

/// `POST /v1/user/operations/{operation_id}/green-ink/{request_id}/rearm`: re-opens a request
/// that expired undecided or was rejected, under `approval.decide`. Its Mission's Station takes it up and the
/// person deciding it signs as for any other. Audited as `green_ink.rearmed`, on the timeline.
pub(crate) async fn rearm(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, request_id)): Path<(String, String)>,
    Json(request): Json<RearmRequest>,
) -> Result<Json<ApprovalRequest>, ApiError> {
    valid_id(&request_id)?;
    let lasts = request
        .expires_in_secs
        .map(|seconds| grant(seconds, gateway.config.unex().text.green_ink_max_grant))
        .transpose()?;
    let note = note(
        request.note,
        gateway.config.unex().text.green_ink_note_chars,
    )?;
    let (person, operation, registry) =
        authorized(&gateway, &headers, operation_id, "approval.decide").await?;
    let now = unix_timestamp()?;
    let (store, key, id) = (registry.clone(), operation.to_string(), request_id.clone());
    let status = tokio::task::spawn_blocking(move || store.approval(&key, &id, now))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(registry_error)?;
    let lapsed = match status {
        Some(ApprovalStatus::Decided(approval))
            if matches!(approval.decision, Decision::Expired | Decision::Rejected) =>
        {
            approval
        }
        Some(_) => return Err(ApiError::from(GatewayError::Conflict)),
        None => return Err(ApiError::not_found()),
    };
    let first_wait = lapsed.request.expires_at - lapsed.request.requested_at;
    let target = step_target(&lapsed.request);
    // Audited first: a re-arming that cannot be recorded is not made.
    audit(
        registry.clone(),
        person.id.clone(),
        "green_ink.rearmed",
        &operation,
        target,
        now,
    )
    .await?;
    let rearming = Rearming::new(person.id.clone(), now, note);
    let (store, key) = (registry.clone(), operation.to_string());
    let reopened = tokio::task::spawn_blocking(move || {
        store.rearm_approval(
            &key,
            &request_id,
            &rearming,
            now + lasts.unwrap_or(first_wait),
        )
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(registry_error)?;
    let event = TimelineEvent::new("green_ink", "rearmed", operation.to_string(), now)
        .mission(reopened.mission.to_string())
        .run(reopened.run.to_string())
        .actor(person.id)
        .detail(TimelineDetailKey::Request, reopened.id.clone())
        .detail(TimelineDetailKey::Step, reopened.scope.kind.clone())
        .detail(TimelineDetailKey::Target, reopened.scope.target.clone());
    // A timeline entry that fails is left out; the audit record and the request stand.
    let _ = tokio::task::spawn_blocking(move || registry.record_event(&event)).await;
    Ok(Json(reopened))
}

/// How long an approval of `operation` lasts when the signer does not say: the Operation's
/// `approval_ttl_secs`, or the built-in default on a gateway with no roster or for an Operation
/// it does not list.
async fn default_lifetime(gateway: &Gateway, operation: &str) -> f64 {
    let Some(roster) = gateway.roster.clone() else {
        return DEFAULT_APPROVAL_TTL.as_secs_f64();
    };
    let wanted = operation.to_owned();
    tokio::task::spawn_blocking(move || {
        let snapshot = roster.load("").ok()?;
        let ttl = snapshot
            .roster
            .operation(&wanted)
            .ok()?
            .green_ink
            .approval_ttl();
        Some(ttl.as_secs_f64())
    })
    .await
    .ok()
    .flatten()
    .unwrap_or(DEFAULT_APPROVAL_TTL.as_secs_f64())
}

/// `POST /v1/user/operations/{operation_id}/green-ink/{request_id}/approve`.
pub(crate) async fn approve(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, request_id)): Path<(String, String)>,
    Json(request): Json<ApproveRequest>,
) -> Result<Json<Approval>, ApiError> {
    valid_id(&request_id)?;
    let given = request
        .expires_in_secs
        .map(|seconds| grant(seconds, gateway.config.unex().text.green_ink_max_grant))
        .transpose()?;
    let note = note(
        request.note,
        gateway.config.unex().text.green_ink_note_chars,
    )?;
    let (person, operation, registry) =
        authorized(&gateway, &headers, operation_id, "approval.decide").await?;
    let now = unix_timestamp()?;
    let lasts = match given {
        Some(lasts) => lasts,
        None => default_lifetime(&gateway, operation.as_str()).await,
    };
    // Approving a promotion raises an Agent's clearance: it also takes `agent.configure`.
    let store = registry.clone();
    let (operation_key, id) = (operation.to_string(), request_id.clone());
    let status = tokio::task::spawn_blocking(move || store.approval(&operation_key, &id, now))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(registry_error)?;
    if let Some(ref status) = status {
        let req = status.request();
        if req.question {
            return Err(ApiError::invalid(
                "use /answer to answer a question".to_owned(),
            ));
        }
        if matches!(req.scope.kind.as_str(), CLEARANCE_KIND | ai6::HOLD_KIND) {
            authorize_operation_action(&gateway, person.clone(), &operation, "agent.configure")
                .await?;
        }
        if let Some(answers) = &request.answers {
            let schema = req.form.as_ref().ok_or_else(|| {
                ApiError::invalid("this request has no form to answer".to_owned())
            })?;
            ai6::validate_form_answers(schema, answers)
                .map_err(|error| ApiError::invalid(error.to_string()))?;
        }
    }
    let mut ruling = Ruling::approve(person.id.clone(), now, now + lasts);
    if let Some(note) = note {
        ruling = ruling.with_note(note);
    }
    if let Some(option) = request.option {
        valid_id(&option)?;
        ruling = ruling.with_option(option);
    }
    if let Some(answers) = request.answers {
        ruling = ruling.with_answers(answers);
    }
    decide(
        registry,
        person,
        operation,
        request_id,
        ruling,
        "green_ink.approved",
    )
    .await
}

/// `POST /v1/user/operations/{operation_id}/green-ink/{request_id}/answer`: validates `answers`
/// against the request's form schema before recording the answer. `ask_person` questions require
/// `mission.read`; green ink requests with a form also require `approval.decide`.
pub(crate) async fn answer(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, request_id)): Path<(String, String)>,
    Json(request): Json<AnswerRequest>,
) -> Result<Json<Approval>, ApiError> {
    valid_id(&request_id)?;
    let given = request
        .expires_in_secs
        .map(|seconds| grant(seconds, gateway.config.unex().text.green_ink_max_grant))
        .transpose()?;
    let note = note(
        request.note,
        gateway.config.unex().text.green_ink_note_chars,
    )?;
    let (person, operation, registry) =
        authorized(&gateway, &headers, operation_id, "mission.read").await?;
    let now = unix_timestamp()?;
    let lasts = match given {
        Some(lasts) => lasts,
        None => default_lifetime(&gateway, operation.as_str()).await,
    };
    let (store, key, id) = (registry.clone(), operation.to_string(), request_id.clone());
    let status = tokio::task::spawn_blocking(move || store.approval(&key, &id, now))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(registry_error)?;
    let current = match status {
        Some(ApprovalStatus::Pending(req)) => req,
        Some(_) => return Err(ApiError::from(GatewayError::Conflict)),
        None => return Err(ApiError::not_found()),
    };
    if !current.question {
        authorize_operation_action(&gateway, person.clone(), &operation, "approval.decide").await?;
        if matches!(current.scope.kind.as_str(), CLEARANCE_KIND | ai6::HOLD_KIND) {
            authorize_operation_action(&gateway, person.clone(), &operation, "agent.configure")
                .await?;
        }
    }
    let schema = current
        .form
        .as_ref()
        .ok_or_else(|| ApiError::invalid("this request has no form to answer".to_owned()))?;
    ai6::validate_form_answers(schema, &request.answers)
        .map_err(|error| ApiError::invalid(error.to_string()))?;

    let mut ruling =
        Ruling::approve(person.id.clone(), now, now + lasts).with_answers(request.answers);
    if !current.question {
        if let Some(note) = note {
            ruling = ruling.with_note(note);
        }
        if let Some(option) = request.option {
            valid_id(&option)?;
            ruling = ruling.with_option(option);
        }
    } else if note.is_some() || request.option.is_some() {
        return Err(ApiError::invalid(
            "a question takes only answers".to_owned(),
        ));
    }
    let action = if current.question {
        "green_ink.answered"
    } else {
        "green_ink.approved"
    };
    // Audited first with the request's step target only, never the form answers.
    audit(
        registry.clone(),
        person.id.clone(),
        action,
        &operation,
        step_target(&current),
        now,
    )
    .await?;
    let (store, key, id) = (registry.clone(), operation.to_string(), request_id.clone());
    let approval = tokio::task::spawn_blocking(move || store.decide_approval(&key, &id, &ruling))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(registry_error)?;
    let event = if current.question {
        "answered"
    } else {
        "approved"
    };
    let timeline = TimelineEvent::new("green_ink", event, operation.to_string(), now)
        .mission(approval.request.mission.to_string())
        .run(approval.request.run.to_string())
        .actor(person.id)
        .detail(TimelineDetailKey::Request, approval.request.id.clone())
        .detail(TimelineDetailKey::Step, approval.request.scope.kind.clone())
        .detail(
            TimelineDetailKey::Target,
            approval.request.scope.target.clone(),
        );
    let _ = tokio::task::spawn_blocking(move || registry.record_event(&timeline)).await;
    Ok(Json(approval))
}

/// `POST /v1/user/operations/{operation_id}/green-ink/{request_id}/reject`.
pub(crate) async fn reject(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, request_id)): Path<(String, String)>,
    Json(request): Json<RejectRequest>,
) -> Result<Json<Approval>, ApiError> {
    valid_id(&request_id)?;
    let reason = note(
        request.reason,
        gateway.config.unex().text.green_ink_note_chars,
    )?;
    let (person, operation, registry) =
        authorized(&gateway, &headers, operation_id, "approval.decide").await?;
    let now = unix_timestamp()?;
    let ruling = Ruling::reject(person.id.clone(), now, reason);
    decide(
        registry,
        person,
        operation,
        request_id,
        ruling,
        "green_ink.rejected",
    )
    .await
}

/// `POST /v1/user/operations/{operation_id}/green-ink/{request_id}/rework`: sends a pending
/// request back to its Agent with notes, under `approval.decide`. The step is not approved; the
/// Agent may ask again as the next revision. Audited as `green_ink.reworked`.
pub(crate) async fn rework(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, request_id)): Path<(String, String)>,
    Json(request): Json<ReworkRequest>,
) -> Result<Json<ApprovalRequest>, ApiError> {
    speak(
        gateway,
        headers,
        operation_id,
        request_id,
        request.note,
        ThreadKind::Rework,
    )
    .await
}

/// `POST /v1/user/operations/{operation_id}/green-ink/{request_id}/say`: a message to the
/// Agent about a pending request, which answers on the request. The request stays pending.
/// Under `approval.decide`; audited as `green_ink.said`.
pub(crate) async fn say(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, request_id)): Path<(String, String)>,
    Json(request): Json<SayRequest>,
) -> Result<Json<ApprovalRequest>, ApiError> {
    speak(
        gateway,
        headers,
        operation_id,
        request_id,
        request.text,
        ThreadKind::Say,
    )
    .await
}

async fn speak(
    gateway: Gateway,
    headers: HeaderMap,
    operation_id: String,
    request_id: String,
    text: String,
    kind: ThreadKind,
) -> Result<Json<ApprovalRequest>, ApiError> {
    valid_id(&request_id)?;
    let text = note(Some(text), gateway.config.unex().text.green_ink_note_chars)?
        .ok_or_else(ApiError::bad_request)?;
    let (person, operation, registry) =
        authorized(&gateway, &headers, operation_id, "approval.decide").await?;
    let now = unix_timestamp()?;
    let (store, key, id) = (registry.clone(), operation.to_string(), request_id.clone());
    let status = tokio::task::spawn_blocking(move || store.approval(&key, &id, now))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(registry_error)?;
    let current = match status {
        Some(ApprovalStatus::Pending(request)) => request,
        Some(_) => return Err(ApiError::from(GatewayError::Conflict)),
        None => return Err(ApiError::not_found()),
    };
    let (action, event) = match kind {
        ThreadKind::Rework => ("green_ink.reworked", "reworked"),
        _ => ("green_ink.said", "said"),
    };
    // Audited first: what cannot be recorded is not done.
    audit(
        registry.clone(),
        person.id.clone(),
        action,
        &operation,
        step_target(&current),
        now,
    )
    .await?;
    let amendment = match kind {
        ThreadKind::Rework => Amendment::Rework {
            by: person.id.clone(),
            note: text,
            at: now,
        },
        _ => Amendment::Say {
            by: person.id.clone(),
            text,
            at: now,
        },
    };
    let (store, key) = (registry.clone(), operation.to_string());
    let amended = tokio::task::spawn_blocking(move || {
        store.amend_approval(&key, &request_id, &amendment, now)
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(registry_error)?;
    let timeline = TimelineEvent::new("green_ink", event, operation.to_string(), now)
        .mission(amended.mission.to_string())
        .run(amended.run.to_string())
        .actor(person.id)
        .detail(TimelineDetailKey::Request, amended.id.clone())
        .detail(TimelineDetailKey::Step, amended.scope.kind.clone())
        .detail(TimelineDetailKey::Target, amended.scope.target.clone());
    // A timeline entry that fails is left out; the audit record and the request stand.
    let _ = tokio::task::spawn_blocking(move || registry.record_event(&timeline)).await;
    Ok(Json(amended))
}

async fn decide(
    registry: Arc<dyn RegistryBackend>,
    person: ai6::Person,
    operation: OperationId,
    request_id: String,
    ruling: Ruling,
    action: &'static str,
) -> Result<Json<Approval>, ApiError> {
    let at = ruling.at;
    let store = registry.clone();
    let operation_key = operation.to_string();
    let id = request_id.clone();
    let approval =
        tokio::task::spawn_blocking(move || store.decide_approval(&operation_key, &id, &ruling))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(registry_error)?;
    let target = step_target(&approval.request);
    audit(registry, person.id, action, &operation, target, at).await?;
    Ok(Json(approval))
}

/// `POST /v1/user/operations/{operation_id}/green-ink/{request_id}/revoke` with an optional
/// `{"reason"}`: withdraws an approval before it expires. The Station revokes a credential leased
/// against it.
pub(crate) async fn revoke(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, request_id)): Path<(String, String)>,
    request: Option<Json<RevokeRequest>>,
) -> Result<Json<Approval>, ApiError> {
    valid_id(&request_id)?;
    let reason = note(
        request.and_then(|Json(request)| request.reason),
        gateway.config.unex().text.green_ink_note_chars,
    )?;
    let (person, operation, registry) =
        authorized(&gateway, &headers, operation_id, "approval.decide").await?;
    let now = unix_timestamp()?;
    let store = registry.clone();
    let operation_key = operation.to_string();
    let id = request_id.clone();
    let status = tokio::task::spawn_blocking(move || store.approval(&operation_key, &id, now))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(registry_error)?;
    let approval = match status {
        Some(ApprovalStatus::Decided(approval)) if approval.decision == Decision::Approved => {
            approval
        }
        Some(ApprovalStatus::Decided(_)) => return Err(ApiError::from(GatewayError::Conflict)),
        _ => return Err(ApiError::not_found()),
    };
    if approval.revoked.is_some() {
        return Ok(Json(approval));
    }
    // Audited first: a revocation that cannot be recorded is not made.
    audit(
        registry.clone(),
        person.id.clone(),
        "green_ink.revoked",
        &operation,
        step_target(&approval.request),
        now,
    )
    .await?;
    let operation_key = operation.to_string();
    let store = registry.clone();
    let revocation = Revocation::new(person.id.clone(), now, reason);
    let approval = tokio::task::spawn_blocking(move || {
        store.revoke_approval(&operation_key, &request_id, &revocation)
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(registry_error)?;
    if approval.request.scope.kind == CLEARANCE_KIND {
        take_back_raise(registry, person.id, &operation, &approval, now).await?;
    } else if approval.request.scope.kind == ai6::HOLD_KIND {
        lift_signed_hold(registry, person.id, &operation, &approval, now).await?;
    }
    Ok(Json(approval))
}

/// Lifts the hold a revoked proposal approval put on, if it is still that hold; audited as
/// `agent.hold.lifted`.
async fn lift_signed_hold(
    registry: Arc<dyn RegistryBackend>,
    actor: String,
    operation: &OperationId,
    approval: &Approval,
    at: f64,
) -> Result<(), ApiError> {
    let (store, operation_key) = (registry.clone(), operation.to_string());
    let holds = tokio::task::spawn_blocking(move || store.holds(&operation_key))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(registry_error)?;
    for hold in holds
        .into_iter()
        .filter(|hold| hold.approval.as_deref() == Some(approval.request.id.as_str()))
    {
        audit(
            registry.clone(),
            actor.clone(),
            "agent.hold.lifted",
            operation,
            ai6::hold_target(&hold.agent, hold.route.as_ref(), operation.as_str()),
            at,
        )
        .await?;
        let store = registry.clone();
        tokio::task::spawn_blocking(move || {
            store
                .lift_hold(&hold.operation, &hold.agent, hold.route.as_ref())
                .map(|_| ())
        })
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(registry_error)?;
    }
    Ok(())
}

/// Removes the clearance grant a revoked promotion approval raised, if it is still the
/// Agent's grant; audited as `agent.clearance.revoked`.
async fn take_back_raise(
    registry: Arc<dyn RegistryBackend>,
    actor: String,
    operation: &OperationId,
    approval: &Approval,
    at: f64,
) -> Result<(), ApiError> {
    let (store, operation_key, agent) = (
        registry.clone(),
        operation.to_string(),
        approval.request.agent.clone(),
    );
    let current =
        tokio::task::spawn_blocking(move || store.clearance_grant(&operation_key, &agent))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(registry_error)?;
    let Some(grant) =
        current.filter(|grant| grant.approval.as_deref() == Some(approval.request.id.as_str()))
    else {
        return Ok(());
    };
    audit(
        registry.clone(),
        actor,
        "agent.clearance.revoked",
        operation,
        format!("{} {}", grant.agent, grant.clearance),
        at,
    )
    .await?;
    tokio::task::spawn_blocking(move || {
        // Removed only while it is still that grant; a newer one stays.
        registry.remove_clearance_grant_if(&grant).map(|_| ())
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(registry_error)
}

/// `GET /v1/user/operations/{operation_id}/class-authorizations`: every class authorisation,
/// oldest first, revoked and expired ones included.
pub(crate) async fn list_classes(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(operation_id): Path<String>,
) -> Result<Json<Vec<ClassAuthorization>>, ApiError> {
    let (_, operation, registry) =
        authorized(&gateway, &headers, operation_id, "approval.class").await?;
    let operation = operation.to_string();
    let records = tokio::task::spawn_blocking(move || registry.class_authorizations(&operation))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(registry_error)?;
    Ok(Json(records))
}

/// `POST /v1/user/operations/{operation_id}/class-authorizations`: grants one, signed by the
/// caller.
pub(crate) async fn create_class(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(operation_id): Path<String>,
    Json(request): Json<ClassRequest>,
) -> Result<(StatusCode, Json<ClassAuthorization>), ApiError> {
    let lasts = grant(
        request.expires_in_secs,
        gateway.config.unex().text.green_ink_max_grant,
    )?;
    let (person, operation, registry) =
        authorized(&gateway, &headers, operation_id, "approval.class").await?;
    let now = unix_timestamp()?;
    let mut record = ClassAuthorization::new(
        operation.to_string(),
        request.kinds,
        request.target_pattern,
        person.id.clone(),
        now,
        now + lasts,
    )
    .for_agents(request.agents)
    .for_roles(request.roles)
    .for_proposed_roles(request.proposed_roles);
    if let Some(clearance) = request.clearance_min {
        record = record.with_clearance_min(clearance);
    }
    if let Some(uses) = request.max_uses {
        record = record.with_max_uses(uses);
    }
    let store = registry.clone();
    let stored = record.clone();
    tokio::task::spawn_blocking(move || store.put_class_authorization(&stored))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(registry_error)?;
    audit(
        registry,
        person.id,
        "class_authorization.created",
        &operation,
        class_target(&record),
        now,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(record)))
}

/// `DELETE /v1/user/operations/{operation_id}/class-authorizations/{id}`: revokes one.
pub(crate) async fn revoke_class(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, id)): Path<(String, String)>,
) -> Result<Json<ClassAuthorization>, ApiError> {
    valid_id(&id)?;
    let (person, operation, registry) =
        authorized(&gateway, &headers, operation_id, "approval.class").await?;
    let now = unix_timestamp()?;
    let store = registry.clone();
    let operation_key = operation.to_string();
    let by = person.id.clone();
    let target = id.clone();
    let record = tokio::task::spawn_blocking(move || {
        store.revoke_class_authorization(&operation_key, &target, &by, now)
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(registry_error)?;
    audit(
        registry,
        person.id,
        "class_authorization.revoked",
        &operation,
        class_target(&record),
        now,
    )
    .await?;
    Ok(Json(record))
}

#[cfg(test)]
mod tests {
    use ai6::directorates::registry::backend::*;

    #[test]
    fn a_note_over_the_bound_is_refused_naming_the_bound() {
        let refused = super::note(Some("x".repeat(11)), ai6::Limit::at(10)).unwrap_err();
        assert_eq!(refused.status, axum::http::StatusCode::BAD_REQUEST);
        assert!(
            refused.message.contains("1 to 10 characters"),
            "{}",
            refused.message
        );
        assert!(super::note(Some("x".repeat(10)), ai6::Limit::at(10)).is_ok());
        let control = super::note(Some("a\u{7}b".to_owned()), ai6::Limit::at(10)).unwrap_err();
        assert!(control.message.contains("control characters"));
    }

    #[test]
    fn a_stores_invalid_input_reaches_the_caller_with_its_text() {
        let store = std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the note must be 1 to 1024 bytes without control characters other than newlines",
        );
        let refused = super::registry_error(store);
        assert_eq!(refused.status, axum::http::StatusCode::BAD_REQUEST);
        assert!(
            refused.message.contains("1024 bytes"),
            "{}",
            refused.message
        );
    }

    use ai6::{ActionScope, ApprovalStatus, MissionId, RunId};

    use crate::controls::tests::{Served, served_with};

    /// Operator 007 decides green ink and grants class authorisations in G; viewer 007 only
    /// reads Missions.
    const ROLES: &str = r#"
        [role.viewer]
        actions = ["mission.read", "mission.control", "mission.create"]

        [role.signer]
        actions = ["mission.read", "approval.decide", "approval.class"]

        [[rule]]
        subject = "person:viewer-007"
        scope = "operation:G"
        role = "viewer"

        [[rule]]
        subject = "person:operator-007"
        scope = "operation:G"
        role = "signer"
    "#;

    fn asked(served: &Served, key: &str, ttl: u64) -> ai6::ApprovalRequest {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        let request = ai6::ApprovalRequest::try_new(
            "G",
            MissionId::try_new("mission-g").unwrap(),
            RunId::try_new("run-g").unwrap(),
            "007",
            ActionScope::try_new("push", "origin:refs/heads/main").unwrap(),
            "the release is green",
            key,
            &Default::default(),
        )
        .unwrap()
        .expiring(now, std::time::Duration::from_secs(ttl));
        served.registry.request_approval(&request).unwrap();
        request
    }

    async fn call(
        served: &Served,
        token: &str,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> reqwest::Response {
        let mut request = reqwest::Client::new()
            .request(method, format!("{}/v1/user/operations/{path}", served.base))
            .bearer_auth(token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        request.send().await.unwrap()
    }

    #[tokio::test]
    async fn approval_json_compatibility_on_routes() {
        let served = served_with(ROLES).await;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64()
            .floor();
        let ttl = std::time::Duration::from_secs(3600);
        let request_times = format!(
            r#""requested_at":{now:.1},"expires_at":{:.1}"#,
            now + ttl.as_secs_f64()
        );
        let freeze_request_times = |body: String| {
            body.replacen(
                &request_times,
                r#""requested_at":1800000000.0,"expires_at":1800003600.0"#,
                1,
            )
        };
        let mut fixtures = include_str!("fixtures/approval_routes.jsonl").lines();
        for (kind, target, listing, action, token) in [
            (
                ai6::QUESTION_KIND,
                "Release channel",
                "questions",
                "answer",
                &served.viewer,
            ),
            (
                "push",
                "origin:refs/heads/main",
                "",
                "approve",
                &served.operator,
            ),
        ] {
            let form = serde_json::from_str(
                r#"{"type":"object","properties":{"z":{"type":"integer"},"a":{"type":"string"}},"required":["z","a"]}"#,
            ).unwrap();
            let mut request = ai6::ApprovalRequest::try_new(
                "G",
                MissionId::try_new("mission-g").unwrap(),
                RunId::try_new("run-g").unwrap(),
                "007",
                ActionScope::try_new(kind, target).unwrap(),
                "Choose the release channel",
                action,
                &Default::default(),
            )
            .unwrap()
            .with_form(form)
            .expiring(now, ttl);
            if kind == ai6::QUESTION_KIND {
                request = request.asking_question(target);
            }
            served.registry.request_approval(&request).unwrap();
            let path = if listing.is_empty() {
                "G/green-ink".to_owned()
            } else {
                format!("G/green-ink/{listing}")
            };
            let response = call(&served, token, reqwest::Method::GET, &path, None).await;
            assert_eq!(response.status(), 200);
            let body = freeze_request_times(response.text().await.unwrap());
            assert_eq!(body, fixtures.next().unwrap(), "{action} pending");

            let response = reqwest::Client::new()
                .post(format!(
                    "{}/v1/user/operations/G/green-ink/{}/{action}",
                    served.base, request.id
                ))
                .bearer_auth(token)
                .header("content-type", "application/json")
                .body(r#"{"answers":{"z":3,"a":"beta"},"expires_in_secs":60}"#)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 200);
            let body = freeze_request_times(response.text().await.unwrap());
            // The gateway supplies the decision time. Mask only these two numbers, leaving the
            // complete response and its member ordering covered by the fixture.
            let at = body.rfind(",\"at\":").unwrap();
            let answers = body[at..].find(",\"answers\":").unwrap() + at;
            let clock = &body[at..answers];
            let (decided, expires) = clock
                .strip_prefix(",\"at\":")
                .unwrap()
                .split_once(",\"expires_at\":")
                .unwrap();
            let decided: f64 = decided.parse().unwrap();
            assert_eq!(expires.parse::<f64>().unwrap(), decided + 60.0);
            let body = format!(
                "{},\"at\":0.0,\"expires_at\":60.0{}",
                &body[..at],
                &body[answers..]
            );
            assert_eq!(body, fixtures.next().unwrap(), "{action} decided");
        }
    }

    #[tokio::test]
    async fn an_approval_lasts_as_long_as_the_operation_says_when_the_signer_does_not() {
        use ai6::{ConfigProvider as _, ConfigRecord, ConfigScope, SqlProvider};
        let config = tempfile::tempdir().unwrap();
        let location = format!("sqlite:{}", config.path().join("config.db").display());
        let source = std::sync::Arc::new(SqlProvider::open(&location).unwrap());
        source
            .put(
                ConfigRecord::Operation,
                &ConfigScope::Global,
                "G",
                &crate::rec(serde_json::json!({ "green_ink": { "approval_ttl_secs": 7200 } })),
            )
            .unwrap();
        let served = crate::controls::tests::served_with_roster(ROLES, Some(source)).await;
        let asked = asked(&served, "long-lived", 3600);
        let approved: serde_json::Value = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/approve", asked.id),
            Some(serde_json::json!({})),
        )
        .await
        .json()
        .await
        .unwrap();
        let lasts = approved["expires_at"].as_f64().unwrap() - approved["at"].as_f64().unwrap();
        assert!((lasts - 7200.0).abs() < 1.0, "{approved}");
    }

    #[tokio::test]
    async fn a_rejected_request_is_reopened_by_the_route_that_rearms_an_expired_one() {
        let served = served_with(ROLES).await;
        let refused = asked(&served, "refused", 3600);
        let rejected = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/reject", refused.id),
            Some(serde_json::json!({ "reason": "no such tag" })),
        )
        .await;
        assert_eq!(rejected.status(), 200);
        let listed: serde_json::Value = call(
            &served,
            &served.operator,
            reqwest::Method::GET,
            "G/green-ink/rejected",
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(listed[0]["request"]["id"], refused.id.as_str(), "{listed}");
        assert_eq!(listed[0]["note"], "no such tag");
        let path = format!("G/green-ink/{}/rearm", refused.id);
        let reopened = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &path,
            Some(serde_json::json!({ "note": "the tag exists now" })),
        )
        .await;
        assert_eq!(reopened.status(), 200);
        let pending: serde_json::Value = call(
            &served,
            &served.operator,
            reqwest::Method::GET,
            "G/green-ink",
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(pending[0]["id"], refused.id.as_str(), "{pending}");
        let listed: serde_json::Value = call(
            &served,
            &served.operator,
            reqwest::Method::GET,
            "G/green-ink/rejected",
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(
            listed,
            serde_json::json!([]),
            "reopened, it leaves the list"
        );
    }

    #[tokio::test]
    async fn an_expired_request_lists_apart_and_is_rearmed_with_its_first_wait() {
        let served = served_with(ROLES).await;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        let lapsed = ai6::ApprovalRequest::try_new(
            "G",
            MissionId::try_new("mission-g").unwrap(),
            RunId::try_new("run-g").unwrap(),
            "007",
            ActionScope::try_new("push", "origin:refs/heads/main").unwrap(),
            "the release is green",
            "lapsed",
            &Default::default(),
        )
        .unwrap()
        .expiring(now - 120.0, std::time::Duration::from_secs(60));
        served.registry.request_approval(&lapsed).unwrap();

        let pending: serde_json::Value = call(
            &served,
            &served.operator,
            reqwest::Method::GET,
            "G/green-ink",
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(pending, serde_json::json!([]));
        let expired: serde_json::Value = call(
            &served,
            &served.operator,
            reqwest::Method::GET,
            "G/green-ink/expired",
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(expired[0]["request"]["id"], lapsed.id.as_str(), "{expired}");
        assert_eq!(expired[0]["decision"], "expired");
        let none: serde_json::Value = call(
            &served,
            &served.operator,
            reqwest::Method::GET,
            &format!("G/green-ink/expired?since={}", now + 60.0),
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(none, serde_json::json!([]));

        let path = format!("G/green-ink/{}/rearm", lapsed.id);
        let denied = call(
            &served,
            &served.viewer,
            reqwest::Method::POST,
            &path,
            Some(serde_json::json!({})),
        )
        .await;
        assert_eq!(denied.status(), 403);

        let rearmed = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &path,
            Some(serde_json::json!({ "note": "back from leave" })),
        )
        .await;
        assert_eq!(rearmed.status(), 200);
        let rearmed: serde_json::Value = rearmed.json().await.unwrap();
        assert_eq!(rearmed["rearmed"]["by"], "operator-007");
        assert_eq!(rearmed["rearmed"]["note"], "back from leave");
        let waits =
            rearmed["expires_at"].as_f64().unwrap() - rearmed["rearmed"]["at"].as_f64().unwrap();
        assert!((waits - 60.0).abs() < 1.0, "{waits}");

        let pending: serde_json::Value = call(
            &served,
            &served.operator,
            reqwest::Method::GET,
            "G/green-ink",
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(pending[0]["id"], lapsed.id.as_str());
        let again = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &path,
            Some(serde_json::json!({})),
        )
        .await;
        assert_eq!(again.status(), 409, "still waiting");

        let audit = served.registry.audit_records().unwrap();
        let record = audit
            .iter()
            .find(|record| record.action == "green_ink.rearmed")
            .unwrap();
        assert_eq!(record.actor, "operator-007");
        assert!(!record.target.contains("leave"), "the note stays out");
        assert!(
            served
                .registry
                .timeline_events("G")
                .unwrap()
                .iter()
                .any(|event| event.kind == "green_ink" && event.action == "rearmed")
        );

        let approved = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/approve", lapsed.id),
            Some(serde_json::json!({ "expires_in_secs": 60 })),
        )
        .await;
        assert_eq!(approved.status(), 200, "decidable again");
    }

    async fn approved(served: &Served, id: &str) {
        let path = format!("G/green-ink/{id}/approve");
        let signed = call(
            served,
            &served.operator,
            reqwest::Method::POST,
            &path,
            Some(serde_json::json!({})),
        )
        .await;
        assert_eq!(signed.status(), 200);
    }

    #[tokio::test]
    async fn a_revoke_keeps_its_reason_and_needs_no_body() {
        let served = served_with(ROLES).await;
        let with_reason = asked(&served, "revoke-reason", 3600);
        approved(&served, &with_reason.id).await;
        let revoked = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/revoke", with_reason.id),
            Some(serde_json::json!({ "reason": "wrong branch" })),
        )
        .await;
        assert_eq!(revoked.status(), 200);
        let revoked: serde_json::Value = revoked.json().await.unwrap();
        assert_eq!(revoked["revoked"]["by"], "operator-007");
        assert_eq!(revoked["revoked"]["note"], "wrong branch");

        let bare = asked(&served, "revoke-bare", 3600);
        approved(&served, &bare.id).await;
        let revoked = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/revoke", bare.id),
            None,
        )
        .await;
        assert_eq!(revoked.status(), 200);
        let revoked: serde_json::Value = revoked.json().await.unwrap();
        assert!(revoked["revoked"].get("note").is_none(), "{revoked}");
    }

    #[tokio::test]
    async fn an_operator_signs_and_the_registry_holds_the_decision() {
        let served = served_with(ROLES).await;
        let request = asked(&served, "push-1", 3600);

        let inbox = call(
            &served,
            &served.operator,
            reqwest::Method::GET,
            "G/green-ink",
            None,
        )
        .await;
        assert_eq!(inbox.status(), 200);
        let inbox: serde_json::Value = inbox.json().await.unwrap();
        assert_eq!(inbox[0]["id"], request.id.as_str());
        assert_eq!(inbox[0]["scope"]["target"], "origin:refs/heads/main");

        let path = format!("G/green-ink/{}/approve", request.id);
        let approved = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &path,
            Some(serde_json::json!({ "expires_in_secs": 600, "note": "go ahead" })),
        )
        .await;
        assert_eq!(approved.status(), 200);
        let approved: serde_json::Value = approved.json().await.unwrap();
        assert_eq!(approved["decision"], "approved");
        assert_eq!(
            approved["signer"], "operator-007",
            "the signer is the caller"
        );
        let lasts = approved["expires_at"].as_f64().unwrap() - approved["at"].as_f64().unwrap();
        assert!((lasts - 600.0).abs() < 1.0, "{lasts}");
        let live = served
            .registry
            .live_approval(
                "G",
                "mission-g",
                &request.scope,
                approved["at"].as_f64().unwrap(),
            )
            .unwrap();
        assert!(live.is_some());

        let rejected = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/reject", request.id),
            Some(serde_json::json!({ "reason": "changed my mind" })),
        )
        .await;
        assert_eq!(rejected.status(), 409, "a decided request stays decided");
        let audit = served.registry.audit_records().unwrap();
        let approved_audit = audit
            .iter()
            .find(|record| record.action == "green_ink.approved")
            .unwrap();
        assert_eq!(approved_audit.actor, "operator-007");
        assert_eq!(
            approved_audit.target,
            format!("{} push origin:refs/heads/main", request.id),
            "the step, never the reason"
        );
        assert!(!approved_audit.target.contains("release is green"));

        let revoked = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/revoke", request.id),
            None,
        )
        .await;
        assert_eq!(revoked.status(), 200);
        let revoked: serde_json::Value = revoked.json().await.unwrap();
        assert_eq!(revoked["revoked"]["by"], "operator-007");
        assert!(
            served
                .registry
                .live_approval(
                    "G",
                    "mission-g",
                    &request.scope,
                    approved["at"].as_f64().unwrap()
                )
                .unwrap()
                .is_none(),
            "a revoked approval covers nothing"
        );
        assert!(
            served
                .registry
                .audit_records()
                .unwrap()
                .iter()
                .any(|record| record.action == "green_ink.revoked"
                    && record.actor == "operator-007"
                    && record.target.starts_with(&request.id))
        );
        let other = asked(&served, "push-4", 3600);
        let undecided = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/revoke", other.id),
            None,
        )
        .await;
        assert_eq!(
            undecided.status(),
            404,
            "only a decided request can be revoked"
        );
    }

    #[tokio::test]
    async fn a_revocation_that_cannot_be_audited_is_not_made() {
        let served = served_with(ROLES).await;
        let request = asked(&served, "push-5", 3600);
        let approved = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/approve", request.id),
            Some(serde_json::json!({})),
        )
        .await;
        assert_eq!(approved.status(), 200);
        // The audit directory becomes a file, so no audit record can be written.
        let audit = served.registry.root().join("audit");
        std::fs::remove_dir_all(&audit).unwrap();
        std::fs::write(&audit, b"not a directory").unwrap();
        let revoked = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/revoke", request.id),
            None,
        )
        .await;
        assert_eq!(revoked.status(), 500);
        let Some(ApprovalStatus::Decided(approval)) = served
            .registry
            .approval("G", &request.id, request.requested_at)
            .unwrap()
        else {
            panic!("the request is decided");
        };
        assert!(
            approval.revoked.is_none(),
            "nothing was revoked without its record"
        );
    }

    #[tokio::test]
    async fn an_operator_sends_a_request_back_and_talks_it_over() {
        let served = served_with(ROLES).await;
        let request = asked(&served, "push-rework", 3600);
        let reworked = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/rework", request.id),
            Some(serde_json::json!({ "note": "split the release in two" })),
        )
        .await;
        assert_eq!(reworked.status(), 200);
        let reworked: serde_json::Value = reworked.json().await.unwrap();
        assert_eq!(reworked["awaiting"], "agent");
        assert_eq!(reworked["thread"][0]["kind"], "rework");
        assert_eq!(reworked["thread"][0]["by"], "operator-007");
        assert_eq!(reworked["thread"][0]["text"], "split the release in two");
        let said = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/say", request.id),
            Some(serde_json::json!({ "text": "start with the docs" })),
        )
        .await;
        assert_eq!(said.status(), 200);
        let said: serde_json::Value = said.json().await.unwrap();
        assert_eq!(said["thread"][1]["kind"], "say");
        let inbox: serde_json::Value = call(
            &served,
            &served.operator,
            reqwest::Method::GET,
            "G/green-ink",
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(inbox[0]["id"], request.id.as_str(), "it stays pending");
        assert_eq!(inbox[0]["thread"].as_array().unwrap().len(), 2);
        for (body, status) in [
            (serde_json::json!({ "note": "  " }), 400),
            (serde_json::json!({ "note": "a", "extra": 1 }), 422),
        ] {
            let refused = call(
                &served,
                &served.operator,
                reqwest::Method::POST,
                &format!("G/green-ink/{}/rework", request.id),
                Some(body),
            )
            .await;
            assert_eq!(refused.status(), status);
        }
        let unknown = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            "G/green-ink/green-ink-none/say",
            Some(serde_json::json!({ "text": "hello" })),
        )
        .await;
        assert_eq!(unknown.status(), 404);
        // Each change is audited with the step, never the words.
        let audit = served.registry.audit_records().unwrap();
        for action in ["green_ink.reworked", "green_ink.said"] {
            let record = audit.iter().find(|record| record.action == action).unwrap();
            assert_eq!(record.actor, "operator-007");
            assert!(record.target.starts_with(&request.id), "{}", record.target);
            assert!(!record.target.contains("docs") && !record.target.contains("split"));
        }
        // Approving after the talk signs the request as it stands; a decided request is closed to both.
        let approved = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/approve", request.id),
            Some(serde_json::json!({})),
        )
        .await;
        assert_eq!(approved.status(), 200);
        for (verb, body) in [
            ("rework", serde_json::json!({ "note": "late" })),
            ("say", serde_json::json!({ "text": "late" })),
        ] {
            let late = call(
                &served,
                &served.operator,
                reqwest::Method::POST,
                &format!("G/green-ink/{}/{verb}", request.id),
                Some(body),
            )
            .await;
            assert_eq!(late.status(), 409, "{verb}");
        }
    }

    #[tokio::test]
    async fn an_operator_approves_one_offered_option() {
        let served = served_with(ROLES).await;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        let request = ai6::ApprovalRequest::try_new(
            "G",
            MissionId::try_new("mission-g").unwrap(),
            RunId::try_new("run-g").unwrap(),
            "007",
            ActionScope::try_new("push", "origin:refs/heads/main").unwrap(),
            "pick one branch",
            "opts-gw",
            &Default::default(),
        )
        .unwrap()
        .with_options(vec![
            ai6::ApprovalOption::new("a", "Main", "Direct push", "origin:refs/heads/main"),
            ai6::ApprovalOption::new(
                "b",
                "Release",
                "Release branch",
                "origin:refs/heads/release",
            ),
        ])
        .expiring(now, std::time::Duration::from_secs(3600));
        served.registry.request_approval(&request).unwrap();

        let missing = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/approve", request.id),
            Some(serde_json::json!({})),
        )
        .await;
        assert_eq!(missing.status(), 400);

        let approved = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/approve", request.id),
            Some(serde_json::json!({ "option": "b" })),
        )
        .await;
        assert_eq!(approved.status(), 200);
        let approved: serde_json::Value = approved.json().await.unwrap();
        assert_eq!(approved["option"], "b");
        assert_eq!(
            approved["request"]["scope"]["target"],
            "origin:refs/heads/release"
        );
    }

    #[tokio::test]
    async fn answering_a_form_validates_schema_and_authorizes_questions_with_mission_read() {
        let served = served_with(ROLES).await;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        let form: ai6::ApprovalForm = serde_json::from_value(serde_json::json!({
            "type": "object",
            "properties": {
                "channel": {
                    "type": "string",
                    "oneOf": [
                        { "const": "beta", "title": "Beta" },
                        { "const": "stable", "title": "Stable" }
                    ]
                },
                "rollout_percent": {
                    "type": "number",
                    "minimum": 1,
                    "maximum": 100
                }
            },
            "required": ["channel", "rollout_percent"]
        }))
        .unwrap();
        let question = ai6::ApprovalRequest::try_new(
            "G",
            MissionId::try_new("mission-g").unwrap(),
            RunId::try_new("run-g").unwrap(),
            "007",
            ActionScope::try_new(ai6::QUESTION_KIND, "Rollout settings").unwrap(),
            "Choose channel and rollout percentage",
            "q-form-1",
            &Default::default(),
        )
        .unwrap()
        .asking_question("Rollout settings")
        .with_form(form.clone())
        .expiring(now, std::time::Duration::from_secs(3600));
        served.registry.request_approval(&question).unwrap();

        // A viewer with `mission.read` sees questions on `/green-ink/questions`.
        let list: serde_json::Value = call(
            &served,
            &served.viewer,
            reqwest::Method::GET,
            "G/green-ink/questions",
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(list[0]["id"], question.id.as_str());

        // Answers failing the schema are refused (400) before auditing or deciding.
        let bad = call(
            &served,
            &served.viewer,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/answer", question.id),
            Some(serde_json::json!({
                "answers": { "channel": "alpha", "rollout_percent": 50 }
            })),
        )
        .await;
        assert_eq!(bad.status(), 400);
        assert!(
            served.registry.audit_records().unwrap().is_empty(),
            "invalid answers are refused before audit or decision"
        );

        // Answering with valid typed values succeeds with `mission.read` and audits without values.
        let ok = call(
            &served,
            &served.viewer,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/answer", question.id),
            Some(serde_json::json!({
                "answers": { "channel": "beta", "rollout_percent": 25.5 }
            })),
        )
        .await;
        assert_eq!(ok.status(), 200);
        let ok: serde_json::Value = ok.json().await.unwrap();
        assert_eq!(ok["answers"]["channel"], "beta");
        assert_eq!(ok["answers"]["rollout_percent"], 25.5);
        let audit = served.registry.audit_records().unwrap();
        assert_eq!(audit[0].action, "green_ink.answered");
        assert!(!audit[0].target.contains("beta"));

        // Answering a green ink step with a form still requires `approval.decide`.
        let step_form = ai6::ApprovalRequest::try_new(
            "G",
            MissionId::try_new("mission-g").unwrap(),
            RunId::try_new("run-g").unwrap(),
            "007",
            ActionScope::try_new("push", "origin:refs/heads/main").unwrap(),
            "confirm push tag",
            "step-form-1",
            &Default::default(),
        )
        .unwrap()
        .with_form(form)
        .expiring(now, std::time::Duration::from_secs(3600));
        served.registry.request_approval(&step_form).unwrap();
        let forbidden = call(
            &served,
            &served.viewer,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/answer", step_form.id),
            Some(serde_json::json!({
                "answers": { "channel": "stable", "rollout_percent": 100 }
            })),
        )
        .await;
        assert_eq!(forbidden.status(), 403);
    }

    #[tokio::test]
    async fn deciding_needs_approval_decide_and_stays_in_its_operation() {
        let served = served_with(ROLES).await;
        let request = asked(&served, "push-2", 3600);
        for (method, path, body) in [
            (reqwest::Method::GET, "G/green-ink".to_owned(), None),
            (
                reqwest::Method::POST,
                format!("G/green-ink/{}/approve", request.id),
                Some(serde_json::json!({})),
            ),
            (
                reqwest::Method::POST,
                format!("G/green-ink/{}/reject", request.id),
                Some(serde_json::json!({})),
            ),
            (
                reqwest::Method::POST,
                format!("G/green-ink/{}/revoke", request.id),
                None,
            ),
            (
                reqwest::Method::POST,
                format!("G/green-ink/{}/rework", request.id),
                Some(serde_json::json!({ "note": "split it" })),
            ),
            (
                reqwest::Method::POST,
                format!("G/green-ink/{}/say", request.id),
                Some(serde_json::json!({ "text": "why now?" })),
            ),
            (
                reqwest::Method::GET,
                "G/class-authorizations".to_owned(),
                None,
            ),
        ] {
            let denied = call(&served, &served.viewer, method, &path, body).await;
            assert_eq!(denied.status(), 403, "{path}");
        }
        let elsewhere = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("L/green-ink/{}/approve", request.id),
            Some(serde_json::json!({})),
        )
        .await;
        assert_eq!(elsewhere.status(), 403, "approval.decide is per Operation");
        assert_eq!(
            served
                .registry
                .pending_approvals("G", request.requested_at)
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn an_expired_request_leaves_the_inbox_and_cannot_be_approved() {
        let served = served_with(ROLES).await;
        let request = asked(&served, "push-3", 1);
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        let inbox: serde_json::Value = call(
            &served,
            &served.operator,
            reqwest::Method::GET,
            "G/green-ink",
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(inbox, serde_json::json!([]));
        let late = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            &format!("G/green-ink/{}/approve", request.id),
            Some(serde_json::json!({})),
        )
        .await;
        assert_eq!(late.status(), 409);
    }

    #[tokio::test]
    async fn a_class_authorisation_is_granted_listed_and_revoked() {
        let served = served_with(ROLES).await;
        let created = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            "G/class-authorizations",
            Some(serde_json::json!({
                "kinds": ["push"],
                "target_pattern": "origin:refs/heads/ai6/*",
                "agents": ["007"],
                "max_uses": 3,
                "expires_in_secs": 3600
            })),
        )
        .await;
        assert_eq!(created.status(), 201);
        let created: serde_json::Value = created.json().await.unwrap();
        assert_eq!(created["signer"], "operator-007");
        let id = created["id"].as_str().unwrap().to_owned();

        let listed: serde_json::Value = call(
            &served,
            &served.operator,
            reqwest::Method::GET,
            "G/class-authorizations",
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(listed[0]["id"], id.as_str());

        let proposals = call(
            &served,
            &served.operator,
            reqwest::Method::POST,
            "G/class-authorizations",
            Some(serde_json::json!({
                "kinds": ["proposal"],
                "target_pattern": "Update the *",
                "roles": ["implement"],
                "proposed_roles": ["review"],
                "expires_in_secs": 3600
            })),
        )
        .await;
        assert_eq!(proposals.status(), 201);
        let proposals: serde_json::Value = proposals.json().await.unwrap();
        assert_eq!(proposals["proposed_roles"], serde_json::json!(["review"]));

        let revoked = call(
            &served,
            &served.operator,
            reqwest::Method::DELETE,
            &format!("G/class-authorizations/{id}"),
            None,
        )
        .await;
        assert_eq!(revoked.status(), 200);
        let revoked: serde_json::Value = revoked.json().await.unwrap();
        assert_eq!(revoked["revoked"]["by"], "operator-007");
        let stored = served.registry.class_authorizations("G").unwrap();
        assert!(stored[0].revoked.is_some());

        for bad in [
            serde_json::json!({"kinds": [], "target_pattern": "*", "agents": ["*"], "expires_in_secs": 60}),
            serde_json::json!({"kinds": ["push"], "target_pattern": "*", "expires_in_secs": 60}),
            serde_json::json!({"kinds": ["push"], "target_pattern": "*", "agents": ["*"], "expires_in_secs": 0}),
            serde_json::json!({"kinds": ["push"], "target_pattern": "*", "agents": ["*"], "expires_in_secs": 60, "signer": "m"}),
        ] {
            let refused = call(
                &served,
                &served.operator,
                reqwest::Method::POST,
                "G/class-authorizations",
                Some(bad.clone()),
            )
            .await;
            assert!(refused.status().is_client_error(), "{bad}");
        }
        let denied = call(
            &served,
            &served.viewer,
            reqwest::Method::DELETE,
            &format!("G/class-authorizations/{id}"),
            None,
        )
        .await;
        assert_eq!(denied.status(), 403);
        let audit = served.registry.audit_records().unwrap();
        for action in ["class_authorization.created", "class_authorization.revoked"] {
            assert!(
                audit.iter().any(|record| record.action == action
                    && record.target == format!("{id} push origin:refs/heads/ai6/*")),
                "{action}"
            );
        }
    }
}
