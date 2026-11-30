//! An MCP server's tools, listed on request, and the overlays each Station holds.
//!
//! The gateway starts no server and holds no secret: a person's request waits here until a
//! Station takes it (`GET /v1/station/mcp-tools/next`), starts the `[mcp.<name>]` command as a
//! Run would with the loadout secrets leased for the listing alone, and answers
//! (`POST /v1/station/mcp-tools/{id}/result`). The answer holds the server's own words about its
//! tools, which are data written by whoever wrote the server, and no secret value.
//!
//! Both user routes need `config.read`: on `config:mcp` to list a server's tools, on
//! `config:overlay` to read the overlays the Stations hold.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use ai6::{McpToolsAnswer, McpToolsRequest, OverlayReport};
use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{Notify, oneshot};

use crate::{ApiError, Gateway, bearer, resolve_user, resource_action_allowed};

/// Requests waiting for a Station, and the callers waiting for their answers.
#[derive(Default)]
pub(crate) struct McpTools {
    state: std::sync::Mutex<Book>,
    queued: Notify,
}

#[derive(Default)]
struct Book {
    queue: VecDeque<McpToolsRequest>,
    waiting: HashMap<String, oneshot::Sender<McpToolsAnswer>>,
}

impl McpTools {
    fn book(&self) -> std::sync::MutexGuard<'_, Book> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Queues `request` and waits up to `wait` for its answer; `None` when the queue is full or
    /// no Station answered in time.
    async fn ask(
        &self,
        request: McpToolsRequest,
        most: ai6::Limit,
        wait: Duration,
    ) -> Option<McpToolsAnswer> {
        let id = request.id.clone();
        let (answer, answered) = oneshot::channel();
        {
            let mut book = self.book();
            if !most.allows(book.waiting.len() + 1) {
                return None;
            }
            book.waiting.insert(id.clone(), answer);
            book.queue.push_back(request);
        }
        self.queued.notify_waiters();
        let answered = tokio::time::timeout(wait, answered).await;
        let mut book = self.book();
        book.waiting.remove(&id);
        book.queue.retain(|queued| queued.id != id);
        answered.ok()?.ok()
    }

    /// The oldest request `station` may take, waiting up to `wait` for one.
    async fn take(&self, station: &str, wait: Duration) -> Option<McpToolsRequest> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let notified = self.queued.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut book = self.book();
                let found = book.queue.iter().position(|request| {
                    request
                        .station
                        .as_deref()
                        .is_none_or(|asked| asked == station)
                });
                if let Some(request) = found.and_then(|index| book.queue.remove(index)) {
                    return Some(request);
                }
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return None;
            }
        }
    }

    /// Hands `answer` to whoever waits for request `id`; false when nobody does.
    fn answer(&self, id: &str, answer: McpToolsAnswer) -> bool {
        self.book()
            .waiting
            .remove(id)
            .is_some_and(|waiting| waiting.send(answer).is_ok())
    }
}

/// The resource the MCP server records are held on.
fn mcp_resource() -> String {
    format!(
        "config:{}",
        ai6::directorates::m::config::ConfigRecord::Mcp.name()
    )
}

/// The resource the overlay records are held on.
fn overlay_resource() -> String {
    format!(
        "config:{}",
        ai6::directorates::m::config::ConfigRecord::Overlay.name()
    )
}

/// The person `headers` names, once they hold `config.read` on `resource`.
async fn reader(
    gateway: &Gateway,
    headers: &HeaderMap,
    resource: String,
) -> Result<ai6::Person, ApiError> {
    let person = resolve_user(gateway, bearer(headers)?).await?;
    if resource_action_allowed(gateway, person.clone(), resource.clone(), "config.read").await? {
        Ok(person)
    } else {
        Err(ApiError::refused(
            StatusCode::FORBIDDEN,
            format!("this needs config.read on {resource}"),
        ))
    }
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Asked {
    /// The one Station to ask; any Station that can takes it otherwise.
    station_id: Option<String>,
}

/// `POST /v1/user/mcp/{name}/tools`: starts `[mcp.<name>]` on a Station, lists its tools and
/// stops it. The body may be `{"station_id": ID}`; the answer is `{server, station_id, at,
/// server_info, tools: [{name, description, input_schema}], error}`, with `error` the server's
/// own reason when it could not be listed. `404` when no such server is configured, `504` when no
/// Station answered in time. Needs `config.read` on `config:mcp`; every request is audited.
pub(crate) async fn tools(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(name): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let person = reader(&gateway, &headers, mcp_resource()).await?;
    let asked: Asked = if body.iter().all(u8::is_ascii_whitespace) {
        Asked::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| ApiError::bad_request())?
    };
    if asked
        .station_id
        .as_deref()
        .is_some_and(|id| !ai6::ConfigScope::is_plain(id))
    {
        return Err(ApiError::bad_request());
    }
    let source = gateway.roster.clone().ok_or_else(ApiError::unavailable)?;
    let wanted = name.clone();
    let configured = tokio::task::spawn_blocking(move || {
        source.definitions(
            ai6::directorates::m::config::ConfigRecord::Mcp,
            &ai6::ConfigScope::Global,
        )
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::unavailable())?
    .records
    .iter()
    .any(|(key, _)| *key == wanted);
    if !configured {
        return Err(ApiError::not_found());
    }
    write_audit(&gateway, &person, &name, asked.station_id.as_deref()).await?;
    let limits = crate::moneypenny::gateway_limits(&gateway);
    let request = McpToolsRequest {
        id: uuid::Uuid::new_v4().to_string(),
        server: name,
        station: asked.station_id,
    };
    let answer = gateway
        .mcp_tools
        .ask(request, limits.source_reads, limits.source_wait.0)
        .await;
    Ok(match answer {
        Some(answer) => Json(answer).into_response(),
        None => (
            StatusCode::GATEWAY_TIMEOUT,
            Json(
                json!({"error": "no Station answered the request for the server's tools in time"}),
            ),
        )
            .into_response(),
    })
}

async fn write_audit(
    gateway: &Gateway,
    person: &ai6::Person,
    server: &str,
    station: Option<&str>,
) -> Result<(), ApiError> {
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let target = match station {
        Some(station) => format!("mcp {server} (station:{station})"),
        None => format!("mcp {server}"),
    };
    let record = ai6::AuditRecord {
        id: format!("mcp-tools-{}", uuid::Uuid::new_v4().simple()),
        actor: crate::actor_of(person),
        action: "mcp.tools".to_owned(),
        operation: String::new(),
        resource: Some(mcp_resource()),
        target: crate::roster::bounded(&target, gateway.config.unex().text.roster_target_bytes),
        at: crate::unix_timestamp()?,
    };
    tokio::task::spawn_blocking(move || registry.record_audit(&record))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())
}

#[derive(Serialize)]
struct StationOverlays {
    station: String,
    overlays: Vec<OverlayReport>,
}

/// `GET /v1/user/overlays`: `{"stations": [{station, overlays: [{name, digest, commit?, skills,
/// has_bin, has_python, at}]}]}`, what each Station reported of its overlay store at its last
/// check-in; a Station that reports none is not listed. No path and no secret is in it. Needs
/// `config.read` on `config:overlay`.
pub(crate) async fn overlays(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    reader(&gateway, &headers, overlay_resource()).await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let stations = tokio::task::spawn_blocking(move || {
        let mut stations = Vec::new();
        for station in registry
            .stations(Duration::MAX)
            .map_err(|_| ApiError::internal())?
        {
            let Some(held) = station
                .info()
                .get("overlays")
                .and_then(serde_json::Value::as_array)
            else {
                continue;
            };
            let overlays = held
                .iter()
                .filter_map(|entry| serde_json::from_value::<OverlayReport>(entry.clone()).ok())
                .collect();
            stations.push(StationOverlays {
                station: station.station().to_owned(),
                overlays,
            });
        }
        stations.sort_by(|left, right| left.station.cmp(&right.station));
        Ok::<_, ApiError>(stations)
    })
    .await
    .map_err(|_| ApiError::internal())??;
    Ok(Json(json!({ "stations": stations })))
}

#[derive(Deserialize)]
pub(crate) struct StationQuery {
    station: Option<String>,
    wait_ms: Option<u64>,
}

/// `GET /v1/station/mcp-tools/next?station=&wait_ms=`: the oldest request this Station may take,
/// `204` when none comes within `wait_ms`, held to `[assistant.gateway] max_wait`.
pub(crate) async fn next(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(query): Query<StationQuery>,
) -> Result<Response, ApiError> {
    gateway
        .authenticate_station(bearer(&headers)?)
        .map_err(|_| ApiError::unauthorized())?;
    let station = query.station.ok_or_else(ApiError::bad_request)?;
    let most = crate::moneypenny::gateway_limits(&gateway).max_wait.0;
    let wait = Duration::from_millis(query.wait_ms.unwrap_or_default()).min(most);
    Ok(match gateway.mcp_tools.take(&station, wait).await {
        Some(request) => Json(request).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    })
}

/// `POST /v1/station/mcp-tools/{id}/result`: the Station's answer to request `id`, held to
/// `[assistant.gateway] source_answer_bytes`; `404` when nobody waits for it any more.
pub(crate) async fn result(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Result<StatusCode, ApiError> {
    gateway
        .authenticate_station(bearer(&headers)?)
        .map_err(|_| ApiError::unauthorized())?;
    let most = crate::moneypenny::gateway_limits(&gateway).source_answer_bytes;
    let bytes = axum::body::to_bytes(body, most.or_max())
        .await
        .map_err(|_| ApiError::payload_too_large())?;
    let answer: McpToolsAnswer =
        serde_json::from_slice(&bytes).map_err(|_| ApiError::bad_request())?;
    if gateway.mcp_tools.answer(&id, answer) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found())
    }
}
