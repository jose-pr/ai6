//! What a person may read of charges: which exist, who keeps each and where it runs, when it last
//! woke, and its logbook.
//!
//! `GET /v1/user/charges` lists every charge the person may see: M's with `config.read` on
//! `config:charge`, an Operation's with `mission.read` there, a Station's with `station.read`
//! there (or `charge.converse` on any of them). It also says what the person may do with each, so
//! a client shows only the controls they hold. `GET /v1/user/charges/{scope}` adds the logbook
//! and needs `charge.converse`, since the logbook is what attaching replays. Both read the
//! Registry and the roster and are not audited, as the roster's reads are not.

use crate::{ApiError, Gateway, bearer, resolve_user, resource_action_allowed, unix_timestamp};
use ai6::directorates::m::charges::ChargeScope;
use ai6::directorates::registry::charges::{ChargeLogEntry, ChargeRecord, TURN_WINDOW_SECS};
use ai6::{ConfigRecord, ConfigScope, Person, StoredRecord};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use serde::Serialize;

/// How a charge's Agent reaches its model, from the roster.
#[derive(Serialize)]
pub(crate) struct RouteView {
    /// The handler of the first route, or of the Agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    handler: Option<String>,
    /// The model the first route, or the Agent, names.
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    /// How many routes the Agent has.
    routes: usize,
}

/// One charge as a person sees it.
#[derive(Serialize)]
pub(crate) struct ChargeView {
    /// `m`, `operation:<codename>` or `station:<id>`.
    scope: String,
    /// The Agent that keeps it: the claim's, else the roster's.
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    route: Option<RouteView>,
    /// Whether the roster has a record for it.
    configured: bool,
    /// The Station that holds its lease, while the lease is live.
    #[serde(skip_serializing_if = "Option::is_none")]
    station: Option<String>,
    /// Whether a Station holds its lease now: with none, nothing runs it.
    held: bool,
    /// When the holder's lease lapses, as Unix seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    lease_expires: Option<f64>,
    /// When it last woke, as Unix seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_wake: Option<f64>,
    /// When its next timer wake is due, as Unix seconds; absent when it has no timer.
    #[serde(skip_serializing_if = "Option::is_none")]
    next_wake: Option<f64>,
    /// Tokens its conversation held at its last turn, an upper bound; the Station starts a fresh
    /// Run with its logbook once this reaches the compaction setting.
    #[serde(skip_serializing_if = "Option::is_none")]
    context_tokens: Option<u64>,
    /// What the last turn recorded: what woke it and the start of what it said.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_turn: Option<String>,
    /// How the last turn ended (`completed`, `failed: why`, `limit`, `timed out`...), read from
    /// what it recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_ended: Option<String>,
    /// Whether a turn is under way now: it began under a lease that is still live.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    running: bool,
    /// Turns it began in the last hour.
    turns_last_hour: usize,
    /// Whether the person may attach to it, type and answer.
    can_converse: bool,
    /// Whether the person may interrupt its turn.
    can_interrupt: bool,
    /// Messages queued for its Agent that no turn has taken yet, counted up to the Registry's
    /// Cable page; absent when none wait.
    #[serde(skip_serializing_if = "is_zero")]
    pending_messages: u64,
    /// Whether more than `pending_messages` wait: the count stops at the Cable page.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pending_messages_more: bool,
    /// Whether a person has acknowledged the failure of its last turn.
    #[serde(skip)]
    acknowledged: bool,
}

fn is_zero(count: &u64) -> bool {
    *count == 0
}

/// How many Cables wait for `agent` as a whole, and whether the Registry's page cut the count.
async fn pending_messages(gateway: &Gateway, agent: Option<&str>) -> (u64, bool) {
    let (Some(registry), Some(agent)) = (gateway.registry.clone(), agent.map(str::to_owned)) else {
        return (0, false);
    };
    tokio::task::spawn_blocking(move || {
        let page = registry.limits().cables.page.or_max();
        let waiting = registry.cable_inbox(&agent, None, page, None).ok()?;
        let count = waiting
            .iter()
            .filter(|cable| {
                cable.recipients().iter().any(|recipient| {
                    recipient.agent() == agent
                        && recipient.run_id().is_none()
                        && recipient.state()
                            == ai6::directorates::registry::cables::CableState::Queued
                })
            })
            .count() as u64;
        Some((count, waiting.len() >= page))
    })
    .await
    .ok()
    .flatten()
    .unwrap_or((0, false))
}

/// A charge's view with its logbook, oldest first.
#[derive(Serialize)]
pub(crate) struct ChargeDetail {
    #[serde(flatten)]
    charge: ChargeView,
    logbook: Vec<ChargeLogEntry>,
}

/// What a scope's actions are held on: the action that shows it, the resource, and the action
/// that interrupts its turn.
fn rights(scope: &str) -> Option<(&'static str, String, &'static str)> {
    Some(match scope.parse::<ChargeScope>().ok()? {
        ChargeScope::M => (
            "config.read",
            "config:charge".to_owned(),
            "station.configure",
        ),
        ChargeScope::Operation(operation) => (
            "mission.read",
            crate::tree::operation_resource(&operation),
            "mission.control",
        ),
        ChargeScope::Station(station) => (
            "station.read",
            format!("station:{station}"),
            "station.configure",
        ),
        _ => return None,
    })
}

async fn holds(gateway: &Gateway, person: &Person, resource: &str, action: &'static str) -> bool {
    resource_action_allowed(gateway, person.clone(), resource.to_owned(), action)
        .await
        .unwrap_or(false)
}

/// The roster's records of a family, by key; empty when the gateway serves no roster.
async fn roster_of(gateway: &Gateway, record: ConfigRecord) -> Vec<(String, StoredRecord)> {
    let Some(source) = gateway.roster.clone() else {
        return Vec::new();
    };
    tokio::task::spawn_blocking(move || source.definitions(record, &ConfigScope::Global))
        .await
        .ok()
        .and_then(Result::ok)
        .map(|definitions| definitions.records.into_iter().collect())
        .unwrap_or_default()
}

fn route_of(agent: &StoredRecord) -> RouteView {
    use ai6::guatiao::{List, Map, TryAsRef, Value};
    fn member<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
        TryAsRef::<Map>::try_as_ref(value).and_then(|table| table.get(key))
    }
    let routes = agent.get("route").and_then(TryAsRef::<List>::try_as_ref);
    let first = routes.and_then(|routes| routes.first());
    let text = |key: &str| {
        first
            .and_then(|first| member(first, key))
            .or_else(|| agent.get(key))
            .and_then(TryAsRef::<str>::try_as_ref)
            .map(str::to_owned)
    };
    RouteView {
        handler: text("handler"),
        model: text("model"),
        routes: routes.map_or(1, |routes| routes.len()),
    }
}

/// Whether the newest word on how its turns went is a person's acknowledgement.
fn acknowledged(record: &ChargeRecord) -> bool {
    record
        .logbook
        .iter()
        .rev()
        .find(|entry| entry.kind == "turn" || entry.kind == "acknowledged")
        .is_some_and(|entry| entry.kind == "acknowledged")
}

fn last_turn(record: &ChargeRecord) -> Option<String> {
    record
        .logbook
        .iter()
        .rev()
        .find(|entry| entry.kind == "turn")
        .map(|entry| entry.text.clone())
}

/// How a turn ended, from the line the Station logs for it: `woke for X; the turn ended Y. It
/// said: ...`.
fn turn_ended(text: &str) -> Option<String> {
    let (_, rest) = text.split_once("the turn ended ")?;
    let ended = rest
        .split_once(". It said: ")
        .map_or(rest, |(ended, _)| ended);
    let ended = ended.trim();
    (!ended.is_empty()).then(|| ended.to_owned())
}

/// Something wrong with a charge that a person should hear about.
pub(crate) struct Trouble {
    /// `charge_failed` or `charge_lapsed`.
    pub(crate) kind: &'static str,
    /// What the charge did, after its name.
    pub(crate) title: String,
    pub(crate) detail: String,
    /// When it began, as Unix seconds.
    pub(crate) since: Option<f64>,
}

impl ChargeView {
    /// `m`, `operation:<codename>` or `station:<id>`.
    pub(crate) fn scope(&self) -> &str {
        &self.scope
    }

    /// What a person calls it.
    pub(crate) fn label(&self, names: &std::collections::BTreeMap<String, String>) -> String {
        match self.scope.split_once(':') {
            Some(("operation", id)) => {
                format!(
                    "Charge of Operation {}",
                    crate::attention::called(names, id)
                )
            }
            Some(("station", id)) => format!("Charge of Station {id}"),
            _ => "M's charge".to_owned(),
        }
    }

    /// What is wrong with it: its last turn ended failed, or no Station holds its lease any more.
    /// A charge never claimed has no lease to lapse.
    pub(crate) fn trouble(&self) -> Vec<Trouble> {
        let mut found = Vec::new();
        if let Some(ended) = self
            .last_ended
            .as_deref()
            .filter(|e| e.starts_with("failed") && !self.acknowledged)
        {
            found.push(Trouble {
                kind: "charge_failed",
                title: "failed its last turn".to_owned(),
                detail: format!("The last turn ended {}.", plain(ended)),
                since: self.last_wake,
            });
        }
        if !self.held
            && let Some(expired) = self.lease_expires
        {
            found.push(Trouble {
                kind: "charge_lapsed",
                title: "has no Station holding it".to_owned(),
                detail: "Its lease lapsed, so nothing runs it until a Station claims it."
                    .to_owned(),
                since: Some(expired),
            });
        }
        found
    }
}

/// One line, with no control characters.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

struct Sources {
    records: Vec<ChargeRecord>,
    configured: Vec<(String, StoredRecord)>,
    agents: Vec<(String, StoredRecord)>,
    now: f64,
}

async fn sources(gateway: &Gateway) -> Result<Sources, ApiError> {
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let records = tokio::task::spawn_blocking(move || registry.charges())
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    Ok(Sources {
        records,
        configured: roster_of(gateway, ConfigRecord::Charge).await,
        agents: roster_of(gateway, ConfigRecord::Agent).await,
        now: unix_timestamp()?,
    })
}

/// The view of `scope` for `person`, with its record, or `None` when they may not see it.
async fn view(
    gateway: &Gateway,
    person: &Person,
    sources: &Sources,
    scope: &str,
) -> Option<(ChargeView, Option<ChargeRecord>)> {
    let (read, resource, control) = rights(scope)?;
    let can_converse = holds(gateway, person, &resource, "charge.converse").await;
    if !can_converse && !holds(gateway, person, &resource, read).await {
        return None;
    }
    let can_interrupt = can_converse && holds(gateway, person, &resource, control).await;
    let record = sources
        .records
        .iter()
        .find(|record| record.scope == scope)
        .cloned();
    let configured = sources.configured.iter().find(|(key, _)| key == scope);
    let agent = record
        .as_ref()
        .map(|record| record.agent.clone())
        .or_else(|| {
            configured
                .and_then(|(_, definition)| definition.get_str("agent"))
                .map(str::to_owned)
        });
    let route = agent.as_ref().and_then(|agent| {
        sources
            .agents
            .iter()
            .find(|(key, _)| key == agent)
            .map(|(_, definition)| route_of(definition))
    });
    let held = record
        .as_ref()
        .is_some_and(|record| record.lease_expires > sources.now);
    let (pending, more) = pending_messages(gateway, agent.as_deref()).await;
    let view = ChargeView {
        scope: scope.to_owned(),
        agent,
        route,
        configured: configured.is_some(),
        station: record
            .as_ref()
            .filter(|_| held)
            .map(|record| record.station.clone()),
        held,
        lease_expires: record.as_ref().map(|record| record.lease_expires),
        last_wake: record.as_ref().and_then(|record| record.last_wake),
        next_wake: record.as_ref().and_then(|record| record.next_wake),
        context_tokens: record.as_ref().and_then(|record| record.context_tokens),
        last_ended: record
            .as_ref()
            .and_then(last_turn)
            .as_deref()
            .and_then(turn_ended),
        last_turn: record.as_ref().and_then(last_turn),
        running: held
            && record
                .as_ref()
                .is_some_and(|record| record.running_since.is_some()),
        turns_last_hour: record.as_ref().map_or(0, |record| {
            record.turns_since(sources.now - TURN_WINDOW_SECS)
        }),
        can_converse,
        can_interrupt,
        pending_messages: pending,
        pending_messages_more: more,
        acknowledged: record.as_ref().is_some_and(acknowledged),
    };
    Some((view, record))
}

/// `GET /v1/user/charges`: the charges the person may see, configured or running.
pub(crate) async fn list(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
) -> Result<Json<Vec<ChargeView>>, ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let sources = sources(&gateway).await?;
    let mut scopes: Vec<String> = sources
        .records
        .iter()
        .map(|record| record.scope.clone())
        .chain(sources.configured.iter().map(|(key, _)| key.clone()))
        .collect();
    scopes.sort();
    scopes.dedup();
    let mut charges = Vec::new();
    for scope in scopes {
        if let Some((view, _)) = view(&gateway, &person, &sources, &scope).await {
            charges.push(view);
        }
    }
    Ok(Json(charges))
}

/// `GET /v1/user/charges/{scope}`: one charge with its logbook; needs `charge.converse` on it.
pub(crate) async fn show(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(scope): Path<String>,
) -> Result<Json<ChargeDetail>, ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let sources = sources(&gateway).await?;
    let Some((view, record)) = view(&gateway, &person, &sources, &scope).await else {
        return Err(ApiError::not_found());
    };
    if !view.can_converse {
        return Err(ApiError::forbidden());
    }
    Ok(Json(ChargeDetail {
        charge: view,
        logbook: record.map(|record| record.logbook).unwrap_or_default(),
    }))
}

/// A person who holds the control of a charge's scope, whose act on it is audited: the one who
/// acts, and the Registry the act goes to.
struct Controller {
    person: Person,
    registry: std::sync::Arc<dyn ai6::directorates::registry::backend::RegistryBackend>,
}

/// Resolves the caller, checks that they see the charge `scope` and hold `charge.converse` and the
/// control that interrupts its turn, and records `action` in the audit log before anything is
/// done.
async fn controller(
    gateway: &Gateway,
    headers: &HeaderMap,
    scope: &str,
    action: &str,
) -> Result<Controller, ApiError> {
    let person = resolve_user(gateway, bearer(headers)?).await?;
    let current = sources(gateway).await?;
    let Some((own, _)) = view(gateway, &person, &current, scope).await else {
        return Err(ApiError::not_found());
    };
    if !own.can_interrupt {
        return Err(ApiError::forbidden());
    }
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let (rights_resource, operation) = match scope.parse::<ChargeScope>() {
        Ok(ChargeScope::Operation(operation)) => {
            (crate::tree::operation_resource(&operation), operation)
        }
        Ok(ChargeScope::Station(station)) => (format!("station:{station}"), String::new()),
        _ => ("config:charge".to_owned(), String::new()),
    };
    let record = ai6::AuditRecord {
        id: uuid::Uuid::new_v4().to_string(),
        actor: crate::actor_of(&person),
        action: action.to_owned(),
        operation,
        resource: Some(rights_resource),
        target: scope.to_owned(),
        at: unix_timestamp()?,
    };
    let audited = registry.clone();
    tokio::task::spawn_blocking(move || audited.record_audit(&record))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    Ok(Controller { person, registry })
}

/// `POST /v1/user/charges/{scope}/acknowledge`: records that the person saw the charge fail its
/// last turns, which ends its 'failed its last turn' attention item and the Station's count of
/// failures. Needs `charge.converse` and the control that interrupts its turn; audited before it
/// is recorded.
pub(crate) async fn acknowledge(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(scope): Path<String>,
) -> Result<Json<ChargeView>, ApiError> {
    let Controller { person, registry } =
        controller(&gateway, &headers, &scope, "charge.acknowledge").await?;
    let (by, target) = (crate::actor_of(&person), scope.clone());
    tokio::task::spawn_blocking(move || registry.acknowledge_charge(&target, &by))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::not_found())?;
    let current = sources(&gateway).await?;
    let (shown, _) = view(&gateway, &person, &current, &scope)
        .await
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(shown))
}

/// What a person's "run now" came to.
#[derive(Serialize)]
pub(crate) struct WakeAnswer {
    /// The charge's scope.
    scope: String,
    /// `requested`: the Station that runs it takes the wake at its next check-in and runs a turn;
    /// `pending`: a wake already waits, and answers this one; `running`: a turn is under way, and
    /// no second one was asked for.
    state: &'static str,
    /// The ID of the wake that waits, for `requested` and `pending`.
    #[serde(skip_serializing_if = "Option::is_none")]
    control: Option<String>,
    /// When the turn under way began, as Unix seconds, for `running`.
    #[serde(skip_serializing_if = "Option::is_none")]
    running_since: Option<f64>,
    /// Whether a Station holds the charge now: with none, the wake waits for one to claim it.
    held: bool,
}

/// `POST /v1/user/charges/{scope}/wake`: asks the Station that holds the charge to run its next
/// turn now, as if its timer had fired. A turn already running is reported and no second one is
/// asked for. Needs `charge.converse` and the control that interrupts its turn, as
/// [`acknowledge`] does; audited before it is recorded, naming who asked.
pub(crate) async fn wake(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(scope): Path<String>,
) -> Result<Json<WakeAnswer>, ApiError> {
    use ai6::directorates::registry::charges::ChargeWake;

    let Controller { person, registry } =
        controller(&gateway, &headers, &scope, "charge.wake").await?;
    let (by, target) = (crate::actor_of(&person), scope.clone());
    let woken = tokio::task::spawn_blocking(move || registry.wake_charge_now(&target, &by))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::not_found())?;
    let current = sources(&gateway).await?;
    let held = current
        .records
        .iter()
        .any(|record| record.scope == scope && record.lease_expires > current.now);
    let (state, control, running_since) = match woken {
        ChargeWake::Requested(control) => ("requested", Some(control.id), None),
        ChargeWake::Pending(control) => ("pending", Some(control.id), None),
        ChargeWake::Running { since } => ("running", None, Some(since)),
        _ => return Err(ApiError::internal()),
    };
    Ok(Json(WakeAnswer {
        scope,
        state,
        control,
        running_since,
        held,
    }))
}

/// `POST /v1/user/charges/{scope}/restart`: asks the Station that holds the charge to end its
/// standing Run and take its next turn in a fresh one with its logbook. Gated as [`wake`] is
/// (`charge.converse` and the scope's control) and audited, naming who asked, before it is
/// recorded. A turn under way is never cut: the restart is `requested` and taken when it ends; one
/// already waiting is `pending`.
pub(crate) async fn restart(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(scope): Path<String>,
) -> Result<Json<WakeAnswer>, ApiError> {
    use ai6::directorates::registry::charges::ChargeWake;

    let Controller { person, registry } =
        controller(&gateway, &headers, &scope, "charge.restart").await?;
    let (by, target) = (crate::actor_of(&person), scope.clone());
    let asked = tokio::task::spawn_blocking(move || registry.restart_charge(&target, &by))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::not_found())?;
    let current = sources(&gateway).await?;
    let (held, running_since) = current
        .records
        .iter()
        .find(|record| record.scope == scope)
        .map_or((false, None), |record| {
            (
                record.lease_expires > current.now,
                record
                    .running_since
                    .filter(|_| record.lease_expires > current.now),
            )
        });
    let (state, control) = match asked {
        ChargeWake::Requested(control) => ("requested", Some(control.id)),
        ChargeWake::Pending(control) => ("pending", Some(control.id)),
        _ => return Err(ApiError::internal()),
    };
    Ok(Json(WakeAnswer {
        scope,
        state,
        control,
        running_since,
        held,
    }))
}

/// Unix seconds as an RFC 3339 time, or the number itself when it is out of range.
fn when(at: f64) -> String {
    #[allow(clippy::cast_possible_truncation)]
    time::OffsetDateTime::from_unix_timestamp(at as i64)
        .ok()
        .and_then(|time| {
            time.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_else(|| at.to_string())
}

/// A charge's report as the body of a document: what its last turn said, then its logbook.
fn report_body(scope: &str, last: Option<&str>, logbook: &[ChargeLogEntry]) -> String {
    let mut body = format!("# Report of {scope}\n\n");
    match last {
        Some(said) => body.push_str(&format!("{said}\n\n")),
        None => body.push_str("It has not reported yet.\n\n"),
    }
    if !logbook.is_empty() {
        body.push_str("## Logbook\n\n");
        for entry in logbook {
            let text = entry.text.lines().collect::<Vec<_>>().join("\n  ");
            body.push_str(&format!(
                "- {} **{}**: {text}\n",
                when(entry.at),
                entry.kind
            ));
        }
    }
    body
}

/// `GET /v1/user/charges/{scope}/document`: a charge's report as a document: what it last said
/// and its logbook as the body, where it runs and how it fared in the frontmatter. A Station's
/// report is its charge's. Needs `charge.converse` on it, as the logbook does.
pub(crate) async fn document(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(scope): Path<String>,
) -> Result<axum::response::Response, ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let sources = sources(&gateway).await?;
    let Some((view, record)) = view(&gateway, &person, &sources, &scope).await else {
        return Err(ApiError::not_found());
    };
    if !view.can_converse {
        return Err(ApiError::forbidden());
    }
    let logbook = record.map(|record| record.logbook).unwrap_or_default();
    let operation = scope.strip_prefix("operation:").map(str::to_owned);
    let last = view.last_turn.clone();
    let draft = crate::documents::Draft::new("charge", operation.as_deref())
        .with_all_from(&view, &["can_converse", "can_interrupt", "last_turn"]);
    let document = crate::documents::compose(
        &gateway,
        person,
        draft.body(report_body(&scope, last.as_deref(), &logbook)),
    )
    .await?;
    Ok(crate::documents::respond(&headers, document))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ai6::directorates::registry::backend::*;
    use ai6::directorates::registry::charges::{ChargeLogEntry, ChargeUpdate};
    use reqwest::StatusCode;
    use serde_json::{Value, json};

    use crate::controls::tests::{Served, served_with};

    /// `operator-007` converses with G's charge and controls its Missions; `viewer-007` reads G
    /// only; `reader-007` reads Station `worker` only.
    const ROLES: &str = r#"
        [role.converser]
        actions = ["charge.converse", "mission.control"]

        [role.viewer]
        actions = ["mission.read"]

        [role.looker]
        actions = ["station.read"]

        [[rule]]
        subject = "person:operator-007"
        scope = "operation:G"
        role = "converser"

        [[rule]]
        subject = "person:viewer-007"
        scope = "operation:G"
        role = "viewer"

        [[rule]]
        subject = "person:viewer-007"
        scope = "station:worker"
        role = "looker"
    "#;

    async fn get(served: &Served, token: &str, path: &str) -> reqwest::Response {
        reqwest::Client::new()
            .get(format!("{}/v1/user/charges{path}", served.base))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    async fn served_charges() -> Served {
        let served = served_with(ROLES).await;
        for scope in ["operation:G", "station:worker", "operation:L"] {
            let record = served
                .registry
                .claim_charge(scope, "kg", "worker", Duration::from_secs(600))
                .unwrap();
            let mut update = ChargeUpdate::default();
            update.last_wake = Some(1_000.0);
            update.next_wake = Some(Some(4_600.0));
            update.context_tokens = Some(123_456);
            update.turn_at = Some(1_000.0);
            update.log = vec![ChargeLogEntry::new("turn", "woke on a timer", 1_000.0)];
            served
                .registry
                .update_charge(scope, "worker", record.fence, None, update)
                .unwrap();
        }
        served
    }

    #[tokio::test]
    async fn a_person_lists_the_charges_they_may_see_with_what_they_may_do() {
        let served = served_charges().await;

        let operator: Vec<Value> = get(&served, &served.operator, "")
            .await
            .json()
            .await
            .unwrap();
        let scopes: Vec<&str> = operator
            .iter()
            .map(|c| c["scope"].as_str().unwrap())
            .collect();
        assert_eq!(scopes, ["operation:G"], "no other scope is theirs");
        let charge = &operator[0];
        assert_eq!(charge["agent"], "kg");
        assert_eq!(charge["station"], "worker");
        assert_eq!(charge["held"], true);
        assert_eq!(charge["last_wake"], 1_000.0);
        assert_eq!(charge["next_wake"], 4_600.0);
        assert_eq!(charge["context_tokens"], 123_456);
        assert_eq!(charge["last_turn"], "woke on a timer");
        assert_eq!(charge["can_converse"], true);
        assert_eq!(charge["can_interrupt"], true);

        // Reading shows a charge and offers no control.
        let viewer: Vec<Value> = get(&served, &served.viewer, "").await.json().await.unwrap();
        let scopes: Vec<&str> = viewer
            .iter()
            .map(|c| c["scope"].as_str().unwrap())
            .collect();
        assert_eq!(scopes, ["operation:G", "station:worker"]);
        assert!(viewer.iter().all(|c| c["can_converse"] == false));
        assert!(viewer.iter().all(|c| c["can_interrupt"] == false));

        let stranger = get(&served, "not-a-token", "").await;
        assert_eq!(stranger.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn the_logbook_needs_charge_converse_and_says_a_lapsed_lease_is_not_held() {
        let served = served_charges().await;
        let shown = get(&served, &served.operator, "/operation:G").await;
        assert_eq!(shown.status(), StatusCode::OK);
        let shown: Value = shown.json().await.unwrap();
        assert_eq!(shown["logbook"][0]["kind"], "turn");
        assert_eq!(shown["logbook"][0]["text"], "woke on a timer");

        assert_eq!(
            get(&served, &served.viewer, "/operation:G").await.status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            get(&served, &served.viewer, "/operation:L").await.status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            get(&served, &served.operator, "/not-a-scope")
                .await
                .status(),
            StatusCode::NOT_FOUND
        );

        served
            .registry
            .claim_charge("operation:G", "kg", "worker", Duration::ZERO)
            .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        let lapsed: Vec<Value> = get(&served, &served.operator, "")
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(lapsed[0]["held"], false);
        assert!(lapsed[0].get("station").is_none());
    }
    async fn post_acknowledge(served: &Served, token: &str, scope: &str) -> reqwest::Response {
        reqwest::Client::new()
            .post(format!(
                "{}/v1/user/charges/{scope}/acknowledge",
                served.base
            ))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_person_who_may_control_a_charge_acknowledges_its_failed_turns_and_it_is_audited() {
        let served = served_charges().await;
        let mut failed = ChargeUpdate::default().turn_ended(true);
        failed.log = vec![ChargeLogEntry::new(
            "turn",
            "woke for a timer; the turn ended failed: the model refused",
            2_000.0,
        )];
        served
            .registry
            .update_charge("operation:G", "worker", 1, None, failed)
            .unwrap();

        // Reading shows no control; a charge that is not theirs is not there to acknowledge.
        assert_eq!(
            post_acknowledge(&served, &served.viewer, "operation:G")
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            post_acknowledge(&served, &served.operator, "operation:L")
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            served
                .registry
                .charge("operation:G")
                .unwrap()
                .unwrap()
                .failed_turns,
            1
        );

        let answer = post_acknowledge(&served, &served.operator, "operation:G").await;
        assert_eq!(answer.status(), StatusCode::OK);
        let answer: Value = answer.json().await.unwrap();
        assert_eq!(answer["scope"], "operation:G");
        let record = served.registry.charge("operation:G").unwrap().unwrap();
        assert_eq!(record.failed_turns, 0);
        assert_eq!(record.logbook.last().unwrap().kind, "acknowledged");
        let audited: Vec<_> = served
            .registry
            .list_audit(100)
            .unwrap()
            .into_iter()
            .filter(|audit| audit.action == "charge.acknowledge")
            .collect();
        assert_eq!(audited.len(), 1);
        assert_eq!(audited[0].target, "operation:G");
    }

    async fn post_wake(served: &Served, token: &str, scope: &str) -> reqwest::Response {
        reqwest::Client::new()
            .post(format!("{}/v1/user/charges/{scope}/wake", served.base))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_person_who_may_control_a_charge_wakes_it_now_once_and_it_is_audited() {
        let served = served_charges().await;

        // Reading shows no control; a charge that is not theirs is not there to wake.
        assert_eq!(
            post_wake(&served, &served.viewer, "operation:G")
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            post_wake(&served, &served.operator, "operation:L")
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            post_wake(&served, "not-a-token", "operation:G")
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let waiting = |served: &Served| {
            served
                .registry
                .charge("operation:G")
                .unwrap()
                .unwrap()
                .controls
        };
        assert!(waiting(&served).is_empty(), "a refused ask leaves nothing");

        let first: Value = post_wake(&served, &served.operator, "operation:G")
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(first["state"], "requested");
        assert_eq!(first["held"], true);
        let waits = waiting(&served);
        assert_eq!(waits.len(), 1);
        assert_eq!(first["control"], waits[0].id.as_str());
        assert!(waits[0].note.is_empty());

        // The next ask before the Station takes the first is answered by it.
        let second: Value = post_wake(&served, &served.operator, "operation:G")
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(
            (&second["state"], &second["control"]),
            (&json!("pending"), &first["control"])
        );
        assert_eq!(waiting(&served).len(), 1);

        // The Station takes it and begins the turn: a further ask is reported, never doubled.
        served
            .registry
            .update_charge(
                "operation:G",
                "worker",
                1,
                None,
                ChargeUpdate::default()
                    .took_controls(vec![waits[0].id.clone()])
                    .running(2_000.0),
            )
            .unwrap();
        let running: Value = post_wake(&served, &served.operator, "operation:G")
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(running["state"], "running");
        assert_eq!(running["running_since"], 2_000.0);
        assert!(running.get("control").is_none());
        assert!(waiting(&served).is_empty());
        let listed: Vec<Value> = get(&served, &served.operator, "")
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(listed[0]["running"], true);

        // Every ask is audited with who made it, the refused ones apart.
        let audited: Vec<_> = served
            .registry
            .list_audit(100)
            .unwrap()
            .into_iter()
            .filter(|audit| audit.action == "charge.wake")
            .collect();
        assert_eq!(audited.len(), 3, "{audited:?}");
        assert!(audited.iter().all(|audit| audit.target == "operation:G"));
        assert!(audited.iter().all(|audit| !audit.actor.is_empty()));
    }

    async fn post_restart(served: &Served, token: &str, scope: &str) -> reqwest::Response {
        reqwest::Client::new()
            .post(format!("{}/v1/user/charges/{scope}/restart", served.base))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_person_without_the_scopes_control_is_refused_a_restart_and_it_is_audited_when_allowed()
     {
        let served = served_charges().await;
        // Reading is not controlling; a charge that is not theirs is not there to restart.
        assert_eq!(
            post_restart(&served, &served.viewer, "operation:G")
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            post_restart(&served, &served.operator, "operation:L")
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            post_restart(&served, "not-a-token", "operation:G")
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let waiting = |served: &Served| {
            served
                .registry
                .charge("operation:G")
                .unwrap()
                .unwrap()
                .controls
        };
        assert!(waiting(&served).is_empty(), "a refused ask leaves nothing");
        assert!(
            served
                .registry
                .list_audit(100)
                .unwrap()
                .iter()
                .all(|audit| audit.action != "charge.restart"),
            "a refused ask is not a restart"
        );

        let first: Value = post_restart(&served, &served.operator, "operation:G")
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(first["state"], "requested");
        let waits = waiting(&served);
        assert_eq!(waits.len(), 1);
        assert!(waits[0].restart, "{waits:?}");
        assert_eq!(first["control"], waits[0].id.as_str());

        // A second ask while one waits is answered by it, and a wake is a different control.
        let second: Value = post_restart(&served, &served.operator, "operation:G")
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(
            (&second["state"], &second["control"]),
            (&json!("pending"), &first["control"])
        );
        let woken: Value = post_wake(&served, &served.operator, "operation:G")
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(woken["state"], "requested", "a restart is not a wake");
        assert_eq!(waiting(&served).len(), 2);

        let audited: Vec<_> = served
            .registry
            .list_audit(100)
            .unwrap()
            .into_iter()
            .filter(|audit| audit.action == "charge.restart")
            .collect();
        assert_eq!(audited.len(), 2, "{audited:?}");
        assert!(audited.iter().all(|audit| audit.target == "operation:G"));
        assert!(audited.iter().all(|audit| !audit.actor.is_empty()));
    }

    #[tokio::test]
    async fn a_charge_shows_the_messages_queued_for_its_agent_that_no_turn_has_taken() {
        use ai6::directorates::registry::cables::{
            Cable, CableDraft, CableRecipient, CableScope, CableState, CableTarget,
        };
        let served = served_charges().await;
        let listed: Vec<Value> = get(&served, &served.operator, "")
            .await
            .json()
            .await
            .unwrap();
        let agent = listed[0]["agent"].as_str().unwrap().to_owned();
        assert!(
            listed[0].get("pending_messages").is_none(),
            "none waits: {}",
            listed[0]
        );

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        let send = |id: &str, to: &str| {
            let cable = Cable::try_new(
                CableDraft::new(
                    "007".into(),
                    "G".into(),
                    "worker".into(),
                    CableTarget::try_new(CableScope::Agent, Some(to.into())).unwrap(),
                    "please look at the build".into(),
                    vec![CableRecipient::try_new(to.into(), None, CableState::Queued).unwrap()],
                    id.into(),
                    id.into(),
                    now - 1.0,
                    now + 3_600.0,
                ),
                &Default::default(),
            )
            .unwrap();
            served.registry.submit_cable(&cable).unwrap();
        };
        send("cable-1", &agent);
        send("cable-2", "someone-else");
        let listed: Vec<Value> = get(&served, &served.operator, "")
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(listed[0]["pending_messages"], 1, "{}", listed[0]);
        assert!(listed[0].get("pending_messages_more").is_none());
    }
}
