//! Operator peer-pairing relay over the Station's Universal Exports link.
//!
//! Universal Exports relays authorized `station.enroll` requests (`GET /v1/station/pairing/next`,
//! `POST /v1/station/pairing/{id}/result`) to the target Station. When this Station has a peer
//! listener, it executes the request against its `PeerService`; otherwise `Status` still reports
//! effective `[peers]` policy and `listening = false`, and mutating operations refuse cleanly.

use std::sync::atomic::Ordering;

use serde::Serialize;

use super::{DaemonState, Peers};
use crate::station::pairing_wire::{
    PairingAction, PairingAnswer, PairingInvitation, PairingOptionsSummary, PairingRequest,
    PairingStatus, parse_pairing_duration,
};
use crate::station::publisher::gateway_agent;

/// Throttling identity used by remote Universal Exports operators deciding codes on this Station.
const REMOTE_APPROVER: &str = "operator";

/// Spawns the long-poll worker taking pairing requests queued at Universal Exports.
pub(super) fn spawn(state: &DaemonState, peers: Peers) -> std::io::Result<()> {
    let Some(publisher) = &state.publisher else {
        return Ok(());
    };
    let (origin, token, tls) = publisher.link();
    let base = state.clone();
    std::thread::Builder::new()
        .name("ai6-pairing-poll".to_owned())
        .spawn(move || {
            while !base.stopping.load(Ordering::Acquire) {
                let state = base.current();
                let wait = state.station.limits().sources.read_wait.0;
                let agent = gateway_agent(&tls, wait + wait);
                let Some(request) = next(&agent, &origin, &token, &state, wait) else {
                    continue;
                };
                if request.station != state.station_id {
                    continue;
                }
                let answered = answer(&state, &peers, &request);
                give(
                    &agent,
                    &origin,
                    &token,
                    &state.station_id,
                    &request.id,
                    &answered,
                );
            }
        })?;
    Ok(())
}

pub(super) fn answer(
    state: &DaemonState,
    peers: &Peers,
    request: &PairingRequest,
) -> PairingAnswer {
    let peer_limits = &state.station.limits().peers;
    let peers_weakened = peer_limits.weakenings();
    #[cfg(feature = "station-tls")]
    let service = peers.as_ref();
    #[cfg(not(feature = "station-tls"))]
    let _ = peers;

    #[cfg(feature = "station-tls")]
    if let Some(service) = service {
        return answer_with_service(state, service, request, peers_weakened);
    }

    match &request.action {
        PairingAction::Status => ok_answer(
            &request.id,
            &state.station_id,
            200,
            &PairingStatus {
                station_id: state.station_id.clone(),
                listening: false,
                peer_id: None,
                listen: None,
                options: PairingOptionsSummary {
                    invitation: peer_limits.invitation,
                    device: peer_limits.device,
                    pin: peer_limits.pin,
                    pin_attempts: peer_limits.pin_attempts,
                },
                pin: None,
                slots: Vec::new(),
                peers_weakened,
            },
        ),
        _ => err_answer(
            &request.id,
            &state.station_id,
            409,
            "this Station runs no peer listener (set [station.peers] listen and restart it)",
        ),
    }
}

#[cfg(feature = "station-tls")]
fn answer_with_service(
    state: &DaemonState,
    service: &crate::station::pairing::PeerService,
    request: &PairingRequest,
    peers_weakened: Vec<String>,
) -> PairingAnswer {
    match &request.action {
        PairingAction::Status => ok_answer(
            &request.id,
            &state.station_id,
            200,
            &service.status_wire(&state.station_id, peers_weakened),
        ),
        PairingAction::Invite(invite) => {
            let uses = invite.uses.unwrap_or(1);
            let valid_text = invite.valid_for.as_deref().unwrap_or("1h").trim();
            let valid_for = match parse_pairing_duration(valid_text) {
                Ok(duration) => duration,
                Err(error) => return err_answer(&request.id, &state.station_id, 400, error),
            };
            match service.invite(
                uses,
                valid_for,
                invite.label.as_deref().unwrap_or(""),
                invite.address.as_deref(),
            ) {
                Ok((id, link)) => ok_answer(
                    &request.id,
                    &state.station_id,
                    200,
                    &PairingInvitation {
                        station_id: state.station_id.clone(),
                        id,
                        link: link.to_string(),
                        uses,
                        valid_for: valid_text.to_owned(),
                    },
                ),
                Err((status, error)) => err_answer(&request.id, &state.station_id, status, error),
            }
        }
        PairingAction::ShowPin => match service.show_pin(&state.station_id) {
            Ok(shown) => ok_answer(&request.id, &state.station_id, 200, &shown),
            Err((status, error)) => err_answer(&request.id, &state.station_id, status, error),
        },
        PairingAction::ClearPin => {
            service.clear_pin();
            PairingAnswer {
                id: request.id.clone(),
                station_id: state.station_id.clone(),
                status: 204,
                payload: None,
                error: None,
            }
        }
        PairingAction::SubmitCode(submit) => match service.submit_code(submit.slot, &submit.pin) {
            Ok(()) => ok_answer(
                &request.id,
                &state.station_id,
                200,
                &serde_json::json!({
                    "station_id": state.station_id,
                    "submitted": true,
                }),
            ),
            Err((status, error)) => err_answer(&request.id, &state.station_id, status, error),
        },
        PairingAction::Device { code } => {
            match service.find_device(&state.station_id, REMOTE_APPROVER, code) {
                Ok(device) => ok_answer(&request.id, &state.station_id, 200, &device),
                Err((status, error)) => err_answer(&request.id, &state.station_id, status, error),
            }
        }
        PairingAction::Approve { code } => {
            match service.decide_device(&state.station_id, REMOTE_APPROVER, code, true) {
                Ok(device) => ok_answer(&request.id, &state.station_id, 200, &device),
                Err((status, error)) => err_answer(&request.id, &state.station_id, status, error),
            }
        }
        PairingAction::Deny { code } => {
            match service.decide_device(&state.station_id, REMOTE_APPROVER, code, false) {
                Ok(device) => ok_answer(&request.id, &state.station_id, 200, &device),
                Err((status, error)) => err_answer(&request.id, &state.station_id, status, error),
            }
        }
    }
}

fn ok_answer(id: &str, station_id: &str, status: u16, body: &impl Serialize) -> PairingAnswer {
    match serde_json::to_value(body) {
        Ok(payload) => PairingAnswer {
            id: id.to_owned(),
            station_id: station_id.to_owned(),
            status,
            payload: Some(payload),
            error: None,
        },
        Err(error) => err_answer(id, station_id, 500, error.to_string()),
    }
}

fn err_answer(id: &str, station_id: &str, status: u16, error: impl Into<String>) -> PairingAnswer {
    PairingAnswer {
        id: id.to_owned(),
        station_id: station_id.to_owned(),
        status,
        payload: None,
        error: Some(error.into()),
    }
}

fn next(
    agent: &ureq::Agent,
    origin: &url::Url,
    token: &str,
    state: &DaemonState,
    wait: std::time::Duration,
) -> Option<PairingRequest> {
    let pause = || std::thread::sleep(state.station.limits().scheduler.interval.0);
    let mut endpoint = origin.join("v1/station/pairing/next").ok()?;
    endpoint
        .query_pairs_mut()
        .append_pair("station", &state.station_id)
        .append_pair("wait_ms", &wait.as_millis().to_string());
    let response = agent
        .get(endpoint.as_str())
        .header("Authorization", &format!("Bearer {token}"))
        .call();
    let mut response = match response {
        Ok(response) if response.status().as_u16() == 200 => response,
        Ok(response) if response.status().as_u16() == 204 => return None,
        _ => {
            pause();
            return None;
        }
    };
    let body = response
        .body_mut()
        .with_config()
        .limit(
            state
                .station
                .limits()
                .sources
                .read_bytes
                .get()
                .unwrap_or(u64::MAX),
        )
        .read_to_vec()
        .ok()?;
    serde_json::from_slice(&body).ok()
}

fn give(
    agent: &ureq::Agent,
    origin: &url::Url,
    token: &str,
    station: &str,
    id: &str,
    answered: &PairingAnswer,
) {
    let Ok(mut endpoint) = origin.join("v1/station/pairing/") else {
        return;
    };
    if let Ok(mut segments) = endpoint.path_segments_mut() {
        segments.pop_if_empty().push(id).push("result");
    }
    endpoint.query_pairs_mut().append_pair("station", station);
    if let Err(error) = agent
        .post(endpoint.as_str())
        .header("Authorization", &format!("Bearer {token}"))
        .send_json(answered)
    {
        eprintln!("ai6: a pairing request could not be answered: {error}");
    }
}
