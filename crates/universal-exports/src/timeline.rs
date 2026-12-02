//! The Operation activity timeline: one authorized, redacted, cursor-paginated view of what
//! changed across an Operation.
//!
//! Items come from two durable sources in the shared Registry: the activity events
//! (`ai6::TimelineEvent`: lifecycle transitions, control outcomes, Cables sent, Sleeper
//! authorizations) and the audit records (Mission requests and controls, proposal
//! decisions, Agent role, quarantine and Station settings changes). Live terminal frames
//! are never part of it.

use ai6::TimelineDetailKey;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use ai6::{AuditRecord, AuthorizationRequest, Authorizer, TimelineDetail, TimelineEvent};
use ai6_diptel::{MissionId, OperationId};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};

use crate::controls::ControlStatus;
use crate::{ApiError, Gateway, authorize_operation_action, bearer, resolve_user, unix_timestamp};

/// Audit actions whose target is a Mission ID.
const MISSION_AUDITS: [&str; 6] = [
    "mission.create.requested",
    "mission.cancel",
    "mission.retry",
    "mission.resume",
    "mission.rename",
    "run.interrupt",
];

/// One entry of an Operation's activity timeline: metadata only.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineItem {
    /// Stable identity: `event:<id>` for an activity event, `audit:<id>` for an audit record.
    pub id: String,
    /// When it happened, as Unix seconds.
    pub at: f64,
    /// `lifecycle`, `control`, `cable`, `sleeper` or `audit`.
    pub kind: String,
    /// What happened: a Mission state, `<action>.<outcome>`, `sent`, `authorized`,
    /// `revoked`, or the audit action.
    pub action: String,
    /// The Operation whose timeline this is.
    pub operation_id: String,
    /// The Station involved, when known.
    pub station_id: Option<String>,
    /// The Mission involved, when there is one: its UID.
    pub mission_id: Option<String>,
    /// What that Mission is called now.
    pub handle: Option<String>,
    /// The Run involved, when there is one.
    pub run_id: Option<String>,
    /// Who acted: a person ID or an Agent codename.
    pub actor: Option<String>,
    /// An audit record's target: a Mission, proposal, role, Agent or setting name.
    pub target: Option<String>,
    /// Further safe identifiers and names.
    pub detail: TimelineDetail,
}

/// One page of a timeline, newest first.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelinePage {
    /// The Operation.
    pub operation_id: String,
    /// At most the requested number of items, newest first.
    pub items: Vec<TimelineItem>,
    /// Pass back as `cursor` for the next, older page; absent on the last page.
    pub next_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TimelineQuery {
    cursor: Option<String>,
    mission: Option<String>,
    limit: Option<usize>,
}

/// Text from a record as the timeline shows it: no control characters, bounded.
fn clean(value: &str, chars: usize) -> String {
    value
        .chars()
        .filter(|character| !character.is_control())
        .take(chars)
        .collect()
}

fn clean_option(value: Option<&str>, chars: usize) -> Option<String> {
    value
        .map(|value| clean(value, chars))
        .filter(|value| !value.is_empty())
}

fn from_event(event: TimelineEvent, chars: usize) -> TimelineItem {
    TimelineItem {
        id: format!("event:{}", event.id),
        at: event.at,
        kind: clean(&event.kind, chars),
        action: clean(&event.action, chars),
        operation_id: clean(&event.operation, chars),
        station_id: clean_option(event.station.as_deref(), chars),
        mission_id: clean_option(event.mission.as_deref(), chars),
        handle: None,
        run_id: clean_option(event.run.as_deref(), chars),
        actor: clean_option(event.actor.as_deref(), chars),
        target: None,
        detail: event
            .detail
            .iter()
            .map(|(key, value)| {
                (
                    TimelineDetailKey::from_name(clean(key.as_str(), chars)),
                    clean(value, chars),
                )
            })
            .collect(),
    }
}

fn from_audit(record: &AuditRecord, operation: &str, chars: usize) -> TimelineItem {
    TimelineItem {
        id: format!("audit:{}", record.id),
        at: record.at,
        kind: "audit".to_owned(),
        action: clean(&record.action, chars),
        operation_id: operation.to_owned(),
        station_id: clean_option(
            record
                .resource
                .as_deref()
                .and_then(|resource| resource.strip_prefix("station:")),
            chars,
        ),
        mission_id: MISSION_AUDITS
            .contains(&record.action.as_str())
            .then(|| clean(&record.target, chars)),
        handle: None,
        run_id: None,
        actor: clean_option(Some(&record.actor), chars),
        target: clean_option(Some(&record.target), chars),
        detail: TimelineDetail::default(),
    }
}

/// An opaque position: the item's time bits and identity.
fn cursor_of(item: &TimelineItem) -> String {
    format!("{:016x}.{}", item.at.to_bits(), item.id)
}

fn parse_cursor(cursor: &str) -> Option<(f64, String)> {
    let (bits, id) = cursor.split_once('.')?;
    if bits.len() != 16 || id.is_empty() || id.len() > 300 {
        return None;
    }
    let at = f64::from_bits(u64::from_str_radix(bits, 16).ok()?);
    at.is_finite().then(|| (at, id.to_owned()))
}

/// Newest first; ties broken by identity so the order never changes between pages.
fn newer_first(left: &TimelineItem, right: &TimelineItem) -> std::cmp::Ordering {
    right
        .at
        .total_cmp(&left.at)
        .then_with(|| right.id.cmp(&left.id))
}

pub(crate) async fn operation_timeline(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(operation_id): Path<String>,
    Query(query): Query<TimelineQuery>,
) -> Result<Json<TimelinePage>, ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    let table = &gateway.config.unex().timeline;
    let limit = query
        .limit
        .unwrap_or_else(|| usize::try_from(table.page).unwrap_or(usize::MAX));
    if limit == 0 || !table.max_page.allows(limit) {
        return Err(ApiError::bad_request());
    }
    let mission = query
        .mission
        .map(MissionId::new)
        .transpose()
        .map_err(|_| ApiError::bad_request())?;
    let mission = match mission {
        Some(mission) => Some(crate::mission_key(&gateway, mission.as_str()).await?),
        None => None,
    };
    let cursor = query
        .cursor
        .as_deref()
        .map(|cursor| parse_cursor(cursor).ok_or_else(ApiError::bad_request))
        .transpose()?;
    authorize_operation_action(&gateway, person.clone(), &operation, "audit.read").await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let authorizer = gateway.authorizer()?;
    let operation = operation.to_string();
    let chars = table.text_chars.or_max();
    let page = tokio::task::spawn_blocking(move || {
        let mut items = registry
            .timeline_events(&operation)
            .map_err(|_| ApiError::internal())?
            .into_iter()
            .map(|event| from_event(event, chars))
            .collect::<Vec<_>>();
        let hosts = registry
            .stations(Duration::MAX)
            .map_err(|_| ApiError::internal())?
            .into_iter()
            .filter(|station| {
                ai6_diptel::station::CheckIn::read(station.info())
                    .operations
                    .contains(&operation)
            })
            .map(|station| format!("station:{}", station.station()))
            .collect::<BTreeSet<_>>();
        let mut station_access = BTreeMap::new();
        for record in registry.audit_records().map_err(|_| ApiError::internal())? {
            let visible = if record.operation == operation {
                true
            } else if let Some(resource) = record.resource.as_ref()
                && record.operation.is_empty()
                && hosts.contains(resource)
            {
                // A Station's own records are shown only to who may read that Station's.
                match station_access.get(resource) {
                    Some(allowed) => *allowed,
                    None => {
                        let allowed = authorizer
                            .authorize(AuthorizationRequest {
                                person: person.clone(),
                                action: "audit.read".to_owned(),
                                resource: resource.clone(),
                                ancestors: Vec::new(),
                            })
                            .map_err(|_| ApiError::internal())?
                            .allowed;
                        station_access.insert(resource.clone(), allowed);
                        allowed
                    }
                }
            } else {
                false
            };
            if visible {
                items.push(from_audit(&record, &operation, chars));
            }
        }
        if let Some(mission) = &mission {
            items.retain(|item| item.mission_id.as_ref() == Some(mission));
        }
        items.sort_by(newer_first);
        if let Some((at, id)) = &cursor {
            items.retain(|item| {
                item.at
                    .total_cmp(at)
                    .then_with(|| item.id.as_str().cmp(id.as_str()))
                    .is_lt()
            });
        }
        let next_cursor = (items.len() > limit).then(|| cursor_of(&items[limit - 1]));
        items.truncate(limit);
        let mut handles = BTreeMap::new();
        for item in &mut items {
            if let Some(mission) = &item.mission_id {
                item.handle = handles
                    .entry(mission.clone())
                    .or_insert_with(|| {
                        registry
                            .resolve_mission(mission)
                            .ok()
                            .flatten()
                            .map(|found| found.handle)
                    })
                    .clone();
            }
        }
        Ok::<_, ApiError>(TimelinePage {
            operation_id: operation,
            items,
            next_cursor,
        })
    })
    .await
    .map_err(|_| ApiError::internal())??;
    Ok(Json(page))
}

/// Records a control's outcome in its Operation's timeline; the control stands either way.
pub(crate) async fn record_control(gateway: &Gateway, status: &ControlStatus) {
    let Some(registry) = gateway.registry.clone() else {
        return;
    };
    let Ok(at) = unix_timestamp() else {
        return;
    };
    let mut event = TimelineEvent::new(
        "control",
        format!("{}.{}", status.action, status.status),
        status.operation_id.clone(),
        status.finished_at.unwrap_or(at),
    )
    .station(status.station_id.clone())
    .mission(status.mission_id.clone())
    .actor(status.requested_by.clone())
    .detail(TimelineDetailKey::Control, status.control_id.clone());
    if let Some(run) = &status.run_id {
        event = event.run(run.clone());
    }
    if let Some(agent) = &status.agent {
        event = event.detail(TimelineDetailKey::Agent, agent.clone());
    }
    if let Some(state) = &status.state {
        event = event.detail(TimelineDetailKey::State, state.clone());
    }
    if let Some(reason) = &status.reason {
        event = event.detail(
            TimelineDetailKey::Reason,
            clean(reason, gateway.config.unex().timeline.text_chars.or_max()),
        );
    }
    let _ = tokio::task::spawn_blocking(move || registry.record_event(&event)).await;
}

/// A Run's lifecycle transition as the gateway saw it.
pub(crate) struct Transition {
    pub(crate) operation: String,
    pub(crate) mission: String,
    pub(crate) run: String,
    pub(crate) state: String,
    pub(crate) station: Option<String>,
    pub(crate) at: f64,
}

/// Records a lifecycle transition; publication stands either way.
pub(crate) async fn record_transition(gateway: &Gateway, transition: Transition) {
    let Some(registry) = gateway.registry.clone() else {
        return;
    };
    let mut event = TimelineEvent::new(
        "lifecycle",
        transition.state,
        transition.operation,
        transition.at,
    )
    .mission(transition.mission)
    .run(transition.run);
    if let Some(station) = transition.station {
        event = event.station(station);
    }
    let _ = tokio::task::spawn_blocking(move || registry.record_event(&event)).await;
}

#[cfg(test)]
mod tests {
    use ai6::directorates::registry::backend::*;
    use ai6::{AuditRecord, TimelineEvent};
    use axum::http::StatusCode;

    use crate::controls::tests::{STATION_TOKEN, Served, ask, report, served, take};

    async fn timeline(served: &Served, token: &str, query: &str) -> reqwest::Response {
        reqwest::Client::new()
            .get(format!(
                "{}/v1/user/operations/G/timeline{query}",
                served.base
            ))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }

    async fn page(served: &Served, token: &str, query: &str) -> serde_json::Value {
        let response = timeline(served, token, query).await;
        assert_eq!(response.status(), StatusCode::OK);
        response.json().await.unwrap()
    }

    async fn publish(served: &Served, path: &str, body: Vec<u8>, json: bool) {
        let mut request = reqwest::Client::new()
            .post(format!("{}/v1/station/runs/run-g/{path}", served.base))
            .bearer_auth(STATION_TOKEN)
            .body(body);
        if json {
            request = request.header("content-type", "application/json");
        }
        assert_eq!(request.send().await.unwrap().status(), StatusCode::ACCEPTED);
    }

    fn lifecycle(state: &str) -> Vec<u8> {
        serde_json::json!({"operation_id": "G", "mission_id": "mission-g", "state": state})
            .to_string()
            .into_bytes()
    }

    fn ids(page: &serde_json::Value) -> Vec<String> {
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect()
    }

    #[tokio::test]
    async fn the_timeline_correlates_lifecycle_controls_and_audit_without_content() {
        let served = served().await;
        publish(&served, "lifecycle/1", lifecycle("working"), true).await;
        publish(&served, "lifecycle/2", lifecycle("working"), true).await;
        publish(&served, "terminal/3", b"TERMINAL-SECRET".to_vec(), false).await;
        publish(&served, "lifecycle/4", lifecycle("blocked"), true).await;
        let asked = ask(
            &served,
            &served.operator,
            "G",
            "mission-g",
            serde_json::json!({
                "action": "resume",
                "message": "carry on, MESSAGE-SECRET",
                "idempotency_key": "resume-1"
            }),
        )
        .await;
        assert_eq!(asked.status(), StatusCode::ACCEPTED);
        let control = take(&served, "worker").await.unwrap();
        assert_eq!(
            report(
                &served,
                control.control_id().as_str(),
                serde_json::json!({
                    "station": "worker", "outcome": "applied", "state": "working", "reason": null
                }),
            )
            .await,
            StatusCode::NO_CONTENT
        );
        served
            .registry
            .record_event(&TimelineEvent::new("sleeper", "authorized", "L", 5.0))
            .unwrap();
        served
            .registry
            .record_audit(&AuditRecord {
                id: "settings-1".to_owned(),
                actor: "operator-007".to_owned(),
                action: "station.settings.update".to_owned(),
                operation: String::new(),
                resource: Some("station:worker".to_owned()),
                target: "max_concurrent_missions".to_owned(),
                at: 6.0,
            })
            .unwrap();

        let viewed = page(&served, &served.viewer, "").await;
        let text = viewed.to_string();
        assert!(!text.contains("SECRET"), "{text}");
        let items = viewed["items"].as_array().unwrap();
        let actions = items
            .iter()
            .map(|item| {
                (
                    item["kind"].as_str().unwrap(),
                    item["action"].as_str().unwrap(),
                )
            })
            .collect::<Vec<_>>();
        // Newest first; a repeated state is not a second transition; another Operation's
        // events and Station records the viewer may not read stay out.
        assert_eq!(
            actions,
            [
                ("control", "resume.applied"),
                ("audit", "mission.resume"),
                ("lifecycle", "blocked"),
                ("lifecycle", "working"),
            ]
        );
        assert!(
            items
                .iter()
                .all(|item| item["mission_id"] == "mission-g" && item["operation_id"] == "G")
        );
        assert_eq!(items[0]["station_id"], "worker");
        assert_eq!(items[0]["actor"], "operator-007");
        assert_eq!(items[0]["detail"]["state"], "working");
        assert_eq!(items[2]["run_id"], "run-g");
        assert_eq!(viewed["next_cursor"], serde_json::Value::Null);

        // The operator may read the Station's records too.
        let operated = page(&served, &served.operator, "").await;
        assert!(operated["items"].as_array().unwrap().iter().any(|item| {
            item["action"] == "station.settings.update" && item["station_id"] == "worker"
        }));

        let filtered = page(&served, &served.viewer, "?mission=mission-g").await;
        assert_eq!(ids(&filtered), ids(&viewed));
        let other = page(&served, &served.viewer, "?mission=mission-x").await;
        assert!(ids(&other).is_empty());
    }

    #[tokio::test]
    async fn pages_follow_the_cursor_without_gaps_or_repeats() {
        let served = served().await;
        for (index, at) in [10.0, 20.0, 20.0, 30.0, 40.0, 50.0, 60.0]
            .into_iter()
            .enumerate()
        {
            let mut event = TimelineEvent::new("lifecycle", "working", "G", at)
                .mission("mission-g")
                .run("run-g");
            event.id = format!("event-{index}");
            served.registry.record_event(&event).unwrap();
        }
        let everything = ids(&page(&served, &served.viewer, "?limit=200").await);
        assert_eq!(everything.len(), 7);

        let mut seen = Vec::new();
        let mut query = "?limit=3".to_owned();
        loop {
            let current = page(&served, &served.viewer, &query).await;
            seen.extend(ids(&current));
            if seen.len() == 3 {
                // A newer event arriving between pages does not shift the older ones.
                served
                    .registry
                    .record_event(&TimelineEvent::new("lifecycle", "done", "G", 99.0))
                    .unwrap();
            }
            match current["next_cursor"].as_str() {
                Some(cursor) => query = format!("?limit=3&cursor={cursor}"),
                None => break,
            }
        }
        assert_eq!(seen, everything);

        for invalid in ["?limit=0", "?limit=201", "?cursor=nonsense", "?unknown=1"] {
            assert_eq!(
                timeline(&served, &served.viewer, invalid).await.status(),
                StatusCode::BAD_REQUEST,
                "{invalid}"
            );
        }
    }

    #[tokio::test]
    async fn another_operations_timeline_is_refused() {
        let served = served().await;
        let refused = reqwest::Client::new()
            .get(format!("{}/v1/user/operations/L/timeline", served.base))
            .bearer_auth(&served.viewer)
            .send()
            .await
            .unwrap();
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        let anonymous = reqwest::Client::new()
            .get(format!("{}/v1/user/operations/G/timeline", served.base))
            .send()
            .await
            .unwrap();
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn version_one_timeline_detail_keeps_its_wire_bytes() {
        let stored = r#"{"id":"fixed","at":1.0,"kind":"control","action":"cancel.applied","operation":"G","mission":"m-1","detail":{"agent":"ada","control":"c-1","state":"abandoned"}}"#;
        let event: TimelineEvent = serde_json::from_str(stored).unwrap();
        assert_eq!(serde_json::to_string(&event).unwrap(), stored);

        let served = served().await;
        served.registry.record_event(&event).unwrap();
        let response = timeline(&served, &served.viewer, "?mission=m-1").await;
        assert_eq!(response.status(), StatusCode::OK);
        let fixture = r#"{"operation_id":"G","items":[{"id":"event:fixed","at":1.0,"kind":"control","action":"cancel.applied","operation_id":"G","station_id":null,"mission_id":"m-1","handle":null,"run_id":null,"actor":null,"target":null,"detail":{"agent":"ada","control":"c-1","state":"abandoned"}}],"next_cursor":null}"#;
        assert_eq!(response.text().await.unwrap(), fixture);
        let page: super::TimelinePage = serde_json::from_str(fixture).unwrap();
        assert_eq!(serde_json::to_string(&page).unwrap(), fixture);
    }
}
