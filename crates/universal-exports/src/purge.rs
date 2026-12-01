//! Deleting a settled Mission or Run, and everything the Registry keeps by it, as the person
//! who asked.
//!
//! The delete is checked against the person's action on the Mission's Operation (`mission.delete`
//! or `run.delete`, seeded only on the chief and `controller`), audited before anything is
//! removed, and then made in one step by the Registry, which refuses a Mission that is queued
//! or working, a Run that is live, and a record that moved on from the revision the caller
//! named. What went is written to the Operation's timeline afterwards; the audit log and the
//! timeline are never deleted.

use std::collections::BTreeMap;

use ai6::RetentionPolicy;
use ai6::directorates::registry::backend::RegistryBackend;
use ai6::directorates::registry::purge::{Due, PurgeError, Removed};
use ai6::{AuditRecord, TimelineEvent};
use ai6_diptel::OperationId;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::refused::{Refused, refused};
use crate::{
    ApiError, Gateway, actor_of, authorize_operation_action, bearer, named_mission, resolve_user,
    unix_timestamp,
};

/// What a delete route may be told: the revision of what the caller read.
#[derive(Debug, Deserialize)]
pub(crate) struct DeleteQuery {
    /// The `revision` the Mission's own route gave; the delete is refused with `409` when the
    /// record has moved on since.
    #[serde(default)]
    if_revision: Option<u64>,
}

/// What a delete answers.
#[derive(Debug, Serialize)]
pub(crate) struct Deleted {
    operation_id: String,
    mission_id: String,
    /// The Mission's handle, or the Run's.
    handle: Option<String>,
    /// The Run's ID, for a Run.
    #[serde(skip_serializing_if = "Option::is_none")]
    run_id: Option<String>,
    /// How many records of each kind went.
    removed: BTreeMap<String, u64>,
}

fn failure(error: PurgeError) -> Refused {
    match error {
        PurgeError::NotFound => refused(StatusCode::NOT_FOUND, error.to_string()),
        PurgeError::Unsettled(_) => refused(StatusCode::CONFLICT, error.to_string()),
        PurgeError::Changed { revision } => Refused {
            status: StatusCode::CONFLICT,
            body: serde_json::json!({"error": error.to_string(), "revision": revision}),
        },
        _ => Refused::from(ApiError::internal()),
    }
}

/// The audit entry that says a delete was asked for, written before the Registry is touched.
fn asked(
    person: &ai6::Person,
    action: &str,
    operation: &str,
    (resource, target): (String, String),
    at: f64,
) -> AuditRecord {
    AuditRecord {
        id: Uuid::new_v4().to_string(),
        actor: actor_of(person),
        action: action.to_owned(),
        operation: operation.to_owned(),
        target,
        resource: Some(resource),
        at,
    }
}

/// `DELETE /v1/user/operations/{operation_id}/missions/{mission_id}[?if_revision=N]`: deletes
/// a done or failed Mission with its Runs and everything else the Registry keeps by it, under
/// `mission.delete`. A queued or working Mission, or one with a live Run, is `409`.
pub(crate) async fn delete_mission(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, mission_id)): Path<(String, String)>,
    Query(query): Query<DeleteQuery>,
) -> Result<Json<Deleted>, Refused> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(&gateway, person.clone(), &operation, "mission.delete").await?;
    delete_one(
        &gateway,
        &person,
        &operation,
        &mission_id,
        query.if_revision,
    )
    .await
    .map(Json)
}

/// One Mission's answer in a batch.
#[derive(Debug, Serialize)]
pub(crate) struct Attempt {
    /// The Mission as the request named it.
    mission: String,
    /// What went, when it was deleted.
    #[serde(skip_serializing_if = "Option::is_none")]
    deleted: Option<Deleted>,
    /// Why it was not.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// The status the single route would have answered.
    status: u16,
}

/// What a batch delete asks for.
#[derive(Debug, Deserialize)]
pub(crate) struct DeleteMissions {
    /// The Missions, by UID or any handle they had.
    missions: Vec<String>,
}

/// `POST /v1/user/operations/{operation_id}/missions/delete` with `{"missions": [...]}`:
/// deletes each Mission as the single route does, under `mission.delete`, and answers one entry
/// per Mission; one that is refused does not stop the others. Each is audited on its own.
pub(crate) async fn delete_missions(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(operation_id): Path<String>,
    Json(request): Json<DeleteMissions>,
) -> Result<Json<Vec<Attempt>>, Refused> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(&gateway, person.clone(), &operation, "mission.delete").await?;
    let mut attempts = Vec::with_capacity(request.missions.len());
    for mission in request.missions {
        let attempt = match delete_one(&gateway, &person, &operation, &mission, None).await {
            Ok(deleted) => Attempt {
                mission,
                deleted: Some(deleted),
                error: None,
                status: 200,
            },
            Err(refusal) => Attempt {
                mission,
                deleted: None,
                error: refusal.body["error"].as_str().map(str::to_owned),
                status: refusal.status.as_u16(),
            },
        };
        attempts.push(attempt);
    }
    Ok(Json(attempts))
}

/// Deletes the Mission `mission_id` of `operation` for `person`, who holds `mission.delete`
/// there: audited first, then made, then written to the timeline.
async fn delete_one(
    gateway: &Gateway,
    person: &ai6::Person,
    operation: &OperationId,
    mission_id: &str,
    if_revision: Option<u64>,
) -> Result<Deleted, Refused> {
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let named = named_mission(gateway, mission_id).await?;
    let uid = named.mission_id.clone();
    let (store, wanted, scope) = (registry.clone(), uid.clone(), operation.to_string());
    let filed = tokio::task::spawn_blocking(move || store.filed_brief(&wanted))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::InvalidInput => ApiError::not_found(),
            _ => ApiError::internal(),
        })?;
    if filed.is_none_or(|filed| filed.brief.operation.as_deref() != Some(scope.as_str())) {
        return Err(refused(
            StatusCode::NOT_FOUND,
            "the Operation has no such Mission",
        ));
    }

    let audit = asked(
        person,
        "mission.delete",
        operation.as_str(),
        (format!("mission:{uid}"), uid.clone()),
        unix_timestamp()?,
    );
    let (store, record) = (registry.clone(), audit);
    tokio::task::spawn_blocking(move || store.record_audit(&record))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;

    let (store, target, revision) = (registry.clone(), uid.clone(), if_revision);
    let removed: Removed =
        tokio::task::spawn_blocking(move || store.delete_mission(&target, revision))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(failure)?;
    gateway.forget_mission(operation.as_str(), &uid).await;

    let event = TimelineEvent::new(
        "control",
        "delete.done",
        operation.to_string(),
        unix_timestamp()?,
    )
    .mission(uid.clone())
    .actor(person.id.clone())
    .detail("handle", named.handle.clone())
    .detail("removed", counts(&removed));
    let store = registry.clone();
    tokio::task::spawn_blocking(move || store.record_event(&event))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    Ok(Deleted {
        operation_id: operation.to_string(),
        mission_id: uid,
        handle: removed.handle.or(Some(named.handle)),
        run_id: None,
        removed: removed.counts,
    })
}

/// `DELETE /v1/user/runs/{run_id}[?if_revision=N]`: deletes an ended or lost Run (by its AI6
/// ID) with its final report, harness context and share of its Mission's usage, under
/// `run.delete` on the Run's Operation; its Mission stays. A live Run is `409`.
pub(crate) async fn delete_run(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
    Query(query): Query<DeleteQuery>,
) -> Result<Json<Deleted>, Refused> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let (store, wanted) = (registry.clone(), run_id.clone());
    let record = tokio::task::spawn_blocking(move || store.run(&wanted))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::InvalidInput => ApiError::not_found(),
            _ => ApiError::internal(),
        })?;
    // A Run no Operation owns is not found, whoever asks: nobody may delete it from here.
    let Some((record, operation)) = record.and_then(|record| {
        let operation = OperationId::new(record.operation.clone()?).ok()?;
        Some((record, operation))
    }) else {
        return Err(refused(
            StatusCode::NOT_FOUND,
            "the Registry has no such Run",
        ));
    };
    authorize_operation_action(&gateway, person.clone(), &operation, "run.delete").await?;

    let audit = asked(
        &person,
        "run.delete",
        operation.as_str(),
        (format!("mission:{}", record.mission_id), record.id.clone()),
        unix_timestamp()?,
    );
    let (store, entry) = (registry.clone(), audit);
    tokio::task::spawn_blocking(move || store.record_audit(&entry))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;

    let (store, target, revision) = (registry.clone(), record.id.clone(), query.if_revision);
    let removed = tokio::task::spawn_blocking(move || store.delete_run(&target, revision))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(failure)?;

    let event = TimelineEvent::new(
        "control",
        "run.delete.done",
        operation.to_string(),
        unix_timestamp()?,
    )
    .mission(record.mission_id.clone())
    .actor(person.id.clone())
    .detail("run", record.id.clone())
    .detail("removed", counts(&removed));
    let store = registry.clone();
    tokio::task::spawn_blocking(move || store.record_event(&event))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    Ok(Json(Deleted {
        operation_id: operation.to_string(),
        mission_id: record.mission_id,
        handle: removed.handle,
        run_id: Some(record.id),
        removed: removed.counts,
    }))
}

/// What went, as `kind=count` pairs for the timeline.
fn counts(removed: &Removed) -> String {
    removed
        .counts
        .iter()
        .map(|(kind, count)| format!("{kind}={count}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// What a retention purge by hand asks for.
#[derive(Debug, Deserialize)]
pub(crate) struct PurgeRequest {
    /// Only list what is due. The default: nothing is deleted unless the request says
    /// `"dry_run": false`.
    #[serde(default = "listing")]
    dry_run: bool,
}

fn listing() -> bool {
    true
}

/// What a retention purge answers.
#[derive(Debug, Serialize)]
pub(crate) struct Purged {
    operation_id: String,
    dry_run: bool,
    /// How long the Operation keeps a settled Mission, in seconds.
    kept_for_secs: u64,
    /// The Missions due, oldest first, at most the Operation's per-pass maximum.
    due: Vec<Due>,
    /// Whether more were due than the maximum lets one pass take.
    more: bool,
    /// What each delete answered; empty for a dry run.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    attempts: Vec<Attempt>,
}

/// The retention the Headquarters Station's check-in says `operation` has; none until it has
/// checked in.
fn retention_of(
    registry: &dyn RegistryBackend,
    operation: &str,
) -> std::io::Result<RetentionPolicy> {
    let Some(headquarters) = registry.headquarters()? else {
        return Ok(RetentionPolicy::default());
    };
    Ok(registry
        .stations(std::time::Duration::MAX)?
        .into_iter()
        .find(|station| station.station() == headquarters.station())
        .and_then(|station| {
            station
                .info()
                .get("operation_policies")?
                .get(operation)?
                .get("retention")
                .and_then(|policy| serde_json::from_value(policy.clone()).ok())
        })
        .unwrap_or_default())
}

/// `POST /v1/user/operations/{operation_id}/missions/purge` with `{"dry_run": false}`: lists the
/// Missions the Operation's retention makes due, and with `dry_run` false deletes them as the
/// Station's own pass would (at most the per-pass maximum), each audited on its own after one
/// record for the pass. Needs `mission.delete`; `409` when the Operation sets no retention.
pub(crate) async fn purge_missions(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(operation_id): Path<String>,
    Json(request): Json<PurgeRequest>,
) -> Result<Json<Purged>, Refused> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(&gateway, person.clone(), &operation, "mission.delete").await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let now = unix_timestamp()?;

    let (store, scope) = (registry.clone(), operation.to_string());
    let (kept, due, more) = tokio::task::spawn_blocking(move || {
        let policy = retention_of(store.as_ref(), &scope)?;
        let Some(kept) = policy.settled_missions else {
            return Ok(None);
        };
        let (due, more) = store.settled_before(&scope, now - kept.as_secs_f64(), policy.max_per_pass)?;
        Ok::<_, std::io::Error>(Some((kept, due, more)))
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::internal())?
    .ok_or_else(|| {
        refused(
            StatusCode::CONFLICT,
            "the Operation sets no retention, so nothing is due: set settled_missions in [operation.ID.retention]",
        )
    })?;

    let mut answer = Purged {
        operation_id: operation.to_string(),
        dry_run: request.dry_run,
        kept_for_secs: kept.as_secs(),
        due,
        more,
        attempts: Vec::new(),
    };
    if request.dry_run || answer.due.is_empty() {
        return Ok(Json(answer));
    }

    let audit = asked(
        &person,
        "retention.purge",
        operation.as_str(),
        (
            format!("operation:{operation}"),
            format!("{}={}", operation, answer.due.len()),
        ),
        now,
    );
    let store = registry.clone();
    tokio::task::spawn_blocking(move || store.record_audit(&audit))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    for due in &answer.due {
        let attempt = match delete_one(&gateway, &person, &operation, &due.mission_id, None).await {
            Ok(deleted) => Attempt {
                mission: due.mission_id.clone(),
                deleted: Some(deleted),
                error: None,
                status: 200,
            },
            Err(refusal) => Attempt {
                mission: due.mission_id.clone(),
                deleted: None,
                error: refusal.body["error"].as_str().map(str::to_owned),
                status: refusal.status.as_u16(),
            },
        };
        answer.attempts.push(attempt);
    }
    Ok(Json(answer))
}
