//! Sleepers, AI6's recurring tasks, over the gateway: what each does next and did last, and the
//! operator verbs to authorize, revoke and run one now.
//!
//! Reading needs `mission.read` on the Operation; every verb needs `mission.control` and is
//! audited, as disabling and enabling one is (`orders`). The definitions are the roster's; the
//! approvals, windows and Missions are the Registry's.

use ai6::directorates::registry::backend::*;
use ai6::{AuditRecord, RunNow, Sleeper};
use ai6_diptel::OperationId;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::orders::{SleeperState, audit, valid_name};
use crate::refused::{Refused, refused};
use crate::{ApiError, Gateway, authorize_operation_action, bearer, resolve_user, unix_timestamp};

/// The last window of a Sleeper that fired, and what became of its Mission.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LastWindow {
    /// The window's label: a scheduled one (`20261025T0300Z`), an event's (`event-…`) or one an
    /// operator ran by hand (`manual-…`).
    pub window: String,
    /// When its brief was queued, as Unix seconds.
    pub fired_at: Option<i64>,
    /// The Mission it made, by UID.
    pub mission_id: String,
    /// The Mission's handle.
    pub handle: String,
    /// The Mission's state in the Registry: `new`, `held`, `claimed`, `done` or `failed`.
    pub state: String,
    /// What the Registry filed as the outcome's reason, once it finished.
    pub reason: Option<String>,
}

/// One Sleeper as the Operation's roster and the Registry say it is.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SleeperView {
    /// Its name.
    pub name: String,
    /// What each brief is called.
    pub title: String,
    /// `schedule` or `event`.
    pub trigger: &'static str,
    /// The five cron fields, UTC; empty for an event order.
    pub schedule: String,
    /// The event it waits for (`source:PROVIDER:EVENT`), when it runs on one.
    pub on: Option<String>,
    /// The Agent that takes it, when always the same one.
    pub agent: Option<String>,
    /// The role it asks for, when no one Agent is named.
    pub role: Option<String>,
    /// The Stations its briefs are limited to; empty adds no limit.
    pub stations: Vec<String>,
    /// One standing Mission, each window a Run of it.
    pub standing: bool,
    /// Each window's Run resumes the last one's.
    pub resume: bool,
    /// Whether an operator has not stopped it (`false` while disabled).
    pub enabled: bool,
    /// `authorized` (this exact definition), `changed` (edited since it was) or `waiting`.
    pub authorization: &'static str,
    /// Who authorized it, while an approval stands.
    pub authorized_by: Option<String>,
    /// The next scheduled window, as Unix seconds; none for an event order.
    pub next_window: Option<i64>,
    /// The last window that fired, newest brief first.
    pub last: Option<LastWindow>,
    /// Why the latest scheduled window has not fired, when it has not.
    pub not_fired: Option<String>,
    /// Whether a run now is waiting for the Run in flight to be superseded.
    pub run_now_waiting: bool,
}

/// The Sleepers of one Operation.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SleeperList {
    /// The Operation.
    pub operation_id: String,
    /// Its Sleepers by name.
    pub sleepers: Vec<SleeperView>,
}

/// What a run now came to.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SleeperFired {
    /// The Operation.
    pub operation_id: String,
    /// The Sleeper's name.
    pub name: String,
    /// `fired` (its brief is queued) or `waiting` (the Run in flight is being superseded first).
    pub state: &'static str,
    /// The manual window's label.
    pub window: String,
}

/// The body of a run now.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FireRequest {
    /// End the standing Mission's Run in flight first.
    #[serde(default)]
    supersede: bool,
}

/// The Operation's Sleeper `name` and whether an open decision pauses its Mission.
async fn defined(
    gateway: &Gateway,
    operation: &OperationId,
    name: &str,
) -> Result<(Sleeper, bool), ApiError> {
    let source = gateway.roster.clone().ok_or_else(ApiError::unavailable)?;
    let key = operation.to_string();
    let snapshot = tokio::task::spawn_blocking(move || source.load(""))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::unavailable())?;
    let operation = snapshot
        .roster
        .operation(&key)
        .map_err(|_| ApiError::not_found())?;
    operation
        .sleepers
        .get(name)
        .cloned()
        .map(|sleeper| (sleeper, operation.green_ink.pause_lane()))
        .ok_or_else(ApiError::not_found)
}

/// `GET /v1/user/operations/{operation_id}/sleepers`: every Sleeper of the Operation, under
/// `mission.read`.
pub(crate) async fn list_sleepers(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(operation_id): Path<String>,
) -> Result<Json<SleeperList>, ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(&gateway, person, &operation, "mission.read").await?;
    let source = gateway.roster.clone().ok_or_else(ApiError::unavailable)?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let (key, now) = (operation.to_string(), unix_timestamp()? as i64);
    let sleepers = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<SleeperView>> {
        let snapshot = source.load("").map_err(std::io::Error::other)?;
        let Ok(operation) = snapshot.roster.operation(&key) else {
            return Ok(Vec::new());
        };
        let filed = registry.filed_briefs(&key, usize::MAX)?;
        let limits = registry.limits();
        operation
            .sleepers
            .iter()
            .map(|(name, sleeper)| {
                let approval = registry.sleeper_authorization(&key, name)?;
                let authorization = match &approval {
                    Some(approval) if approval.fingerprint == sleeper.fingerprint() => "authorized",
                    Some(_) => "changed",
                    None => "waiting",
                };
                let last = filed
                    .iter()
                    .filter(|filed| {
                        filed.brief.source == ai6::SLEEPER_BRIEF_SOURCE
                            && filed
                                .brief
                                .data
                                .sleeper
                                .as_ref()
                                .is_some_and(|origin| origin.name == *name)
                    })
                    .max_by_key(|filed| {
                        filed.brief.provenance.as_ref().map_or(0, |p| p.received_at)
                    })
                    .map(|filed| LastWindow {
                        window: ai6::window_of(&filed.brief).unwrap_or_default().to_owned(),
                        fired_at: filed.brief.provenance.as_ref().map(|p| p.received_at),
                        mission_id: filed.brief.key(),
                        handle: filed.brief.shown_handle(),
                        state: filed.state.clone(),
                        reason: filed
                            .outcome
                            .as_ref()
                            .and_then(ai6::MissionOutcome::reason)
                            .map(str::to_owned),
                    });
                let mark = approval.as_ref().and_then(|a| a.mark.as_ref());
                Ok(SleeperView {
                    name: name.clone(),
                    title: sleeper.title.clone(),
                    trigger: if sleeper.on.is_some() {
                        "event"
                    } else {
                        "schedule"
                    },
                    schedule: sleeper.schedule.clone(),
                    on: sleeper.on.clone(),
                    agent: sleeper.agent.clone(),
                    role: sleeper.role.clone(),
                    stations: sleeper.stations.clone(),
                    standing: sleeper.standing,
                    resume: sleeper.resume,
                    enabled: !approval.as_ref().is_some_and(|a| a.disabled),
                    authorization,
                    authorized_by: approval.as_ref().map(|a| a.authorized_by.clone()),
                    next_window: sleeper.next_window(now, &limits.sleepers),
                    last,
                    not_fired: mark
                        .filter(|mark| !mark.settled)
                        .and_then(|m| m.why.clone()),
                    run_now_waiting: approval.as_ref().is_some_and(|a| a.fire_request.is_some()),
                })
            })
            .collect()
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::internal())?;
    Ok(Json(SleeperList {
        operation_id: operation.to_string(),
        sleepers,
    }))
}

/// What the verbs share: the person, the Operation and its Registry, after `mission.control`.
async fn controlled(
    gateway: &Gateway,
    headers: &HeaderMap,
    operation_id: String,
    name: &str,
) -> Result<
    (
        ai6::Person,
        OperationId,
        std::sync::Arc<dyn RegistryBackend>,
    ),
    ApiError,
> {
    valid_name(name)?;
    let person = resolve_user(gateway, bearer(headers)?).await?;
    let operation = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(gateway, person.clone(), &operation, "mission.control").await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    Ok((person, operation, registry))
}

fn record(
    person: &ai6::Person,
    operation: &OperationId,
    action: &str,
    target: String,
    at: f64,
) -> AuditRecord {
    AuditRecord {
        id: Uuid::new_v4().to_string(),
        actor: crate::actor_of(person),
        action: action.to_owned(),
        operation: operation.to_string(),
        resource: None,
        target,
        at,
    }
}

/// `POST /v1/user/operations/{operation_id}/sleepers/{name}/authorize`: approves the Sleeper as
/// its roster defines it now, under `mission.control`; editing it later withdraws this.
pub(crate) async fn authorize_sleeper(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, name)): Path<(String, String)>,
) -> Result<Json<SleeperState>, Refused> {
    let (person, operation, registry) = controlled(&gateway, &headers, operation_id, &name).await?;
    let (sleeper, _) = defined(&gateway, &operation, &name).await?;
    let at = unix_timestamp()?;
    let (store, key, sleeper_name, by) = (
        registry.clone(),
        operation.to_string(),
        name.clone(),
        crate::actor_of(&person),
    );
    tokio::task::spawn_blocking(move || {
        store.authorize_sleeper(&key, &sleeper_name, &sleeper, &by, at as i64)
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|error| match error.kind() {
        std::io::ErrorKind::InvalidData | std::io::ErrorKind::InvalidInput => {
            ApiError::refused(StatusCode::UNPROCESSABLE_ENTITY, error.to_string())
        }
        _ => ApiError::internal(),
    })?;
    audit(
        registry,
        record(&person, &operation, "sleeper.authorize", name.clone(), at),
    )
    .await?;
    Ok(Json(SleeperState {
        operation_id: operation.to_string(),
        name,
        state: "authorized",
    }))
}

/// `POST /v1/user/operations/{operation_id}/sleepers/{name}/revoke`: withdraws the approval,
/// under `mission.control`; 404 when it had none.
pub(crate) async fn revoke_sleeper(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, name)): Path<(String, String)>,
) -> Result<Json<SleeperState>, Refused> {
    let (person, operation, registry) = controlled(&gateway, &headers, operation_id, &name).await?;
    let at = unix_timestamp()?;
    let (store, key, sleeper_name) = (registry.clone(), operation.to_string(), name.clone());
    let had = tokio::task::spawn_blocking(move || store.revoke_sleeper(&key, &sleeper_name))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    if !had {
        return Err(ApiError::not_found().into());
    }
    audit(
        registry,
        record(&person, &operation, "sleeper.revoke", name.clone(), at),
    )
    .await?;
    Ok(Json(SleeperState {
        operation_id: operation.to_string(),
        name,
        state: "revoked",
    }))
}

/// `POST /v1/user/operations/{operation_id}/sleepers/{name}/fire`, body `{"supersede": bool}`:
/// runs the Sleeper now, outside its schedule, under `mission.control`. Only its current
/// definition and only while authorized; a disabled one may be run by hand. A standing Sleeper
/// with a Run in flight is refused (409, naming its Mission) unless `supersede` is set, which
/// ends that Run first. An open green ink decision holds the Mission even with `supersede`.
pub(crate) async fn fire_sleeper(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, name)): Path<(String, String)>,
    request: Option<Json<FireRequest>>,
) -> Result<(StatusCode, Json<SleeperFired>), Refused> {
    let supersede = request.is_some_and(|Json(request)| request.supersede);
    let (person, operation, registry) = controlled(&gateway, &headers, operation_id, &name).await?;
    let (sleeper, pause_lane) = defined(&gateway, &operation, &name).await?;
    let at = unix_timestamp()?;
    let (store, key, sleeper_name, by) = (
        registry.clone(),
        operation.to_string(),
        name.clone(),
        crate::actor_of(&person),
    );
    let ran = tokio::task::spawn_blocking(move || {
        ai6::run_sleeper_now(
            store.as_ref(),
            (&key, &sleeper_name, &sleeper),
            (&by, at as i64, supersede),
            "universal-exports",
            pause_lane,
        )
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::internal())?;
    let (status, state, window) = match ran {
        RunNow::Fired(window) => (StatusCode::OK, "fired", window),
        RunNow::Requested(window) => (StatusCode::ACCEPTED, "waiting", window),
        RunNow::Refused(reason) => {
            return Err(refused(
                StatusCode::CONFLICT,
                format!("Sleeper {name} was not run: {reason}"),
            ));
        }
    };
    let target = if supersede {
        format!("{name} {window} supersede")
    } else {
        format!("{name} {window}")
    };
    audit(
        registry,
        record(&person, &operation, "sleeper.fire", target, at),
    )
    .await?;
    Ok((
        status,
        Json(SleeperFired {
            operation_id: operation.to_string(),
            name,
            state,
            window,
        }),
    ))
}
