//! Operator controls: typed Mission and Run actions, queued for the Station that holds
//! the Mission and reported back when it has acted.
//!
//! The gateway decides who may ask and which Station is asked; the Station decides whether
//! the Mission can take the control, because only it holds the Mission's book and lease.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use ai6::directorates::registry::backend::*;
use ai6::{AuditRecord, ControlRecord, StationSettings};
use ai6_diptel::{
    ControlAction, ControlId, MissionControl, MissionId, OperationId, RunId, control_frames,
};
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    ApiError, Gateway, GatewayError, authorize_operation_action, bearer, resolve_user,
    unix_timestamp,
};

/// The Mission states a Station may report after a control.
const MISSION_STATES: [&str; 12] = [
    "queued",
    "working",
    "blocked",
    "stalled",
    "parked",
    "quarantined",
    "held",
    "verifying",
    "done",
    "failed",
    "blown",
    "abandoned",
];

/// One operator control and what became of it.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ControlStatus {
    /// Identity of this control, also the key of its status route.
    pub control_id: String,
    /// The Operation the requester was authorized for.
    pub operation_id: String,
    /// The Mission the control acts on.
    pub mission_id: String,
    /// The Run expected to be the Mission's current one, when known.
    pub run_id: Option<String>,
    /// `cancel`, `retry`, `resume` or `interrupt`.
    pub action: String,
    /// The Agent a retry is given to, when one was named.
    pub agent: Option<String>,
    /// The Station asked to act.
    pub station_id: String,
    /// `queued`, `delivered` (the Station took it), `applied`, `rejected` or `expired`.
    pub status: String,
    /// The Mission's state the Station reported afterwards.
    pub state: Option<String>,
    /// Why the Station rejected the control, in AI6's own words.
    pub reason: Option<String>,
    /// The person who asked.
    pub requested_by: String,
    /// When the control was asked for, as Unix seconds.
    pub requested_at: f64,
    /// When the control was applied, rejected or expired, as Unix seconds.
    pub finished_at: Option<f64>,
    /// When it expires if no Station has acted by then: `requested_at` plus `[controls] ttl`.
    pub expires_at: f64,
    /// When the Station asked to act last checked in, as Unix seconds; `None` for a settled
    /// control or a Station the Registry has no check-in for.
    pub station_seen: Option<f64>,
    /// How many controls queued before this one wait for the same Station; 0 once delivered.
    pub queued_ahead: usize,
}

impl ControlStatus {
    fn is_open(&self) -> bool {
        matches!(self.status.as_str(), "queued" | "delivered")
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct IdempotencyKey {
    actor: String,
    operation: String,
    mission: String,
    key: String,
}

/// What two requests with the same idempotency key must agree on.
#[derive(Clone, PartialEq, Eq)]
struct Asked {
    action: ControlAction,
    agent: Option<String>,
    message: Option<String>,
    run: Option<String>,
}

struct Entry {
    status: ControlStatus,
    control: MissionControl,
    asked: Asked,
    key: IdempotencyKey,
    created: Instant,
}

/// The gateway's bounded memory of controls: one queue per Station, plus every control's status.
pub(crate) struct ControlBook {
    /// `[controls]`: controls retained for status reads and idempotent replays (the oldest
    /// finished go first), controls waiting for one Station before new ones are refused, and how
    /// long a control no Station finished is open before it expires.
    limits: ai6::ControlLimits,
    entries: HashMap<String, Entry>,
    order: VecDeque<String>,
    pending: HashMap<String, VecDeque<String>>,
    keys: HashMap<IdempotencyKey, String>,
    /// Whether the open controls of the Registry have been read into the book.
    loaded: bool,
}

impl Default for ControlBook {
    fn default() -> Self {
        Self::new(ai6::ControlLimits::default())
    }
}

impl ControlBook {
    pub(crate) fn new(limits: ai6::ControlLimits) -> Self {
        Self {
            limits,
            entries: HashMap::new(),
            order: VecDeque::new(),
            pending: HashMap::new(),
            keys: HashMap::new(),
            loaded: false,
        }
    }

    /// The stored form of control `id`.
    fn record(&self, id: &str) -> Option<ControlRecord> {
        let entry = self.entries.get(id)?;
        let status = &entry.status;
        Some(ControlRecord {
            control_id: status.control_id.clone(),
            operation: status.operation_id.clone(),
            mission: status.mission_id.clone(),
            run: status.run_id.clone(),
            asked_run: entry.asked.run.clone(),
            action: status.action.clone(),
            agent: entry.asked.agent.clone(),
            message: entry.asked.message.clone(),
            station: status.station_id.clone(),
            status: status.status.clone(),
            state: status.state.clone(),
            reason: status.reason.clone(),
            requested_by: status.requested_by.clone(),
            requested_at: status.requested_at,
            finished_at: status.finished_at,
            idempotency_key: entry.key.key.clone(),
            actor: entry.key.actor.clone(),
        })
    }

    /// Takes up the controls the Registry holds open, as a restarted gateway does; each keeps
    /// the time it has already waited.
    fn load(&mut self, records: Vec<ControlRecord>, wall: f64) -> Result<(), String> {
        for record in records {
            let entry = entry_of(record, wall, self.limits.ttl.0)?;
            let id = entry.status.control_id.clone();
            if self.entries.contains_key(&id) {
                continue;
            }
            self.keys.insert(entry.key.clone(), id.clone());
            self.order.push_back(id.clone());
            if entry.status.status == "queued" {
                self.pending
                    .entry(entry.status.station_id.clone())
                    .or_default()
                    .push_back(id.clone());
            }
            self.entries.insert(id, entry);
        }
        self.loaded = true;
        Ok(())
    }

    /// Takes a control back out, as when it could not be stored.
    fn remove(&mut self, id: &str) {
        if let Some(entry) = self.entries.remove(id) {
            self.keys.remove(&entry.key);
        }
        self.order.retain(|known| known != id);
        for queue in self.pending.values_mut() {
            queue.retain(|known| known != id);
        }
    }

    /// Puts a control that could not be stored as delivered back at the head of its queue.
    fn undeliver(&mut self, id: &str) {
        if let Some(entry) = self.entries.get_mut(id) {
            entry.status.status = "queued".to_owned();
            let station = entry.status.station_id.clone();
            self.pending
                .entry(station)
                .or_default()
                .push_front(id.to_owned());
        }
    }

    /// Restores what a report that could not be stored had changed.
    fn restore(&mut self, before: ControlStatus) {
        let id = before.control_id.clone();
        let queued = before.status == "queued";
        let station = before.station_id.clone();
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.status = before;
        }
        if queued {
            self.pending.entry(station).or_default().push_front(id);
        }
    }

    /// Marks controls no Station finished in time as expired.
    fn expire(&mut self, now: Instant, wall: f64) -> Vec<ControlRecord> {
        let mut expired = Vec::new();
        for entry in self.entries.values_mut() {
            if entry.status.is_open() && now.duration_since(entry.created) > self.limits.ttl.0 {
                entry.status.status = "expired".to_owned();
                entry.status.finished_at = Some(wall);
                expired.push(entry.status.control_id.clone());
            }
        }
        for queue in self.pending.values_mut() {
            queue.retain(|id| {
                self.entries
                    .get(id)
                    .is_some_and(|entry| entry.status.status == "queued")
            });
        }
        expired.iter().filter_map(|id| self.record(id)).collect()
    }

    /// Forgets the oldest finished control; `false` when every control is still open.
    fn forget_finished(&mut self) -> bool {
        let finished = self.order.iter().position(|id| {
            self.entries
                .get(id)
                .is_none_or(|entry| !entry.status.is_open())
        });
        let Some(index) = finished else {
            return false;
        };
        if let Some(id) = self.order.remove(index)
            && let Some(old) = self.entries.remove(&id)
        {
            self.keys.remove(&old.key);
        }
        true
    }

    fn insert(&mut self, entry: Entry) -> Result<ControlStatus, GatewayError> {
        let station = entry.status.station_id.clone();
        if self
            .pending
            .get(&station)
            .is_some_and(|queue| !self.limits.pending_per_station.allows(queue.len() + 1))
        {
            return Err(GatewayError::Backpressure);
        }
        while !self.limits.controls.allows(self.entries.len() + 1) {
            if !self.forget_finished() {
                return Err(GatewayError::Backpressure);
            }
        }
        let id = entry.status.control_id.clone();
        let status = entry.status.clone();
        self.keys.insert(entry.key.clone(), id.clone());
        self.order.push_back(id.clone());
        self.pending
            .entry(station)
            .or_default()
            .push_back(id.clone());
        self.entries.insert(id, entry);
        Ok(status)
    }

    /// Keeps a control the gateway settled itself, for status reads and replays; no Station is
    /// asked.
    fn settled(&mut self, entry: Entry) {
        while !self.limits.controls.allows(self.entries.len() + 1) && self.forget_finished() {}
        let id = entry.status.control_id.clone();
        self.keys.insert(entry.key.clone(), id.clone());
        self.order.push_back(id.clone());
        self.entries.insert(id, entry);
    }

    /// Queues again the controls handed to `station` that it never reported on, as when it
    /// restarted after taking them; each goes ahead of the ones still waiting.
    fn redeliver(&mut self, station: &str) -> Vec<ControlRecord> {
        let mut back: Vec<&String> = self
            .order
            .iter()
            .filter(|id| {
                self.entries.get(*id).is_some_and(|entry| {
                    entry.status.station_id == station && entry.status.status == "delivered"
                })
            })
            .collect();
        back.reverse();
        let back: Vec<String> = back.into_iter().cloned().collect();
        let mut records = Vec::new();
        for id in back {
            if let Some(entry) = self.entries.get_mut(&id) {
                entry.status.status = "queued".to_owned();
            }
            records.extend(self.record(&id));
            self.pending
                .entry(station.to_owned())
                .or_default()
                .push_front(id);
        }
        records
    }

    /// Hands the oldest queued control for `station` over and marks it delivered.
    fn take(&mut self, station: &str) -> Option<MissionControl> {
        let queue = self.pending.get_mut(station)?;
        while let Some(id) = queue.pop_front() {
            if let Some(entry) = self.entries.get_mut(&id)
                && entry.status.status == "queued"
            {
                entry.status.status = "delivered".to_owned();
                return Some(entry.control.clone());
            }
        }
        None
    }

    fn finish(
        &mut self,
        control_id: &str,
        station: &str,
        report: &ControlReport,
        wall: f64,
    ) -> Result<ControlStatus, GatewayError> {
        let entry = self
            .entries
            .get_mut(control_id)
            .ok_or(GatewayError::NotFound)?;
        if entry.status.station_id != station {
            return Err(GatewayError::Forbidden);
        }
        if !entry.status.is_open() {
            return Err(GatewayError::Conflict);
        }
        entry.status.status = report.outcome.clone();
        entry.status.state = report.state.clone();
        entry.status.reason = report.reason.clone();
        entry.status.finished_at = Some(wall);
        if let Some(queue) = self.pending.get_mut(station) {
            queue.retain(|id| id != control_id);
        }
        Ok(entry.status.clone())
    }
}

impl Gateway {
    fn with_controls<T>(&self, act: impl FnOnce(&mut ControlBook) -> T) -> Result<T, ApiError> {
        let now = Instant::now();
        let wall = unix_timestamp()?;
        let mut book = self.controls.lock().map_err(|_| ApiError::internal())?;
        if !book.loaded
            && let Some(registry) = &self.registry
        {
            let opened = registry
                .forget_controls(wall - self.config.unex().controls.ttl.0.as_secs_f64())
                .and_then(|_| registry.all_open_controls())
                .map_err(|error| error.to_string())
                .and_then(|records| book.load(records, wall));
            if let Err(error) = opened {
                eprintln!("ai6: the queued controls could not be read from the Registry: {error}");
                return Err(store_unavailable());
            }
        }
        // A control that expired stays open in the Registry if this write fails; it expires again
        // when the gateway next reads it.
        for record in book.expire(now, wall) {
            self.keep_control(&record);
        }
        Ok(act(&mut book))
    }

    /// Writes `record` to the Registry, when the gateway has one.
    fn store_control(&self, record: Option<ControlRecord>) -> Result<(), ApiError> {
        let (Some(registry), Some(record)) = (&self.registry, record) else {
            return Ok(());
        };
        registry.put_control(&record).map_err(|error| {
            eprintln!(
                "ai6: control {} could not be stored in the Registry: {error}",
                record.control_id
            );
            store_unavailable()
        })
    }

    /// As `store_control`, for a change the next read repeats if it is lost.
    fn keep_control(&self, record: &ControlRecord) {
        if let Some(registry) = &self.registry
            && let Err(error) = registry.put_control(record)
        {
            eprintln!(
                "ai6: control {} could not be stored in the Registry: {error}",
                record.control_id
            );
        }
    }

    /// Waits up to `wait` for a control queued for `station`, and hands it over.
    pub(crate) async fn next_control(
        &self,
        station: &str,
        wait: Duration,
        fresh: bool,
    ) -> Result<Option<MissionControl>, ApiError> {
        if fresh {
            for record in self.with_controls(|book| book.redeliver(station))? {
                self.keep_control(&record);
            }
        }
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let notified = self.control_ready.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(control) = self.with_controls(|book| book.take(station))? {
                let id = control.control_id().to_string();
                let record = self.with_controls(|book| book.record(&id))?;
                if let Err(error) = self.store_control(record) {
                    self.with_controls(|book| book.undeliver(&id))?;
                    return Err(error);
                }
                return Ok(Some(control));
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return Ok(None);
            }
        }
    }
}

/// The body of `POST /v1/user/operations/{operation_id}/missions/{mission_id}/actions`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ControlRequest {
    action: String,
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    run_id: Option<String>,
    /// The Station to ask, whether or not it holds the Mission's claim: for the entries of its
    /// own queue (`drop`, `reload`).
    #[serde(default)]
    station: Option<String>,
    idempotency_key: String,
}

/// Where a control goes: the Station holding the Mission, and its current Run.
struct Target {
    station: String,
    run: Option<String>,
}

/// Where a control for a Mission goes.
enum Routing {
    To(Target),
    /// Nothing in the Registry or on the board knows the Mission.
    Unknown,
    /// The Mission is known, but no Station that could act on it is checking in.
    NoStation,
    /// As `NoStation`, and its brief is filed in this state: it has already ended.
    Ended(String),
}

/// The Station that should act on a Mission: the one holding its latest Run record, else
/// the one holding its brief's lease, else the Headquarters Station. A Station that has gone
/// dark is passed over. The Mission is known only when something names `operation` as its
/// Operation (a Run record, its lease, its brief in any state, or the board: `on_board`) and
/// nothing names another; otherwise it is unknown, so nothing about a Mission of another
/// Operation is routed to, counted or told.
fn control_target(
    registry: &dyn RegistryBackend,
    operation: &str,
    mission_id: &str,
    on_board: bool,
    action: ControlAction,
) -> std::io::Result<Routing> {
    let live = registry
        .stations(registry.limits().stations.gone_dark_after.0)?
        .into_iter()
        .map(|record| record.station().to_owned())
        .collect::<Vec<_>>();
    let records: Vec<_> = match registry.runs() {
        Ok(runs) => runs
            .into_iter()
            .filter(|record| record.mission_id == mission_id)
            .collect(),
        // A cancel ends work and starts none, so it must not depend on the record that wedged
        // the Mission; it goes by the brief's claim.
        Err(error) if action == ControlAction::Cancel => {
            eprintln!(
                "ai6: cancel of Mission {mission_id:?}: Run records unreadable ({error}); routed by its claim"
            );
            Vec::new()
        }
        Err(error) => return Err(error),
    };
    let leased = registry.leases()?.into_iter().find(|lease| {
        lease
            .meta()
            .get("mission_id")
            .and_then(serde_json::Value::as_str)
            == Some(mission_id)
    });
    let leased_for = leased.as_ref().and_then(|lease| {
        lease
            .meta()
            .get("operation")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    });
    // A brief's key is its Mission ID; one a Mission ID cannot name has none.
    let filed = registry.filed_brief(mission_id).ok().flatten();
    let named: Vec<&str> = records
        .iter()
        .filter_map(|record| record.operation.as_deref())
        .chain(leased_for.as_deref())
        .chain(
            filed
                .as_ref()
                .and_then(|filed| filed.brief.operation.as_deref()),
        )
        .collect();
    if !(on_board || named.contains(&operation)) || named.iter().any(|named| *named != operation) {
        return Ok(Routing::Unknown);
    }
    let latest = records.into_iter().max_by(|left, right| {
        left.number
            .cmp(&right.number)
            .then(left.lease_expires.total_cmp(&right.lease_expires))
    });
    let run = latest
        .as_ref()
        .and_then(|record| record.provider_id.clone());
    if let Some(record) = &latest
        && live.contains(&record.station)
    {
        return Ok(Routing::To(Target {
            station: record.station.clone(),
            run,
        }));
    }
    if let Some(lease) = &leased
        && live.iter().any(|station| station == lease.station())
    {
        return Ok(Routing::To(Target {
            station: lease.station().to_owned(),
            run,
        }));
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64());
    let nobody = match filed {
        Some(filed) if matches!(filed.state.as_str(), "done" | "failed") => {
            Routing::Ended(filed.state)
        }
        _ => Routing::NoStation,
    };
    Ok(registry
        .headquarters()?
        .filter(|lease| lease.expires() > now && live.iter().any(|s| s == lease.station()))
        .map_or(nobody, |lease| {
            Routing::To(Target {
                station: lease.station().to_owned(),
                run,
            })
        }))
}

/// Records a cancel of the claimed brief whose lease names `mission`; a Mission no lease names
/// has nothing to settle.
fn note_cancel(registry: &dyn RegistryBackend, mission: &str, at: f64) -> std::io::Result<()> {
    let leased = registry.leases()?.into_iter().find(|lease| {
        lease
            .meta()
            .get("mission_id")
            .and_then(serde_json::Value::as_str)
            == Some(mission)
    });
    if let Some(lease) = leased {
        registry.request_cancel(lease.key(), at)?;
    }
    Ok(())
}

fn audit_action(action: ControlAction) -> &'static str {
    match action {
        ControlAction::Cancel => "mission.cancel",
        ControlAction::Retry => "mission.retry",
        ControlAction::Resume => "mission.resume",
        ControlAction::Interrupt => "run.interrupt",
        ControlAction::Drop => "station.queue.drop",
        ControlAction::Reload => "station.queue.reload",
        _ => "mission.control",
    }
}

fn valid_key(key: &str, limit: ai6::Limit) -> bool {
    !key.trim().is_empty() && limit.allows(key.len()) && !key.contains(char::is_control)
}

pub(crate) async fn request_control(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, mission_id)): Path<(String, String)>,
    Json(request): Json<ControlRequest>,
) -> Result<(StatusCode, Json<ControlStatus>), ApiError> {
    let mission_id = crate::mission_key(&gateway, &mission_id).await?;
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    let mission = MissionId::new(mission_id).map_err(|_| ApiError::bad_request())?;
    let action = ControlAction::parse(&request.action).ok_or_else(ApiError::bad_request)?;
    if !valid_key(
        &request.idempotency_key,
        gateway.config.unex().controls.idempotency_key_bytes,
    ) || (request.agent.is_some() && action != ControlAction::Retry)
        || (request.message.is_some() && action != ControlAction::Resume)
        || (request.station.is_some()
            && !matches!(action, ControlAction::Drop | ControlAction::Reload))
        || request
            .station
            .as_deref()
            .is_some_and(|station| StationSettings::try_new(station.to_owned(), 1).is_err())
    {
        return Err(ApiError::bad_request());
    }
    let expected_run = request
        .run_id
        .clone()
        .map(RunId::new)
        .transpose()
        .map_err(|_| ApiError::bad_request())?;
    let asked = Asked {
        action,
        agent: request.agent.clone(),
        message: request.message.clone(),
        run: request.run_id.clone(),
    };
    authorize_operation_action(&gateway, person.clone(), &operation, "mission.control").await?;
    let key = IdempotencyKey {
        actor: crate::actor_of(&person),
        operation: operation.to_string(),
        mission: mission.to_string(),
        key: request.idempotency_key.clone(),
    };
    let replay = gateway.with_controls(|book| {
        book.keys
            .get(&key)
            .and_then(|id| book.entries.get(id))
            .map(|entry| (entry.asked == asked).then(|| entry.status.clone()))
    })?;
    match replay {
        Some(Some(status)) => return Ok((StatusCode::OK, Json(status))),
        Some(None) => return Err(ApiError::from(GatewayError::Conflict)),
        None => {}
    }
    // A Mission no Station has taken yet is withdrawn from the queue in its place.
    if action == ControlAction::Cancel
        && let crate::held::Withdrawal::Done(withdrawn) =
            crate::held::withdraw_queued(&gateway, &person, &operation, mission.as_str(), None)
                .await?
    {
        let control_id =
            ControlId::new(Uuid::new_v4().to_string()).map_err(|_| ApiError::internal())?;
        let status = ControlStatus {
            control_id: control_id.to_string(),
            operation_id: operation.to_string(),
            mission_id: mission.to_string(),
            run_id: None,
            action: action.as_str().to_owned(),
            agent: None,
            station_id: String::new(),
            status: "applied".to_owned(),
            state: Some("failed".to_owned()),
            reason: Some(withdrawn.reason),
            requested_by: person.id.clone(),
            requested_at: withdrawn.at,
            finished_at: Some(withdrawn.at),
            expires_at: withdrawn.at,
            station_seen: None,
            queued_ahead: 0,
        };
        let entry = Entry {
            status: status.clone(),
            control: MissionControl::new(control_id, operation.clone(), mission.clone(), action),
            asked,
            key,
            created: Instant::now(),
        };
        let id = status_id(&entry);
        gateway.with_controls(|book| book.settled(entry))?;
        if let Some(record) = gateway.with_controls(|book| book.record(&id))? {
            gateway.keep_control(&record);
        }
        return Ok((StatusCode::ACCEPTED, Json(status)));
    }
    let on_board = {
        let inner = gateway.inner.lock().await;
        let elsewhere = inner
            .runs
            .values()
            .any(|run| run.mission_id == mission && run.operation_id != operation);
        if elsewhere {
            return Err(ApiError::not_found());
        }
        inner.runs.values().any(|run| run.mission_id == mission)
            || inner
                .missions
                .contains_key(&(operation.clone(), mission.clone()))
    };
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let lookup = registry.clone();
    let (wanted_operation, wanted) = (operation.to_string(), mission.to_string());
    let named = request.station.clone();
    let routing = tokio::task::spawn_blocking(move || match named {
        Some(station) => {
            let known = lookup
                .stations(std::time::Duration::MAX)?
                .iter()
                .any(|record| record.station() == station);
            Ok(if known {
                Routing::To(Target { station, run: None })
            } else {
                Routing::Unknown
            })
        }
        None => control_target(
            lookup.as_ref(),
            &wanted_operation,
            &wanted,
            on_board,
            action,
        ),
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::internal())?;
    // Refused before anything is audited or queued.
    let target = match routing {
        Routing::To(target) => target,
        Routing::Unknown => return Err(ApiError::not_found()),
        // Nothing runs it and nothing can: the cancel is what the Registry already says.
        Routing::Ended(ended) if action == ControlAction::Cancel => {
            let at = unix_timestamp()?;
            let control_id =
                ControlId::new(Uuid::new_v4().to_string()).map_err(|_| ApiError::internal())?;
            let audit = AuditRecord {
                id: Uuid::new_v4().to_string(),
                actor: crate::actor_of(&person),
                action: audit_action(action).to_owned(),
                operation: operation.to_string(),
                resource: None,
                target: mission.to_string(),
                at,
            };
            tokio::task::spawn_blocking(move || registry.record_audit(&audit))
                .await
                .map_err(|_| ApiError::internal())?
                .map_err(|_| ApiError::internal())?;
            let status = ControlStatus {
                control_id: control_id.to_string(),
                operation_id: operation.to_string(),
                mission_id: mission.to_string(),
                run_id: None,
                action: action.as_str().to_owned(),
                agent: None,
                station_id: String::new(),
                status: "applied".to_owned(),
                state: Some(ended),
                reason: Some("the Mission had already ended".to_owned()),
                requested_by: person.id.clone(),
                requested_at: at,
                finished_at: Some(at),
                expires_at: at,
                station_seen: None,
                queued_ahead: 0,
            };
            let entry = Entry {
                status: status.clone(),
                control: MissionControl::new(
                    control_id,
                    operation.clone(),
                    mission.clone(),
                    action,
                ),
                asked,
                key,
                created: Instant::now(),
            };
            let id = status_id(&entry);
            gateway.with_controls(|book| book.settled(entry))?;
            if let Some(record) = gateway.with_controls(|book| book.record(&id))? {
                gateway.keep_control(&record);
            }
            crate::timeline::record_control(&gateway, &status).await;
            return Ok((StatusCode::ACCEPTED, Json(status)));
        }
        Routing::NoStation | Routing::Ended(_) => return Err(no_station()),
    };
    let run = match (expected_run, &target.run) {
        (Some(expected), Some(current)) if expected.as_str() != current => {
            return Err(ApiError::from(GatewayError::Conflict));
        }
        (Some(expected), _) => Some(expected),
        (None, Some(current)) => RunId::new(current.clone()).ok(),
        (None, None) => None,
    };
    let control_id =
        ControlId::new(Uuid::new_v4().to_string()).map_err(|_| ApiError::internal())?;
    let mut control = MissionControl::new(
        control_id.clone(),
        operation.clone(),
        mission.clone(),
        action,
    );
    if let Some(run) = &run {
        control = control.with_run(run.clone());
    }
    if let Some(agent) = &request.agent {
        control = control
            .with_agent(agent.clone())
            .map_err(|_| ApiError::bad_request())?;
    }
    if let Some(message) = &request.message {
        control = control
            .with_message(message.clone())
            .map_err(|_| ApiError::bad_request())?;
    }
    let requested_at = unix_timestamp()?;
    let audit = AuditRecord {
        id: Uuid::new_v4().to_string(),
        actor: crate::actor_of(&person),
        action: audit_action(action).to_owned(),
        operation: operation.to_string(),
        resource: None,
        target: mission.to_string(),
        at: requested_at,
    };
    let cancelled = (action == ControlAction::Cancel).then(|| mission.to_string());
    tokio::task::spawn_blocking(move || {
        registry.record_audit(&audit)?;
        // The time a cancel was first asked lets Headquarters settle the brief should its
        // Station never confirm.
        if let Some(mission) = cancelled {
            note_cancel(registry.as_ref(), &mission, requested_at)?;
        }
        Ok::<_, std::io::Error>(())
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::internal())?;
    let status = ControlStatus {
        control_id: control_id.to_string(),
        operation_id: operation.to_string(),
        mission_id: mission.to_string(),
        run_id: run.map(|run| run.to_string()),
        action: action.as_str().to_owned(),
        agent: request.agent,
        station_id: target.station,
        status: "queued".to_owned(),
        state: None,
        reason: None,
        requested_by: person.id,
        requested_at,
        finished_at: None,
        expires_at: requested_at + gateway.config.unex().controls.ttl.0.as_secs_f64(),
        station_seen: None,
        queued_ahead: 0,
    };
    let entry = Entry {
        status,
        control,
        asked,
        key,
        created: Instant::now(),
    };
    let id = status_id(&entry);
    let status = gateway
        .with_controls(|book| book.insert(entry))?
        .map_err(ApiError::from)?;
    let record = gateway.with_controls(|book| book.record(&id))?;
    if let Err(error) = gateway.store_control(record) {
        gateway.with_controls(|book| book.remove(&id))?;
        return Err(error);
    }
    gateway.control_ready.notify_waiters();
    Ok((StatusCode::ACCEPTED, Json(gateway.describe(status).await?)))
}

pub(crate) async fn control_status(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, mission_id, control_id)): Path<(String, String, String)>,
) -> Result<Json<ControlStatus>, ApiError> {
    let mission_id = crate::mission_key(&gateway, &mission_id).await?;
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(&gateway, person, &operation, "mission.read").await?;
    let status = gateway
        .with_controls(|book| {
            book.entries
                .get(&control_id)
                .map(|entry| entry.status.clone())
        })?
        .filter(|status| {
            status.operation_id == operation.as_str() && status.mission_id == mission_id
        })
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(gateway.describe(status).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ControlPoll {
    station: String,
    wait_ms: Option<u64>,
    /// Set by a Station on its first ask after starting: what it was handed before and never
    /// reported on is handed to it again.
    #[serde(default)]
    fresh: bool,
}

pub(crate) async fn next_station_control(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(poll): Query<ControlPoll>,
) -> Result<Response, ApiError> {
    gateway.authenticate_station(bearer(&headers)?)?;
    StationSettings::try_new(poll.station.clone(), 1).map_err(|_| ApiError::bad_request())?;
    let table = &gateway.config.unex().controls;
    let wait = poll
        .wait_ms
        .map_or(table.poll_wait.0, Duration::from_millis);
    let wait = table
        .max_poll_wait
        .get()
        .map_or(wait, |most| wait.min(most));
    let Some(control) = gateway
        .next_control(&poll.station, wait, poll.fresh)
        .await?
    else {
        return Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Body::empty())
            .map_err(|_| ApiError::internal());
    };
    let (_, frame) = control_frames(&control).map_err(|_| ApiError::internal())?;
    let mut response = Response::new(Body::from(frame));
    response.headers_mut().insert(
        "content-type",
        HeaderValue::from_static("application/vnd.ai6.guatiao"),
    );
    Ok(response)
}

/// The body a Station reports a control's outcome with.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ControlReport {
    station: String,
    outcome: String,
    state: Option<String>,
    reason: Option<String>,
}

pub(crate) async fn report_station_control(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(control_id): Path<String>,
    axum::Extension(caller): axum::Extension<crate::station_auth::StationCaller>,
    Json(mut report): Json<ControlReport>,
) -> Result<StatusCode, ApiError> {
    gateway.authenticate_station(bearer(&headers)?)?;
    caller.admits(&report.station)?;
    StationSettings::try_new(report.station.clone(), 1).map_err(|_| ApiError::bad_request())?;
    if !matches!(report.outcome.as_str(), "applied" | "rejected")
        || report
            .state
            .as_deref()
            .is_some_and(|state| !MISSION_STATES.contains(&state))
    {
        return Err(ApiError::bad_request());
    }
    report.reason = report.reason.map(|reason| {
        reason
            .chars()
            .filter(|character| !character.is_control())
            .take(gateway.config.unex().controls.reason_chars.or_max())
            .collect()
    });
    let wall = unix_timestamp()?;
    let station = report.station.clone();
    let before = gateway.with_controls(|book| {
        book.entries
            .get(&control_id)
            .map(|entry| entry.status.clone())
    })?;
    let finished = gateway
        .with_controls(|book| book.finish(&control_id, &station, &report, wall))?
        .map_err(ApiError::from)?;
    let record = gateway.with_controls(|book| book.record(&control_id))?;
    if let Err(error) = gateway.store_control(record) {
        if let Some(before) = before {
            gateway.with_controls(|book| book.restore(before))?;
        }
        return Err(error);
    }
    crate::timeline::record_control(&gateway, &finished).await;
    Ok(StatusCode::NO_CONTENT)
}

impl Gateway {
    /// `status` with what an operator needs to tell a queued control from a lost one: how many
    /// wait ahead of it and when its Station last checked in.
    async fn describe(&self, mut status: ControlStatus) -> Result<ControlStatus, ApiError> {
        if !status.is_open() {
            return Ok(status);
        }
        let (id, station) = (status.control_id.clone(), status.station_id.clone());
        status.queued_ahead = self.with_controls(|book| {
            book.pending
                .get(&station)
                .and_then(|queue| queue.iter().position(|queued| *queued == id))
                .unwrap_or(0)
        })?;
        if let Some(registry) = self.registry.clone() {
            let station = status.station_id.clone();
            status.station_seen = tokio::task::spawn_blocking(move || {
                registry
                    .stations(Duration::MAX)
                    .ok()?
                    .iter()
                    .find(|record| record.station() == station)
                    .map(ai6::StationRecord::seen)
            })
            .await
            .map_err(|_| ApiError::internal())?;
        }
        Ok(status)
    }
}

fn status_id(entry: &Entry) -> String {
    entry.status.control_id.clone()
}

fn store_unavailable() -> ApiError {
    ApiError {
        status: StatusCode::SERVICE_UNAVAILABLE,
        message: std::borrow::Cow::Borrowed("the control queue could not be stored"),
        retry_after_seconds: Some(5),
    }
}

/// A control read back from the Registry, with the time it has already waited.
fn entry_of(record: ControlRecord, wall: f64, ttl: Duration) -> Result<Entry, String> {
    let action = ControlAction::parse(&record.action)
        .ok_or_else(|| format!("control {} names an unknown action", record.control_id))?;
    let bad = |what: &str| format!("control {} has an invalid {what}", record.control_id);
    let mut control = MissionControl::new(
        ControlId::new(record.control_id.clone()).map_err(|_| bad("id"))?,
        OperationId::new(record.operation.clone()).map_err(|_| bad("Operation"))?,
        MissionId::new(record.mission.clone()).map_err(|_| bad("Mission"))?,
        action,
    );
    if let Some(run) = &record.run {
        control = control.with_run(RunId::new(run.clone()).map_err(|_| bad("Run"))?);
    }
    if let Some(agent) = &record.agent {
        control = control
            .with_agent(agent.clone())
            .map_err(|_| bad("Agent"))?;
    }
    if let Some(message) = &record.message {
        control = control
            .with_message(message.clone())
            .map_err(|_| bad("message"))?;
    }
    let waited = Duration::try_from_secs_f64((wall - record.requested_at).max(0.0))
        .unwrap_or(Duration::ZERO);
    Ok(Entry {
        asked: Asked {
            action,
            agent: record.agent.clone(),
            message: record.message.clone(),
            run: record.asked_run.clone(),
        },
        key: IdempotencyKey {
            actor: record.actor,
            operation: record.operation.clone(),
            mission: record.mission.clone(),
            key: record.idempotency_key,
        },
        created: Instant::now()
            .checked_sub(waited)
            .unwrap_or_else(Instant::now),
        control,
        status: ControlStatus {
            control_id: record.control_id,
            operation_id: record.operation,
            mission_id: record.mission,
            run_id: record.run,
            action: record.action,
            agent: record.agent,
            station_id: record.station,
            status: record.status,
            state: record.state,
            reason: record.reason,
            requested_by: record.requested_by,
            requested_at: record.requested_at,
            finished_at: record.finished_at,
            expires_at: record.requested_at + ttl.as_secs_f64(),
            station_seen: None,
            queued_ahead: 0,
        },
    })
}

fn no_station() -> ApiError {
    ApiError {
        status: StatusCode::SERVICE_UNAVAILABLE,
        message: std::borrow::Cow::Borrowed("no Station can take the control now"),
        retry_after_seconds: Some(15),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;
    use std::net::SocketAddr;
    use std::sync::Arc;

    use ai6::FileRegistry;
    use ai6::guatiao::library::ProviderError;
    use ai6::{
        Attempt, Authenticator, Directory, Lookup, NewRun, Person, Verdict, access_from_toml,
    };
    use ai6_diptel::{FrameReceiver, IncomingFrame};

    use super::*;
    use crate::{AccessProviders, GatewayConfig, GatewayLimits, issue_access_token_record};

    pub(crate) const STATION_TOKEN: &str = "m-token-that-is-long-enough-for-testing";

    struct People;

    impl Authenticator for People {
        fn authenticate(&self, _attempt: Attempt) -> Result<Verdict, ProviderError> {
            Ok(Verdict::Invalid)
        }
    }

    impl Directory for People {
        fn lookup(&self, lookup: Lookup) -> Result<Option<Person>, ProviderError> {
            Ok(["operator-007", "viewer-007", "ortiz-007"]
                .contains(&lookup.value.as_str())
                .then(|| Person {
                    id: lookup.value.clone(),
                    display_name: match lookup.value.as_str() {
                        "operator-007" => Some("Ada Lovelace".to_owned()),
                        "ortiz-007" => Some("Ortiz Vega, Ana M".to_owned()),
                        _ => None,
                    },
                    attributes: if lookup.value == "ortiz-007" {
                        [
                            ("givenName", "Ana"),
                            ("initials", "M"),
                            ("sn", "Ortiz Vega"),
                        ]
                        .into_iter()
                        .map(|(key, value)| {
                            (
                                key.to_owned(),
                                guatiao_serde::from_serde(serde_json::json!(value)).unwrap(),
                            )
                        })
                        .collect()
                    } else {
                        BTreeMap::new()
                    },
                    name: lookup.value,
                    ..Person::default()
                }))
        }
    }

    /// A served gateway over a Registry where Station `worker` holds `mission-g`'s Run
    /// `run-g` in Operation G and `hq` is the Headquarters Station.
    pub(crate) struct Served {
        pub(crate) base: String,
        pub(crate) registry: FileRegistry,
        pub(crate) operator: String,
        pub(crate) viewer: String,
        server: tokio::task::JoinHandle<()>,
        pub(crate) directory: tempfile::TempDir,
    }

    impl Drop for Served {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    /// Operator 007 may read, control and audit Operation G, and audit Station `worker`;
    /// viewer 007 may read and audit G.
    pub(crate) const ROLES: &str = r#"
        [role.viewer]
        actions = ["mission.read", "audit.read"]

        [role.operator]
        actions = ["mission.read", "mission.control", "audit.read"]

        [[rule]]
        subject = "person:viewer-007"
        scope = "operation:G"
        role = "viewer"

        [[rule]]
        subject = "person:operator-007"
        scope = "operation:G"
        role = "operator"

        [role.station-auditor]
        actions = ["audit.read"]

        [[rule]]
        subject = "person:operator-007"
        scope = "station:worker"
        role = "station-auditor"
    "#;

    pub(crate) async fn served() -> Served {
        served_with(ROLES).await
    }

    /// As [`served`], with another role policy for `operator-007` and `viewer-007`.
    pub(crate) async fn served_with(roles: &str) -> Served {
        served_with_roster(roles, None).await
    }

    /// As [`served_with`], serving roster administration from `roster`.
    pub(crate) async fn served_with_roster(
        roles: &str,
        roster: Option<Arc<dyn ai6::ConfigProvider>>,
    ) -> Served {
        served_with_unex(roles, roster, None).await
    }

    /// As [`served_with_roster`], with the `unex` record's limits when given.
    pub(crate) async fn served_with_unex(
        roles: &str,
        roster: Option<Arc<dyn ai6::ConfigProvider>>,
        unex: Option<ai6::UnexLimits>,
    ) -> Served {
        served_configured(roles, roster, unex, |gateway| gateway).await
    }

    /// As [`served_with_unex`], with `configure` applied to the gateway before it serves.
    pub(crate) async fn served_configured(
        roles: &str,
        roster: Option<Arc<dyn ai6::ConfigProvider>>,
        unex: Option<ai6::UnexLimits>,
        configure: impl FnOnce(Gateway) -> Gateway,
    ) -> Served {
        let directory = tempfile::tempdir().unwrap();
        let registry = FileRegistry::open(directory.path());
        for (station, operations) in [("hq", vec![]), ("worker", vec!["G", "L"])] {
            registry
                .check_in(
                    station,
                    BTreeMap::from([("operations".to_owned(), serde_json::json!(operations))]),
                )
                .unwrap();
        }
        registry.elect("hq", Duration::from_secs(120)).unwrap();
        registry
            .open_run(
                NewRun::new("record-g", "mission-g", "worker")
                    .with_operation("G")
                    .with_provider_id("run-g"),
                Duration::from_secs(60),
            )
            .unwrap();
        let authorizer = access_from_toml(roles, ai6::Limit::UNBOUNDED).unwrap();
        let gateway = Gateway::with_access(
            GatewayConfig::new(
                "https://localhost",
                STATION_TOKEN,
                GatewayLimits::default(),
                Duration::from_secs(30),
                Duration::from_secs(30),
            )
            .unwrap()
            .with_unex_limits(unex.unwrap_or_default()),
            Arc::new(registry.clone()),
            AccessProviders::new(Arc::new(People), Arc::new(People), Arc::new(authorizer)),
        );
        let gateway = match roster {
            Some(roster) => gateway.with_roster(roster),
            None => gateway,
        };
        let gateway = configure(gateway);
        for (operation, mission, run) in [("G", "mission-g", "run-g"), ("L", "mission-l", "run-l")]
        {
            gateway
                .register_run(
                    STATION_TOKEN,
                    OperationId::new(operation).unwrap(),
                    MissionId::new(mission).unwrap(),
                    RunId::new(run).unwrap(),
                )
                .await
                .unwrap();
        }
        let operator = issue_access_token_record(
            Arc::new(registry.clone()),
            "operator-007".to_owned(),
            Duration::from_secs(600),
            ai6::TimeLimit::UNBOUNDED,
        )
        .await
        .ok()
        .unwrap()
        .token;
        let viewer = issue_access_token_record(
            Arc::new(registry.clone()),
            "viewer-007".to_owned(),
            Duration::from_secs(600),
            ai6::TimeLimit::UNBOUNDED,
        )
        .await
        .ok()
        .unwrap()
        .token;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = gateway.router();
        let server = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });
        Served {
            base,
            registry,
            operator,
            viewer,
            server,
            directory,
        }
    }

    /// A gateway started afresh over the Registry of `served`: it has received no lifecycle
    /// frame, as after a restart.
    pub(crate) struct Restarted {
        pub(crate) base: String,
        pub(crate) gateway: Gateway,
        server: tokio::task::JoinHandle<()>,
    }

    impl Drop for Restarted {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    pub(crate) async fn restarted(served: &Served) -> Restarted {
        restarted_with(served, ai6::UnexLimits::default()).await
    }

    /// As [`restarted`], under `limits`.
    pub(crate) async fn restarted_with(served: &Served, limits: ai6::UnexLimits) -> Restarted {
        let authorizer = access_from_toml(ROLES, ai6::Limit::UNBOUNDED).unwrap();
        let gateway = Gateway::with_access(
            GatewayConfig::new(
                "https://localhost",
                STATION_TOKEN,
                GatewayLimits::default(),
                Duration::from_secs(30),
                Duration::from_secs(30),
            )
            .unwrap()
            .with_unex_limits(limits),
            Arc::new(served.registry.clone()),
            AccessProviders::new(Arc::new(People), Arc::new(People), Arc::new(authorizer)),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = gateway.clone().router();
        let server = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });
        Restarted {
            base,
            gateway,
            server,
        }
    }

    pub(crate) async fn ask(
        served: &Served,
        token: &str,
        operation: &str,
        mission: &str,
        body: serde_json::Value,
    ) -> reqwest::Response {
        reqwest::Client::new()
            .post(format!(
                "{}/v1/user/operations/{operation}/missions/{mission}/actions",
                served.base
            ))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    pub(crate) async fn take(served: &Served, station: &str) -> Option<MissionControl> {
        take_at(&served.base, station).await
    }

    /// As [`take`], from the gateway serving at `base`.
    pub(crate) async fn take_at(base: &str, station: &str) -> Option<MissionControl> {
        let response = reqwest::Client::new()
            .get(format!(
                "{base}/v1/station/controls/next?station={station}&wait_ms=50"
            ))
            .bearer_auth(STATION_TOKEN)
            .send()
            .await
            .unwrap();
        if response.status() == StatusCode::NO_CONTENT {
            return None;
        }
        assert_eq!(response.status(), StatusCode::OK);
        let frame = response.bytes().await.unwrap();
        let template = MissionControl::new(
            ControlId::new("schema").unwrap(),
            OperationId::new("schema").unwrap(),
            MissionId::new("schema").unwrap(),
            ControlAction::Cancel,
        );
        let mut receiver = FrameReceiver::new();
        receiver
            .accept(&control_frames(&template).unwrap().0)
            .unwrap();
        match receiver.accept(&frame).unwrap() {
            Some(IncomingFrame::Control(control)) => Some(control),
            other => panic!("expected a control, got {other:?}"),
        }
    }

    pub(crate) async fn report(
        served: &Served,
        control_id: &str,
        body: serde_json::Value,
    ) -> StatusCode {
        report_at(&served.base, control_id, body).await
    }

    /// As [`report`], to the gateway serving at `base`.
    pub(crate) async fn report_at(
        base: &str,
        control_id: &str,
        body: serde_json::Value,
    ) -> StatusCode {
        reqwest::Client::new()
            .post(format!("{base}/v1/station/controls/{control_id}/result"))
            .bearer_auth(STATION_TOKEN)
            .json(&body)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn status(served: &Served, control_id: &str) -> serde_json::Value {
        reqwest::Client::new()
            .get(format!(
                "{}/v1/user/operations/G/missions/mission-g/actions/{control_id}",
                served.base
            ))
            .bearer_auth(&served.viewer)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_control_reaches_the_station_holding_the_run_and_reports_its_outcome() {
        let served = served().await;
        let asked = ask(
            &served,
            &served.operator,
            "G",
            "mission-g",
            serde_json::json!({"action": "cancel", "idempotency_key": "cancel-1"}),
        )
        .await;
        assert_eq!(asked.status(), StatusCode::ACCEPTED);
        let queued: serde_json::Value = asked.json().await.unwrap();
        assert_eq!(queued["status"], "queued");
        assert_eq!(queued["station_id"], "worker");
        assert_eq!(queued["run_id"], "run-g");
        assert_eq!(queued["requested_by"], "operator-007");
        let control_id = queued["control_id"].as_str().unwrap().to_owned();

        // A retried request returns the same control; a different one under the key is refused.
        let replay = ask(
            &served,
            &served.operator,
            "G",
            "mission-g",
            serde_json::json!({"action": "cancel", "idempotency_key": "cancel-1"}),
        )
        .await;
        assert_eq!(replay.status(), StatusCode::OK);
        let replayed: serde_json::Value = replay.json().await.unwrap();
        assert_eq!(replayed["control_id"], control_id.as_str());
        let reused = ask(
            &served,
            &served.operator,
            "G",
            "mission-g",
            serde_json::json!({"action": "retry", "idempotency_key": "cancel-1"}),
        )
        .await;
        assert_eq!(reused.status(), StatusCode::CONFLICT);

        // Only the Station holding the Run is handed the control, once.
        assert!(take(&served, "hq").await.is_none());
        let control = take(&served, "worker").await.unwrap();
        assert!(take(&served, "worker").await.is_none());
        assert_eq!(control.control_id().as_str(), control_id);
        assert_eq!(control.action(), ControlAction::Cancel);
        assert_eq!(control.operation_id().as_str(), "G");
        assert_eq!(control.mission_id().as_str(), "mission-g");
        assert_eq!(control.run_id().unwrap().as_str(), "run-g");
        assert_eq!(status(&served, &control_id).await["status"], "delivered");

        let wrong_station = report(
            &served,
            &control_id,
            serde_json::json!({"station": "hq", "outcome": "applied", "state": "abandoned", "reason": null}),
        )
        .await;
        assert_eq!(wrong_station, StatusCode::FORBIDDEN);
        let reported = report(
            &served,
            &control_id,
            serde_json::json!({"station": "worker", "outcome": "applied", "state": "abandoned", "reason": null}),
        )
        .await;
        assert_eq!(reported, StatusCode::NO_CONTENT);
        let finished = status(&served, &control_id).await;
        assert_eq!(finished["status"], "applied");
        assert_eq!(finished["state"], "abandoned");
        assert!(finished["finished_at"].as_f64().is_some());
        let again = report(
            &served,
            &control_id,
            serde_json::json!({"station": "worker", "outcome": "rejected", "state": null, "reason": "late"}),
        )
        .await;
        assert_eq!(again, StatusCode::CONFLICT);

        let audit = served.registry.list_audit(10).unwrap();
        assert!(audit.iter().any(|record| record.action == "mission.cancel"
            && record.actor == "operator-007"
            && record.target == "mission-g"
            && record.operation == "G"));
    }

    #[tokio::test]
    async fn queued_controls_survive_a_gateway_restart() {
        let served = served().await;
        let asked = ask(
            &served,
            &served.operator,
            "G",
            "mission-g",
            serde_json::json!({"action": "cancel", "idempotency_key": "cancel-r"}),
        )
        .await;
        assert_eq!(asked.status(), StatusCode::ACCEPTED);
        let queued: serde_json::Value = asked.json().await.unwrap();
        let control_id = queued["control_id"].as_str().unwrap().to_owned();
        let handed = take(&served, "worker").await.unwrap();
        assert_eq!(handed.control_id().as_str(), control_id);
        let waiting = ask(
            &served,
            &served.operator,
            "G",
            "mission-g",
            serde_json::json!({"action": "interrupt", "idempotency_key": "interrupt-r"}),
        )
        .await;
        let waiting: serde_json::Value = waiting.json().await.unwrap();
        let waiting_id = waiting["control_id"].as_str().unwrap().to_owned();

        // The gateway restarts with a control delivered and one still queued.
        let restarted = restarted(&served).await;
        let first = take_at(&restarted.base, "worker").await.unwrap();
        assert_eq!(
            first.control_id().as_str(),
            waiting_id,
            "the queued one is kept"
        );
        assert!(take_at(&restarted.base, "worker").await.is_none());
        // The Station restarts too and asks afresh: what it never reported on comes again.
        let again = reqwest::Client::new()
            .get(format!(
                "{}/v1/station/controls/next?station=worker&wait_ms=50&fresh=true",
                restarted.base
            ))
            .bearer_auth(STATION_TOKEN)
            .send()
            .await
            .unwrap();
        assert_eq!(again.status(), StatusCode::OK);
        let outcome = serde_json::json!({"station": "worker", "outcome": "applied", "state": "abandoned", "reason": null});
        assert_eq!(
            report_at(&restarted.base, &control_id, outcome).await,
            StatusCode::NO_CONTENT,
            "a control taken before the restart still reports"
        );
        // A repeated request is still the same control.
        let replay = reqwest::Client::new()
            .post(format!(
                "{}/v1/user/operations/G/missions/mission-g/actions",
                restarted.base
            ))
            .bearer_auth(&served.operator)
            .json(&serde_json::json!({"action": "cancel", "idempotency_key": "cancel-r"}))
            .send()
            .await
            .unwrap();
        assert_eq!(replay.status(), StatusCode::OK);
        let replayed: serde_json::Value = replay.json().await.unwrap();
        assert_eq!(replayed["control_id"], control_id.as_str());
    }

    #[tokio::test]
    async fn a_queued_control_reports_when_it_expires_and_how_many_wait_ahead() {
        let served = served().await;
        let mut asked = Vec::new();
        for (action, key) in [("cancel", "first"), ("interrupt", "second")] {
            let response = ask(
                &served,
                &served.operator,
                "G",
                "mission-g",
                serde_json::json!({"action": action, "idempotency_key": key}),
            )
            .await;
            assert_eq!(response.status(), StatusCode::ACCEPTED);
            asked.push(response.json::<serde_json::Value>().await.unwrap());
        }
        let ttl = ai6::ControlLimits::default().ttl.0.as_secs_f64();
        assert_eq!(asked[0]["queued_ahead"], 0);
        assert_eq!(asked[1]["queued_ahead"], 1);
        for status in &asked {
            let requested = status["requested_at"].as_f64().unwrap();
            assert_eq!(status["expires_at"].as_f64().unwrap(), requested + ttl);
            assert!(
                status["station_seen"].as_f64().is_some(),
                "worker checked in"
            );
        }
        // Read again, the second still has one ahead; once the first is taken, none.
        let second = asked[1]["control_id"].as_str().unwrap();
        assert_eq!(status(&served, second).await["queued_ahead"], 1);
        take(&served, "worker").await.unwrap();
        assert_eq!(status(&served, second).await["queued_ahead"], 0);
    }

    #[tokio::test]
    async fn a_cancel_of_a_mission_with_an_unreadable_run_record_is_queued() {
        let served = served().await;
        std::fs::write(served.directory.path().join("runs/record-g.json"), "{").unwrap();
        let retry = ask(
            &served,
            &served.operator,
            "G",
            "mission-g",
            serde_json::json!({"action": "retry", "idempotency_key": "retry-u"}),
        )
        .await;
        assert!(
            retry.status().is_server_error(),
            "other actions keep refusing: {}",
            retry.status()
        );
        let cancel = ask(
            &served,
            &served.operator,
            "G",
            "mission-g",
            serde_json::json!({"action": "cancel", "idempotency_key": "cancel-u"}),
        )
        .await;
        assert_eq!(cancel.status(), StatusCode::ACCEPTED);
        let queued: serde_json::Value = cancel.json().await.unwrap();
        assert_eq!(queued["status"], "queued");
    }

    #[tokio::test]
    async fn an_idle_input_poll_is_held_and_answers_no_content() {
        let served = served().await;
        let started = std::time::Instant::now();
        let response = reqwest::Client::new()
            .get(format!(
                "{}/v1/station/inputs/next?wait_ms=200",
                served.base
            ))
            .bearer_auth(STATION_TOKEN)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert!(started.elapsed() >= Duration::from_millis(200));
    }

    #[tokio::test]
    async fn controls_need_mission_control_and_stay_in_their_operation() {
        let served = served().await;
        let cancel = serde_json::json!({"action": "cancel", "idempotency_key": "k"});
        let viewer = ask(&served, &served.viewer, "G", "mission-g", cancel.clone()).await;
        assert_eq!(viewer.status(), StatusCode::FORBIDDEN);
        let elsewhere = ask(&served, &served.operator, "L", "mission-l", cancel.clone()).await;
        assert_eq!(elsewhere.status(), StatusCode::FORBIDDEN);
        // A Mission of another Operation is not reachable through one the caller holds.
        let crossed = ask(&served, &served.operator, "G", "mission-l", cancel.clone()).await;
        assert_eq!(crossed.status(), StatusCode::NOT_FOUND);
        let anonymous = reqwest::Client::new()
            .post(format!(
                "{}/v1/user/operations/G/missions/mission-g/actions",
                served.base
            ))
            .json(&cancel)
            .send()
            .await
            .unwrap();
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
        for invalid in [
            serde_json::json!({"action": "pause", "idempotency_key": "k"}),
            serde_json::json!({"action": "cancel", "agent": "008", "idempotency_key": "k"}),
            serde_json::json!({"action": "interrupt", "message": "stop", "idempotency_key": "k"}),
            serde_json::json!({"action": "resume", "message": " ", "idempotency_key": "k"}),
            serde_json::json!({"action": "cancel", "idempotency_key": ""}),
        ] {
            let refused = ask(&served, &served.operator, "G", "mission-g", invalid).await;
            assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
        }
        let stale = ask(
            &served,
            &served.operator,
            "G",
            "mission-g",
            serde_json::json!({"action": "interrupt", "run_id": "run-old", "idempotency_key": "k"}),
        )
        .await;
        assert_eq!(stale.status(), StatusCode::CONFLICT);
        assert!(served.registry.list_audit(10).unwrap().is_empty());

        let unauthenticated_station = reqwest::Client::new()
            .get(format!(
                "{}/v1/station/controls/next?station=worker",
                served.base
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(unauthenticated_station.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn two_gateways_on_one_registry_number_their_missions_together() {
        let roles = ROLES.replace(
            "\"mission.control\"",
            "\"mission.control\", \"mission.create\"",
        );
        let served = served_with(&roles).await;
        let second = Gateway::with_access(
            GatewayConfig::new(
                "https://localhost",
                STATION_TOKEN,
                GatewayLimits::default(),
                Duration::from_secs(30),
                Duration::from_secs(30),
            )
            .unwrap(),
            Arc::new(served.registry.clone()),
            AccessProviders::new(
                Arc::new(People),
                Arc::new(People),
                Arc::new(access_from_toml(&roles, ai6::Limit::UNBOUNDED).unwrap()),
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let other = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, second.router()).await;
        });
        let client = reqwest::Client::new();
        let mut asked = Vec::new();
        for base in [&served.base, &other] {
            for _ in 0..10 {
                let request = client
                    .post(format!("{base}/v1/user/operations/G/missions"))
                    .bearer_auth(&served.operator)
                    .json(&serde_json::json!({"title": "Look", "prompt": "Look around."}))
                    .send();
                asked.push(tokio::spawn(request));
            }
        }
        let mut ids = std::collections::BTreeSet::new();
        for request in asked {
            let created = request.await.unwrap().unwrap();
            let status = created.status();
            let body = created.text().await.unwrap();
            assert_eq!(status, StatusCode::ACCEPTED, "{body}");
            let created: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert!(ai6::is_uid(created["mission_id"].as_str().unwrap()));
            assert!(ids.insert(created["handle"].as_str().unwrap().to_owned()));
        }
        server.abort();
        let expected: std::collections::BTreeSet<_> =
            (1..=20).map(|number| format!("G-{number}")).collect();
        assert_eq!(ids, expected);
        let queued = served.registry.list_new().unwrap();
        assert_eq!(queued.len(), 20);
        for brief in queued {
            assert!(expected.contains(&brief.shown_handle()));
            assert_eq!(brief.source, "universal-exports");
            assert_eq!(
                brief.provenance.unwrap().principal.as_deref(),
                Some("operator-007")
            );
        }
    }

    #[tokio::test]
    async fn a_mission_pinned_to_no_station_its_operation_may_use_is_refused_by_name() {
        let roles = ROLES.replace(
            "\"mission.control\"",
            "\"mission.control\", \"mission.create\"",
        );
        let served = served_with(&roles).await;
        served
            .registry
            .check_in(
                "host-1a2b3c4d",
                BTreeMap::from([
                    ("host".to_owned(), serde_json::json!("host")),
                    (
                        "operation_policies".to_owned(),
                        serde_json::json!({"G": {
                            "operation": "G", "stations": ["host-1a2b3c4d", "worker"]
                        }}),
                    ),
                ]),
            )
            .unwrap();
        let create = |stations: serde_json::Value| {
            reqwest::Client::new()
                .post(format!("{}/v1/user/operations/G/missions", served.base))
                .bearer_auth(&served.operator)
                .json(&serde_json::json!({
                    "title": "Pinned", "prompt": "Work here.", "stations": stations
                }))
                .send()
        };
        for (stations, says) in [
            (
                serde_json::json!(["HOST"]),
                "no Station \"HOST\" has checked in (a pin is an exact Station ID); \
                 Stations it may mean: host-1a2b3c4d",
            ),
            (
                serde_json::json!(["Host-1A2B3C4D"]),
                "Stations it may mean: host-1a2b3c4d",
            ),
            (
                serde_json::json!(["worker", "hq"]),
                "Operation \"G\" does not run on Station \"hq\": its stations are \
                 [host-1a2b3c4d, worker]",
            ),
        ] {
            let refused = create(stations.clone()).await.unwrap();
            assert_eq!(refused.status(), StatusCode::BAD_REQUEST, "{stations}");
            let body = refused.text().await.unwrap();
            assert!(body.contains(says), "{stations}: {body}");
        }
        assert!(served.registry.list_new().unwrap().is_empty());
        let placed = create(serde_json::json!(["host-1a2b3c4d"])).await.unwrap();
        assert_eq!(placed.status(), StatusCode::ACCEPTED);
        assert_eq!(
            served.registry.list_new().unwrap()[0].stations,
            ["host-1a2b3c4d"]
        );
    }

    #[tokio::test]
    async fn a_mission_without_a_run_goes_to_the_headquarters_station() {
        let served = served().await;
        let brief = ai6::Brief {
            title: "Queued".to_owned(),
            body: "Not placed yet.".to_owned(),
            id: "mission-new".to_owned(),
            mission_id: None,
            handle: None,
            name: None,
            source: "universal-exports".to_owned(),
            operation: Some("G".to_owned()),
            agent: None,
            role: None,
            tags: Vec::new(),
            stations: Vec::new(),
            priority: 0,
            url: None,
            data: BTreeMap::new(),
            created: String::new(),
            version: 1,
            provenance: None,
        };
        served.registry.submit_brief(&brief).unwrap();
        let asked = ask(
            &served,
            &served.operator,
            "G",
            &brief.key(),
            serde_json::json!({"action": "retry", "agent": "008", "idempotency_key": "r"}),
        )
        .await;
        assert_eq!(asked.status(), StatusCode::ACCEPTED);
        let queued: serde_json::Value = asked.json().await.unwrap();
        assert_eq!(queued["station_id"], "hq");
        assert_eq!(queued["agent"], "008");
        let control = take(&served, "hq").await.unwrap();
        assert_eq!(control.agent(), Some("008"));
        assert_eq!(control.run_id(), None);

        let empty = tempfile::tempdir().unwrap();
        let alone = Gateway::with_registry(
            GatewayConfig::new(
                "https://localhost",
                STATION_TOKEN,
                GatewayLimits::default(),
                Duration::from_secs(30),
                Duration::from_secs(30),
            )
            .unwrap(),
            Arc::new(FileRegistry::open(empty.path())),
        );
        let registry = alone.registry.as_deref().unwrap();
        assert!(matches!(
            control_target(registry, "G", "mission-g", true, ControlAction::Cancel).unwrap(),
            Routing::NoStation
        ));
        assert!(matches!(
            control_target(registry, "G", "mission-g", false, ControlAction::Cancel).unwrap(),
            Routing::Unknown
        ));
    }

    #[tokio::test]
    async fn an_unknown_mission_is_refused_before_it_is_audited_or_queued() {
        let served = served().await;
        for mission in ["mission-nobody-knows", "mission-l"] {
            let asked = ask(
                &served,
                &served.operator,
                "G",
                mission,
                serde_json::json!({"action": "cancel", "idempotency_key": "c"}),
            )
            .await;
            assert_eq!(asked.status(), StatusCode::NOT_FOUND, "{mission}");
        }
        assert!(served.registry.list_audit(10).unwrap().is_empty());
        assert!(take(&served, "hq").await.is_none());
        assert!(take(&served, "worker").await.is_none());
    }

    #[tokio::test]
    async fn a_mission_the_registry_holds_for_another_operation_is_not_found() {
        let served = served().await;
        // Off the board, so only the Registry knows them: one of Operation L, one whose
        // Operation nothing names, and one claimed by G and by L.
        for (record, mission, operation, attempt) in [
            ("record-x", "mission-x", Some("L"), 1),
            ("record-y", "mission-y", None, 1),
            ("record-z1", "mission-z", Some("G"), 1),
            ("record-z2", "mission-z", Some("L"), 2),
        ] {
            let mut new = NewRun::new(record, mission, "worker")
                .with_provider_id("p-1")
                .with_number(attempt, None);
            if let Some(operation) = operation {
                new = new.with_operation(operation);
            }
            served
                .registry
                .open_run(new, Duration::from_secs(60))
                .unwrap();
        }
        for mission in ["mission-x", "mission-y", "mission-z"] {
            let asked = ask(
                &served,
                &served.operator,
                "G",
                mission,
                serde_json::json!({"action": "cancel", "idempotency_key": "c"}),
            )
            .await;
            assert_eq!(asked.status(), StatusCode::NOT_FOUND, "{mission}");
            let body = asked.text().await.unwrap();
            assert!(
                !body.contains("worker") && !body.contains("p-1"),
                "{mission}: {body}"
            );
        }
        assert!(served.registry.list_audit(10).unwrap().is_empty());
        assert!(take(&served, "worker").await.is_none());

        // The Registry naming the Operation asked about is enough.
        served
            .registry
            .open_run(
                NewRun::new("record-w", "mission-w", "worker").with_operation("G"),
                Duration::from_secs(60),
            )
            .unwrap();
        let asked = ask(
            &served,
            &served.operator,
            "G",
            "mission-w",
            serde_json::json!({"action": "cancel", "idempotency_key": "c"}),
        )
        .await;
        assert_eq!(asked.status(), StatusCode::ACCEPTED);
    }

    fn entry(id: usize) -> Entry {
        Entry {
            status: ControlStatus {
                control_id: format!("control-{id}"),
                operation_id: "G".to_owned(),
                mission_id: "mission-g".to_owned(),
                run_id: None,
                action: "cancel".to_owned(),
                agent: None,
                station_id: format!("station-{}", id % 32),
                status: "queued".to_owned(),
                state: None,
                reason: None,
                requested_by: "operator-007".to_owned(),
                requested_at: 1.0,
                finished_at: None,
                expires_at: 121.0,
                station_seen: None,
                queued_ahead: 0,
            },
            control: MissionControl::new(
                ControlId::new(format!("control-{id}")).unwrap(),
                OperationId::new("G").unwrap(),
                MissionId::new("mission-g").unwrap(),
                ControlAction::Cancel,
            ),
            asked: Asked {
                action: ControlAction::Cancel,
                agent: None,
                message: None,
                run: None,
            },
            key: IdempotencyKey {
                actor: "operator-007".to_owned(),
                operation: "G".to_owned(),
                mission: "mission-g".to_owned(),
                key: format!("key-{id}"),
            },
            created: Instant::now(),
        }
    }

    #[tokio::test]
    async fn a_queue_control_names_the_station_that_acts_on_it() {
        let served = served().await;
        // No claim, Run or board entry ties this Mission to `worker`.
        let asked = ask(
            &served,
            &served.operator,
            "G",
            "mission-queued-only",
            serde_json::json!({"action": "drop", "station": "worker", "idempotency_key": "d"}),
        )
        .await;
        assert_eq!(asked.status(), StatusCode::ACCEPTED);
        let status: serde_json::Value = asked.json().await.unwrap();
        assert_eq!(status["station_id"], "worker");
        assert_eq!(status["action"], "drop");
        let taken = take(&served, "worker").await.unwrap();
        assert_eq!(taken.action(), ControlAction::Drop);
        let unknown = ask(
            &served,
            &served.operator,
            "G",
            "mission-queued-only",
            serde_json::json!({"action": "reload", "station": "nowhere", "idempotency_key": "r"}),
        )
        .await;
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
        let wrong = ask(
            &served,
            &served.operator,
            "G",
            "mission-g",
            serde_json::json!({"action": "cancel", "station": "worker", "idempotency_key": "c"}),
        )
        .await;
        assert_eq!(
            wrong.status(),
            StatusCode::BAD_REQUEST,
            "only queue controls name one"
        );
    }

    #[test]
    fn a_control_handed_to_a_station_that_restarted_is_handed_again() {
        let mut book = ControlBook::default();
        // Ids 0 and 32 are for station-0, id 1 for station-1.
        for id in [0, 32, 1] {
            book.insert(entry(id)).unwrap();
        }
        let first = book.take("station-0").unwrap();
        assert_eq!(first.control_id().as_str(), "control-0");
        // The Station never reports on it and starts again.
        book.redeliver("station-0");
        assert_eq!(
            book.take("station-0").unwrap().control_id().as_str(),
            "control-0",
            "the one it took goes first"
        );
        assert_eq!(
            book.take("station-0").unwrap().control_id().as_str(),
            "control-32"
        );
        assert!(book.take("station-0").is_none());
        assert_eq!(
            book.take("station-1").unwrap().control_id().as_str(),
            "control-1"
        );
        // A control already reported on is not handed again.
        let report = ControlReport {
            station: "station-1".to_owned(),
            outcome: "applied".to_owned(),
            state: None,
            reason: None,
        };
        book.finish("control-1", "station-1", &report, 2.0).unwrap();
        book.redeliver("station-1");
        assert!(book.take("station-1").is_none());
    }

    #[test]
    fn open_controls_expire_and_the_book_stays_bounded() {
        let mut book = ControlBook::default();
        const MAX_CONTROLS: usize = 1_024;
        const CONTROL_TTL: Duration = Duration::from_secs(120);
        for id in 0..MAX_CONTROLS {
            book.insert(entry(id)).unwrap();
        }
        // Every control is still open, so none can make room.
        assert_eq!(
            book.insert(entry(MAX_CONTROLS)),
            Err(GatewayError::Backpressure)
        );
        book.expire(Instant::now() + CONTROL_TTL + Duration::from_secs(1), 2.0);
        assert!(
            book.take("station-0").is_none(),
            "expired controls are not handed out"
        );
        assert_eq!(book.entries["control-0"].status.status, "expired");
        book.insert(entry(MAX_CONTROLS)).unwrap();
        assert_eq!(book.entries.len(), MAX_CONTROLS);
        assert!(!book.entries.contains_key("control-0"));
        assert!(!book.keys.values().any(|id| id == "control-0"));
    }
    fn limited(pending: ai6::Limit) -> ai6::ControlLimits {
        let mut limits = ai6::ControlLimits::default();
        limits.pending_per_station = pending;
        limits
    }

    #[test]
    fn a_station_with_its_limit_of_open_controls_has_the_next_refused() {
        let mut book = ControlBook::new(limited(ai6::Limit::at(1)));
        book.insert(entry(0)).unwrap();
        assert_eq!(book.insert(entry(32)), Err(GatewayError::Backpressure));
        book.insert(entry(1)).unwrap();
        let mut roomy = ControlBook::new(limited(ai6::Limit::UNBOUNDED));
        roomy.insert(entry(0)).unwrap();
        roomy.insert(entry(32)).unwrap();
    }
}
