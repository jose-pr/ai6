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
use serde_json::{Value, json};

use super::PeerService;
use crate::station::pairing_wire::PairingDevice;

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

fn refused(status: u16, message: &str) -> Response {
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (code, Json(json!({ "error": message }))).into_response()
}

fn device_json(device: &PairingDevice) -> Value {
    json!({
        "id": device.id,
        "source": device.source,
        "label": device.label,
        "expires": device.expires,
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
    match peers.show_pin("local") {
        Ok(shown) => Json(json!({
            "pin": shown.pin,
            "expires": shown.expires,
        }))
        .into_response(),
        Err((code, message)) => refused(code, &message),
    }
}

async fn clear_pin(State(peers): State<Arc<PeerService>>) -> StatusCode {
    peers.clear_pin();
    StatusCode::NO_CONTENT
}

async fn device(State(peers): State<Arc<PeerService>>, Path(code): Path<String>) -> Response {
    match peers.find_device("local", APPROVER, &code) {
        Ok(device) => Json(device_json(&device)).into_response(),
        Err((code, message)) => refused(code, &message),
    }
}

async fn approve(State(peers): State<Arc<PeerService>>, Path(code): Path<String>) -> Response {
    match peers.decide_device("local", APPROVER, &code, None, true) {
        Ok(device) => Json(device_json(&device)).into_response(),
        Err((code, message)) => refused(code, &message),
    }
}

async fn deny(State(peers): State<Arc<PeerService>>, Path(code): Path<String>) -> Response {
    match peers.decide_device("local", APPROVER, &code, None, false) {
        Ok(device) => Json(device_json(&device)).into_response(),
        Err((code, message)) => refused(code, &message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_refusal_and_a_device_are_fixed_text() {
        let (parts, body) = refused(409, "turn it on").into_parts();
        let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        let device = PairingDevice {
            station_id: "hq".to_owned(),
            id: "sha256:aa".to_owned(),
            source: Some("192.0.2.1:7".to_owned()),
            label: "a joiner".to_owned(),
            expires: 1700.5,
        };
        let anonymous = PairingDevice {
            source: None,
            ..device.clone()
        };
        let text = format!(
            "{} {}\n{}\n{}\n",
            parts.status.as_u16(),
            String::from_utf8(body.to_vec()).unwrap(),
            device_json(&device),
            device_json(&anonymous),
        );
        assert_eq!(
            text,
            "409 {\"error\":\"turn it on\"}\n\
             {\"id\":\"sha256:aa\",\"source\":\"192.0.2.1:7\",\"label\":\"a joiner\",\"expires\":1700.5}\n\
             {\"id\":\"sha256:aa\",\"source\":null,\"label\":\"a joiner\",\"expires\":1700.5}\n"
        );
    }
}
