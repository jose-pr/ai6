// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `/internal/pairing`: where a person at this Station decides who joins. The routes sit behind
//! the Station API's bearer token like every `/internal` route; `ai6 peer pin`, `pending`,
//! `approve` and `deny` call them.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use coqui_peer_tls::pair::{PairRefusal, PairingError, PendingDevice};
use serde_json::{Value, json};

use super::PeerService;

/// Who a decision is counted for when a wrong code is entered: the person at this Station.
const APPROVER: &str = "local";

/// The pairing routes of `peers`.
pub(crate) fn routes<S: Clone + Send + Sync + 'static>(peers: Arc<PeerService>) -> Router<S> {
    Router::new()
        .route("/internal/pairing", get(status))
        .route("/internal/pairing/pin", post(show_pin).delete(clear_pin))
        .route("/internal/pairing/devices/{code}", get(device))
        .route("/internal/pairing/devices/{code}/approve", post(approve))
        .route("/internal/pairing/devices/{code}/deny", post(deny))
        .with_state(peers)
}

fn unix(time: SystemTime) -> f64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64())
}

fn refused(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

fn failure(error: &PairingError) -> Response {
    match error {
        PairingError::Refused(PairRefusal::Throttled) => refused(
            StatusCode::TOO_MANY_REQUESTS,
            "too many wrong codes; wait and try again",
        ),
        PairingError::Refused(PairRefusal::Expired) => {
            refused(StatusCode::GONE, "that code expired")
        }
        PairingError::Refused(_) => refused(
            StatusCode::NOT_FOUND,
            "no Station is waiting with that code",
        ),
        PairingError::Local(_) => refused(StatusCode::BAD_REQUEST, "that is not a code"),
        _ => refused(StatusCode::INTERNAL_SERVER_ERROR, "pairing failed"),
    }
}

fn device_json(device: &PendingDevice) -> Value {
    json!({
        "id": device.peer.to_string(),
        "source": device.source.map(|source| source.to_string()),
        "label": device.label,
        "expires": unix(device.expires),
    })
}

async fn status(State(peers): State<Arc<PeerService>>) -> Json<Value> {
    let desk = peers.desk();
    let options = desk.options();
    Json(json!({
        "id": peers.id().to_string(),
        "listen": peers.listen().to_string(),
        "options": {
            "invitation": options.invitation,
            "device": options.device,
            "pin": options.pin,
            "pin_attempts": options.pin_attempts,
        },
        "pin": desk.shown_pin().map(|shown| json!({
            "pin": shown.pin.as_str(),
            "expires": unix(shown.expires),
        })),
        "slots": desk.slots().iter().map(|slot| json!({
            "slot": slot.slot,
            "id": slot.peer.to_string(),
            "source": slot.source.map(|source| source.to_string()),
            "expires": unix(slot.expires),
        })).collect::<Vec<_>>(),
    }))
}

async fn show_pin(State(peers): State<Arc<PeerService>>) -> Response {
    let desk = peers.desk();
    if !desk.options().pin {
        return refused(
            StatusCode::CONFLICT,
            "pairing by PIN is off: set `peers.pin = true` in the `station` record",
        );
    }
    match desk.show_pin() {
        Ok(shown) => Json(json!({
            "pin": shown.pin.as_str(),
            "expires": unix(shown.expires),
        }))
        .into_response(),
        Err(_) => refused(StatusCode::INTERNAL_SERVER_ERROR, "no PIN could be made"),
    }
}

async fn clear_pin(State(peers): State<Arc<PeerService>>) -> StatusCode {
    peers.desk().clear_pin();
    StatusCode::NO_CONTENT
}

async fn device(State(peers): State<Arc<PeerService>>, Path(code): Path<String>) -> Response {
    match peers.desk().find_device(APPROVER, &code) {
        Ok(device) => Json(device_json(&device)).into_response(),
        Err(error) => failure(&error),
    }
}

async fn approve(State(peers): State<Arc<PeerService>>, Path(code): Path<String>) -> Response {
    decide(&peers, &code, true)
}

async fn deny(State(peers): State<Arc<PeerService>>, Path(code): Path<String>) -> Response {
    decide(&peers, &code, false)
}

fn decide(peers: &PeerService, code: &str, approved: bool) -> Response {
    let desk = peers.desk();
    let device = match desk.find_device(APPROVER, code) {
        Ok(device) => device,
        Err(error) => return failure(&error),
    };
    let settled = if approved {
        desk.approve(&device)
    } else {
        desk.deny(&device)
    };
    match settled {
        Ok(()) => Json(device_json(&device)).into_response(),
        Err(error) => failure(&error),
    }
}
