//! Operator peer-pairing routes (`/v1/user/stations/pairing/*`) and Station relay channels
//! (`/v1/station/pairing/*`).
//!
//! Universal Exports holds no Station peer key or pairing desk: authorized `station.enroll`
//! requests target the named Station (or the active Headquarters Station when omitted) over the
//! Station-to-gateway long-poll channel. Invitation secrets and pairing PINs returned by
//! `invite` / `pin` or sent to `submit` never enter audit logs or Moneypenny's chat tools.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use ai6::{
    AuditRecord, ConfigScope, PairingAction, PairingAnswer, PairingInviteRequest, PairingRequest,
    PairingStatus, PairingSubmitRequest, UnexPairingLimits,
};
use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Extension, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header::CACHE_CONTROL};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{Notify, oneshot};

use crate::station_auth::StationCaller;
use crate::{ApiError, Gateway, bearer, resolve_user, resource_action_allowed};

/// Queued pairing requests waiting for the addressed Station, and callers waiting for answers.
#[derive(Default)]
pub(crate) struct StationPairing {
    state: std::sync::Mutex<Book>,
    queued: Notify,
}

#[derive(Default)]
struct Book {
    queue: VecDeque<PairingRequest>,
    waiting: HashMap<String, Waiting>,
}

struct Waiting {
    station: String,
    person: String,
    action: &'static str,
    delivered: bool,
    sender: oneshot::Sender<PairingAnswer>,
}

fn action_label(action: &PairingAction) -> &'static str {
    match action {
        PairingAction::Status => "status",
        PairingAction::Invite(_) => "invite",
        PairingAction::ShowPin => "pin.show",
        PairingAction::ClearPin => "pin.clear",
        PairingAction::SubmitCode(_) => "pin.submit",
        PairingAction::Device { .. } => "device.inspect",
        PairingAction::Approve { .. } => "device.approve",
        PairingAction::Deny { .. } => "device.deny",
    }
}

fn result_audit_target(action: &'static str, answer: &PairingAnswer) -> String {
    let id = &answer.id;
    let status = answer.status;
    if !(200..300).contains(&status) {
        return format!("id={id} {action} status={status} refused");
    }
    let Some(payload) = answer.payload.as_ref() else {
        return format!("id={id} {action} status={status}");
    };
    match action {
        "invite" => {
            if let Some(invitation) = payload.get("id").and_then(serde_json::Value::as_str) {
                format!("id={id} {action} status={status} invitation={invitation}")
            } else {
                format!("id={id} {action} status={status}")
            }
        }
        "device.inspect" | "device.approve" | "device.deny" => {
            if let Some(peer) = payload.get("id").and_then(serde_json::Value::as_str) {
                format!("id={id} {action} status={status} peer={peer}")
            } else {
                format!("id={id} {action} status={status}")
            }
        }
        _ => format!("id={id} {action} status={status}"),
    }
}

enum AskError {
    StationFull,
    PersonFull,
    Timeout,
}

/// Dropping the operator request, including cancellation, releases its queue slot.
struct Pending<'a> {
    pairing: &'a StationPairing,
    id: String,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        let mut book = self.pairing.book();
        book.waiting.remove(&self.id);
        book.queue.retain(|queued| queued.id != self.id);
    }
}

impl StationPairing {
    fn book(&self) -> std::sync::MutexGuard<'_, Book> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn ask(
        &self,
        request: PairingRequest,
        person_id: &str,
        limits: &UnexPairingLimits,
    ) -> Result<PairingAnswer, AskError> {
        let id = request.id.clone();
        let (sender, answered) = oneshot::channel();
        {
            let mut book = self.book();
            let station_waiting = book
                .waiting
                .values()
                .filter(|waiting| waiting.station == request.station)
                .count();
            if !limits.pending_per_station.allows(station_waiting + 1) {
                return Err(AskError::StationFull);
            }
            let person_waiting = book
                .waiting
                .values()
                .filter(|waiting| waiting.person == person_id)
                .count();
            if !limits.pending_per_person.allows(person_waiting + 1) {
                return Err(AskError::PersonFull);
            }
            book.waiting.insert(
                id.clone(),
                Waiting {
                    station: request.station.clone(),
                    person: person_id.to_owned(),
                    action: action_label(&request.action),
                    delivered: false,
                    sender,
                },
            );
            book.queue.push_back(request);
        }
        let _pending = Pending { pairing: self, id };
        self.queued.notify_waiters();
        match tokio::time::timeout(limits.wait.0, answered).await {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(_)) | Err(_) => Err(AskError::Timeout),
        }
    }

    async fn take(&self, station: &str, wait: Duration) -> Option<PairingRequest> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let notified = self.queued.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut book = self.book();
                if let Some(index) = book
                    .queue
                    .iter()
                    .position(|request| request.station == station)
                    && let Some(request) = book.queue.remove(index)
                    && let Some(waiting) = book.waiting.get_mut(&request.id)
                {
                    waiting.delivered = true;
                    return Some(request);
                }
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return None;
            }
        }
    }

    fn admits_answer(&self, answer: &PairingAnswer) -> Result<&'static str, ApiError> {
        let book = self.book();
        let waiting = book
            .waiting
            .get(&answer.id)
            .ok_or_else(ApiError::not_found)?;
        if waiting.station != answer.station_id || !waiting.delivered {
            return Err(ApiError::forbidden());
        }
        Ok(waiting.action)
    }

    fn answer(&self, answer: PairingAnswer) -> bool {
        self.book()
            .waiting
            .remove(&answer.id)
            .is_some_and(|entry| entry.sender.send(answer).is_ok())
    }
}

#[derive(Deserialize, Default)]
pub(crate) struct StationSelectQuery {
    station: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct InviteBody {
    station_id: Option<String>,
    uses: Option<u32>,
    valid_for: Option<String>,
    label: Option<String>,
    address: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct StationBody {
    station_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SubmitBody {
    #[serde(default)]
    station_id: Option<String>,
    #[serde(default)]
    slot: Option<u8>,
    pin: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeviceBody {
    station_id: Option<String>,
    code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ApproveBody {
    station_id: Option<String>,
    code: String,
    expected_peer_id: String,
}

async fn resolve_target(
    gateway: &Gateway,
    query_station: Option<&str>,
    body_station: Option<&str>,
) -> Result<String, ApiError> {
    let explicit = match (query_station, body_station) {
        (Some(left), Some(right)) if left != right => return Err(ApiError::bad_request()),
        (Some(station), _) | (None, Some(station)) => Some(station),
        (None, None) => None,
    };
    if let Some(station) = explicit {
        if !ConfigScope::is_plain(station) {
            return Err(ApiError::bad_request());
        }
        return Ok(station.to_owned());
    }
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let now = crate::unix_timestamp()?;
    let lease = tokio::task::spawn_blocking(move || registry.headquarters())
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    match lease {
        Some(lease) if lease.expires() > now => Ok(lease.station().to_owned()),
        _ => Err(ApiError::refused(
            StatusCode::SERVICE_UNAVAILABLE,
            "no Headquarters Station is active; name ?station=ID or start Headquarters".to_owned(),
        )),
    }
}

async fn write_audit(
    gateway: &Gateway,
    actor: String,
    station_id: &str,
    action: &str,
    target: &str,
) -> Result<(), ApiError> {
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let record = AuditRecord {
        id: format!("station-enroll-{}", uuid::Uuid::new_v4().simple()),
        actor,
        action: action.to_owned(),
        operation: String::new(),
        resource: Some(format!("station:{station_id}")),
        target: crate::roster::bounded(target, gateway.config.unex().text.roster_target_bytes),
        at: crate::unix_timestamp()?,
    };
    tokio::task::spawn_blocking(move || registry.record_audit(&record))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())
}

async fn ensure_station_fresh(gateway: &Gateway, station: &str) -> Result<(), ApiError> {
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let wanted = station.to_owned();
    let (known, fresh) = tokio::task::spawn_blocking(move || {
        let fresh_window = registry.limits().stations.gone_dark_after.0;
        let known = registry
            .stations(Duration::MAX)?
            .into_iter()
            .any(|entry| entry.station() == wanted);
        if !known {
            return Ok::<_, std::io::Error>((false, false));
        }
        let fresh = registry
            .stations(fresh_window)?
            .into_iter()
            .any(|entry| entry.station() == wanted);
        Ok((true, fresh))
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::internal())?;
    if !known {
        return Err(ApiError::refused(
            StatusCode::NOT_FOUND,
            format!("Station {station} is not in the Registry"),
        ));
    }
    if !fresh {
        return Err(ApiError::refused(
            StatusCode::CONFLICT,
            format!("Station {station} has not checked in recently"),
        ));
    }
    Ok(())
}

async fn authorize_enroll(
    gateway: &Gateway,
    headers: &HeaderMap,
    query_station: Option<&str>,
    body_station: Option<&str>,
    audit_target: &str,
) -> Result<(String, String), ApiError> {
    let person = resolve_user(gateway, bearer(headers)?).await?;
    let station_id = resolve_target(gateway, query_station, body_station).await?;
    let resource = format!("station:{station_id}");
    if !resource_action_allowed(gateway, person.clone(), resource.clone(), "station.enroll").await?
    {
        let _ = write_audit(
            gateway,
            crate::actor_of(&person),
            &station_id,
            "station.enroll.refused",
            audit_target,
        )
        .await;
        return Err(ApiError::refused(
            StatusCode::FORBIDDEN,
            format!("this needs station.enroll on {resource}"),
        ));
    }
    ensure_station_fresh(gateway, &station_id).await?;
    write_audit(
        gateway,
        crate::actor_of(&person),
        &station_id,
        "station.enroll",
        audit_target,
    )
    .await?;
    Ok((station_id, person.id))
}

fn no_store(response: impl IntoResponse) -> Response {
    let mut response = response.into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn relay(
    gateway: &Gateway,
    station_id: String,
    person_id: String,
    action: PairingAction,
) -> Result<Response, ApiError> {
    let limits = gateway.config.unex().pairing.clone();
    let status_only = matches!(&action, PairingAction::Status);
    let request = PairingRequest {
        id: uuid::Uuid::new_v4().to_string(),
        station: station_id,
        actor: Some(person_id.clone()),
        action,
    };
    let answer = match gateway.pairing.ask(request, &person_id, &limits).await {
        Ok(answer) => answer,
        Err(AskError::StationFull) => {
            return Ok((
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "error": "too many pairing requests are already waiting for this Station" })),
            )
                .into_response());
        }
        Err(AskError::PersonFull) => {
            return Ok((
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "error": "too many pairing requests are already waiting for this person" })),
            )
                .into_response());
        }
        Err(AskError::Timeout) => {
            return Ok((
                StatusCode::GATEWAY_TIMEOUT,
                Json(json!({ "error": "the Station did not answer the pairing request in time" })),
            )
                .into_response());
        }
    };
    // This route is also read by Moneypenny. Accept only the non-secret status fields
    // from the Station and keep its arbitrary error text off that surface.
    if status_only {
        let status = answer
            .payload
            .filter(|_| answer.status == 200)
            .and_then(|value| serde_json::from_value::<PairingStatus>(value).ok())
            .ok_or_else(|| {
                ApiError::refused(
                    StatusCode::BAD_GATEWAY,
                    "the Station returned an invalid pairing status".to_owned(),
                )
            })?;
        return Ok(no_store(Json(status)));
    }
    if answer.status == 204 {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let code = StatusCode::from_u16(answer.status).unwrap_or(StatusCode::BAD_GATEWAY);
    if code.is_success() {
        return Ok(no_store((
            code,
            Json(answer.payload.unwrap_or(serde_json::Value::Null)),
        )));
    }
    Ok((
        code,
        Json(json!({ "error": answer.error.unwrap_or_else(|| "pairing failed".to_owned()) })),
    )
        .into_response())
}

fn parse_optional_body<T: for<'de> Deserialize<'de> + Default>(
    body: &Bytes,
) -> Result<T, ApiError> {
    if body.iter().all(u8::is_ascii_whitespace) {
        Ok(T::default())
    } else {
        serde_json::from_slice(body).map_err(|_| ApiError::bad_request())
    }
}

fn valid_code(code: &str) -> Result<String, ApiError> {
    let trimmed = code.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.chars().any(|ch| ch.is_control() || ch == '/')
    {
        return Err(ApiError::bad_request());
    }
    Ok(trimmed.to_owned())
}

/// `GET /v1/user/stations/pairing`: non-secret pairing options, active PIN flag (no secret) and
/// waiting PIN slots for a Station (Headquarters when `?station=` is omitted).
pub(crate) async fn status(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(query): Query<StationSelectQuery>,
) -> Result<Response, ApiError> {
    let (station_id, person_id) = authorize_enroll(
        &gateway,
        &headers,
        query.station.as_deref(),
        None,
        "pairing.status",
    )
    .await?;
    relay(&gateway, station_id, person_id, PairingAction::Status).await
}

/// `POST /v1/user/stations/pairing/invite`: mints a new invitation secret and `ai6-join:` link.
pub(crate) async fn invite(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(query): Query<StationSelectQuery>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let body: InviteBody = parse_optional_body(&body)?;
    if let Some(valid_for) = body.valid_for.as_deref() {
        ai6::parse_pairing_duration(valid_for).map_err(|_| ApiError::bad_request())?;
    }
    if body.uses == Some(0) {
        return Err(ApiError::bad_request());
    }
    let audit_detail = format!(
        "pairing.invite uses={} valid_for={}",
        body.uses.unwrap_or(1),
        body.valid_for.as_deref().unwrap_or("1h")
    );
    let (station_id, person_id) = authorize_enroll(
        &gateway,
        &headers,
        query.station.as_deref(),
        body.station_id.as_deref(),
        &audit_detail,
    )
    .await?;
    relay(
        &gateway,
        station_id,
        person_id,
        PairingAction::Invite(PairingInviteRequest {
            uses: body.uses,
            valid_for: body.valid_for,
            label: body.label,
            address: body.address,
        }),
    )
    .await
}

/// `POST /v1/user/stations/pairing/pin`: shows a fresh pairing PIN on the Station.
pub(crate) async fn show_pin(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(query): Query<StationSelectQuery>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let body: StationBody = parse_optional_body(&body)?;
    let (station_id, person_id) = authorize_enroll(
        &gateway,
        &headers,
        query.station.as_deref(),
        body.station_id.as_deref(),
        "pairing.pin.show",
    )
    .await?;
    relay(&gateway, station_id, person_id, PairingAction::ShowPin).await
}

/// `DELETE /v1/user/stations/pairing/pin`: withdraws any shown pairing PIN on the Station.
pub(crate) async fn clear_pin(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(query): Query<StationSelectQuery>,
) -> Result<Response, ApiError> {
    let (station_id, person_id) = authorize_enroll(
        &gateway,
        &headers,
        query.station.as_deref(),
        None,
        "pairing.pin.clear",
    )
    .await?;
    relay(&gateway, station_id, person_id, PairingAction::ClearPin).await
}

/// `POST /v1/user/stations/pairing/submit`: submits a joiner-shown PIN and optional slot.
pub(crate) async fn submit(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(query): Query<StationSelectQuery>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let body: SubmitBody = serde_json::from_slice(&body).map_err(|_| ApiError::bad_request())?;
    if body.pin.trim().is_empty() {
        return Err(ApiError::bad_request());
    }
    let (station_id, person_id) = authorize_enroll(
        &gateway,
        &headers,
        query.station.as_deref(),
        body.station_id.as_deref(),
        "pairing.pin.submit",
    )
    .await?;
    relay(
        &gateway,
        station_id,
        person_id,
        PairingAction::SubmitCode(PairingSubmitRequest {
            slot: body.slot,
            pin: body.pin,
        }),
    )
    .await
}

/// `POST /v1/user/stations/pairing/devices/inspect`: inspects a pending device-flow joiner.
pub(crate) async fn device(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(query): Query<StationSelectQuery>,
    Json(body): Json<DeviceBody>,
) -> Result<Response, ApiError> {
    let code = valid_code(&body.code)?;
    let (station_id, person_id) = authorize_enroll(
        &gateway,
        &headers,
        query.station.as_deref(),
        body.station_id.as_deref(),
        "pairing.device.inspect",
    )
    .await?;
    relay(
        &gateway,
        station_id,
        person_id,
        PairingAction::Device { code },
    )
    .await
}

/// `POST /v1/user/stations/pairing/devices/approve`: approves a waiting device-flow joiner.
pub(crate) async fn approve(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(query): Query<StationSelectQuery>,
    Json(body): Json<ApproveBody>,
) -> Result<Response, ApiError> {
    let code = valid_code(&body.code)?;
    let expected_peer_id = body.expected_peer_id.trim();
    if expected_peer_id.is_empty()
        || expected_peer_id.len() > 256
        || expected_peer_id.chars().any(char::is_control)
    {
        return Err(ApiError::bad_request());
    }
    let expected_peer_id = expected_peer_id.to_owned();
    let (station_id, person_id) = authorize_enroll(
        &gateway,
        &headers,
        query.station.as_deref(),
        body.station_id.as_deref(),
        "pairing.device.approve",
    )
    .await?;
    relay(
        &gateway,
        station_id,
        person_id,
        PairingAction::Approve {
            code,
            expected_peer_id,
        },
    )
    .await
}

/// `POST /v1/user/stations/pairing/devices/deny`: denies a waiting device-flow joiner.
pub(crate) async fn deny(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(query): Query<StationSelectQuery>,
    Json(body): Json<DeviceBody>,
) -> Result<Response, ApiError> {
    let code = valid_code(&body.code)?;
    let (station_id, person_id) = authorize_enroll(
        &gateway,
        &headers,
        query.station.as_deref(),
        body.station_id.as_deref(),
        "pairing.device.deny",
    )
    .await?;
    relay(
        &gateway,
        station_id,
        person_id,
        PairingAction::Deny { code },
    )
    .await
}

#[derive(Deserialize)]
pub(crate) struct StationNextQuery {
    station: Option<String>,
    wait_ms: Option<u64>,
}

/// `GET /v1/station/pairing/next?station=&wait_ms=`: the oldest pairing request for `station`, or
/// `204` when none arrives within `wait_ms`.
pub(crate) async fn next(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Extension(caller): Extension<StationCaller>,
    Query(query): Query<StationNextQuery>,
) -> Result<Response, ApiError> {
    gateway
        .authenticate_station(bearer(&headers)?)
        .map_err(|_| ApiError::unauthorized())?;
    let station = query.station.ok_or_else(ApiError::bad_request)?;
    authorize_relay(&gateway, &caller, &station)?;
    let most = crate::moneypenny::gateway_limits(&gateway).max_wait.0;
    let wait = Duration::from_millis(query.wait_ms.unwrap_or_default()).min(most);
    let Some(request) = gateway.pairing.take(&station, wait).await else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    audit_relay(
        &gateway,
        &caller,
        &station,
        "station.enroll.deliver",
        &request.id,
    )
    .await?;
    Ok(no_store(Json(request)))
}

/// `POST /v1/station/pairing/{id}/result?station=`: delivers a Station's [`PairingAnswer`].
pub(crate) async fn result(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Extension(caller): Extension<StationCaller>,
    Path(id): Path<String>,
    Query(query): Query<StationSelectQuery>,
    body: Body,
) -> Result<StatusCode, ApiError> {
    gateway
        .authenticate_station(bearer(&headers)?)
        .map_err(|_| ApiError::unauthorized())?;
    let most = crate::moneypenny::gateway_limits(&gateway).source_answer_bytes;
    let bytes = axum::body::to_bytes(body, most.or_max())
        .await
        .map_err(|_| ApiError::payload_too_large())?;
    let answer: PairingAnswer =
        serde_json::from_slice(&bytes).map_err(|_| ApiError::bad_request())?;
    authorize_relay(&gateway, &caller, &answer.station_id)?;
    if id != answer.id
        || query
            .station
            .as_deref()
            .is_some_and(|claimed| claimed != answer.station_id)
    {
        return Err(ApiError::forbidden());
    }
    let action = gateway.pairing.admits_answer(&answer)?;
    let outcome = result_audit_target(action, &answer);
    audit_relay(
        &gateway,
        &caller,
        &answer.station_id,
        "station.enroll.result",
        &outcome,
    )
    .await?;
    if gateway.pairing.answer(answer) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found())
    }
}

fn authorize_relay(
    gateway: &Gateway,
    caller: &StationCaller,
    station: &str,
) -> Result<(), ApiError> {
    if *caller == StationCaller::Shared
        && gateway.station_auth.shared() != crate::SharedStationToken::Allowed
    {
        return Err(ApiError::unauthorized());
    }
    caller.admits(station)
}

async fn audit_relay(
    gateway: &Gateway,
    caller: &StationCaller,
    station: &str,
    action: &str,
    id: &str,
) -> Result<(), ApiError> {
    let actor = match caller {
        StationCaller::Station { id, .. } => format!("station:{id}"),
        StationCaller::Shared => "shared-station-token".to_owned(),
    };
    write_audit(gateway, actor, station, action, id).await
}
