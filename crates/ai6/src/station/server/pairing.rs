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
use crate::wire::OpaqueJson;

fn remote_approver(actor: Option<&str>) -> String {
    match actor.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => format!("remote:{id}"),
        None => "remote:operator".to_owned(),
    }
}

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
        return answer_with_service(&state.station_id, service, request, peers_weakened);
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
    station_id: &str,
    service: &crate::station::pairing::PeerService,
    request: &PairingRequest,
    peers_weakened: Vec<String>,
) -> PairingAnswer {
    let approver = remote_approver(request.actor.as_deref());
    match &request.action {
        PairingAction::Status => ok_answer(
            &request.id,
            station_id,
            200,
            &service.status_wire(station_id, peers_weakened),
        ),
        PairingAction::Invite(invite) => {
            let uses = invite.uses.unwrap_or(1);
            let valid_text = invite.valid_for.as_deref().unwrap_or("1h").trim();
            let valid_for = match parse_pairing_duration(valid_text) {
                Ok(duration) => duration,
                Err(error) => return err_answer(&request.id, station_id, 400, error),
            };
            match service.invite(
                uses,
                valid_for,
                invite.label.as_deref().unwrap_or(""),
                invite.address.as_deref(),
            ) {
                Ok((id, link)) => {
                    let expires = std::time::SystemTime::now()
                        .checked_add(valid_for)
                        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|elapsed| elapsed.as_secs_f64());
                    ok_answer(
                        &request.id,
                        station_id,
                        200,
                        &PairingInvitation {
                            station_id: station_id.to_owned(),
                            id,
                            link: link.to_string(),
                            uses,
                            valid_for: valid_text.to_owned(),
                            expires,
                        },
                    )
                }
                Err((status, error)) => err_answer(&request.id, station_id, status, error),
            }
        }
        PairingAction::ShowPin => match service.show_pin(station_id) {
            Ok(shown) => ok_answer(&request.id, station_id, 200, &shown),
            Err((status, error)) => err_answer(&request.id, station_id, status, error),
        },
        PairingAction::ClearPin => {
            service.clear_pin();
            PairingAnswer {
                id: request.id.clone(),
                station_id: station_id.to_owned(),
                status: 204,
                payload: None,
                error: None,
            }
        }
        PairingAction::SubmitCode(submit) => match service.submit_code(submit.slot, &submit.pin) {
            Ok(()) => ok_answer(
                &request.id,
                station_id,
                200,
                &Submitted {
                    station_id,
                    submitted: true,
                },
            ),
            Err((status, error)) => err_answer(&request.id, station_id, status, error),
        },
        PairingAction::Device { code } => match service.find_device(station_id, &approver, code) {
            Ok(device) => ok_answer(&request.id, station_id, 200, &device),
            Err((status, error)) => err_answer(&request.id, station_id, status, error),
        },
        PairingAction::Approve {
            code,
            expected_peer_id,
        } => match service.decide_device(station_id, &approver, code, Some(expected_peer_id), true)
        {
            Ok(device) => ok_answer(&request.id, station_id, 200, &device),
            Err((status, error)) => err_answer(&request.id, station_id, status, error),
        },
        PairingAction::Deny { code } => {
            match service.decide_device(station_id, &approver, code, None, false) {
                Ok(device) => ok_answer(&request.id, station_id, 200, &device),
                Err((status, error)) => err_answer(&request.id, station_id, status, error),
            }
        }
    }
}

/// What a Station answers when it took a PIN a person typed for a waiting joiner.
#[derive(Serialize)]
struct Submitted<'a> {
    station_id: &'a str,
    submitted: bool,
}

fn ok_answer(id: &str, station_id: &str, status: u16, body: &impl Serialize) -> PairingAnswer {
    match OpaqueJson::capture(body) {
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

#[cfg(all(test, feature = "station-tls"))]
mod tests {
    use std::net::SocketAddr;
    use std::time::Duration;

    use tokio::net::TcpListener;
    use tokio::sync::oneshot;

    use super::*;
    use crate::station::identity::{Policy, open_identity, open_peers};
    use crate::station::limits::PeerLimits;
    use crate::station::pairing::{JoinLink, PeerService, join};

    #[test]
    fn a_taken_pin_is_answered_with_the_station_and_the_word() {
        let answer = ok_answer(
            "r1",
            "hq",
            200,
            &Submitted {
                station_id: "hq",
                submitted: true,
            },
        );
        assert_eq!(
            serde_json::to_string(&answer.payload).unwrap(),
            r#"{"station_id":"hq","submitted":true}"#
        );
    }

    /// The `id` a device or invitation reply carries.
    #[derive(serde::Deserialize)]
    struct Identified {
        id: String,
    }

    #[tokio::test]
    async fn remote_approvers_throttle_per_person_and_approve_binds_expected_peer_id() {
        let dir = tempfile::tempdir().unwrap();
        let policy = Policy::default();
        let listen: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let limits = PeerLimits::default();
        let service = PeerService::open(dir.path(), Some(listen), &policy, &limits)
            .unwrap()
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (stop, stopped) = oneshot::channel::<()>();
        tokio::spawn(service.clone().serve_on(listener, async move {
            let _ = stopped.await;
        }));

        let joiner_dir = tempfile::tempdir().unwrap();
        let joiner_id = open_identity(joiner_dir.path()).unwrap();
        let joiner_fp = joiner_id.fingerprint().to_string();
        let joiner_store = open_peers(joiner_dir.path(), &policy).unwrap();
        let link = JoinLink {
            inviter: service.id(),
            secret: None,
            address: Some(address.clone()),
        };
        let (code_tx, code_rx) = oneshot::channel::<String>();
        let join_handle = tokio::spawn(async move {
            let mut tx = Some(code_tx);
            join(
                &joiner_id,
                &joiner_store,
                &policy,
                &link,
                &address,
                "joiner-a",
                |code| {
                    if let Some(sender) = tx.take() {
                        let _ = sender.send(code.to_owned());
                    }
                },
            )
            .await
        });

        let code = tokio::time::timeout(Duration::from_secs(5), code_rx)
            .await
            .unwrap()
            .unwrap();

        // Generate a genuine syntactically valid code from an independent desk so find_device
        // treats it as WrongCode (404) and counts toward Alice's per-person throttle.
        let other_dir = tempfile::tempdir().unwrap();
        let other_policy = Policy::default();
        let other_service =
            PeerService::open(other_dir.path(), Some(listen), &other_policy, &limits)
                .unwrap()
                .unwrap();
        let other_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let other_address = other_listener.local_addr().unwrap().to_string();
        let (other_stop, other_stopped) = oneshot::channel::<()>();
        tokio::spawn(other_service.clone().serve_on(other_listener, async move {
            let _ = other_stopped.await;
        }));
        let other_joiner_dir = tempfile::tempdir().unwrap();
        let other_id = open_identity(other_joiner_dir.path()).unwrap();
        let other_store = open_peers(other_joiner_dir.path(), &other_policy).unwrap();
        let other_link = JoinLink {
            inviter: other_service.id(),
            secret: None,
            address: Some(other_address.clone()),
        };
        let (other_tx, other_rx) = oneshot::channel::<String>();
        tokio::spawn(async move {
            let mut tx = Some(other_tx);
            let _ = join(
                &other_id,
                &other_store,
                &other_policy,
                &other_link,
                &other_address,
                "other-joiner",
                |c| {
                    if let Some(sender) = tx.take() {
                        let _ = sender.send(c.to_owned());
                    }
                },
            )
            .await;
        });
        let wrong_code = tokio::time::timeout(Duration::from_secs(5), other_rx)
            .await
            .unwrap()
            .unwrap();
        let _ = other_stop.send(());

        // Exhaust Alice's remote approver throttle with wrong_code.
        let mut alice_throttled = false;
        let mut last_status = 0;
        for i in 0..50 {
            let req = PairingRequest {
                id: format!("req-alice-{i}"),
                station: "hq".to_owned(),
                actor: Some("alice".to_owned()),
                action: PairingAction::Device {
                    code: wrong_code.clone(),
                },
            };
            let ans = answer_with_service("hq", &service, &req, Vec::new());
            last_status = ans.status;
            if ans.status == 429 {
                alice_throttled = true;
                break;
            }
        }
        assert!(
            alice_throttled,
            "alice should eventually hit per-person throttle (last_status={last_status})"
        );

        // Bob is a separate person and is NOT throttled by Alice's bad guesses.
        let bob_inspect = PairingRequest {
            id: "req-bob-inspect".to_owned(),
            station: "hq".to_owned(),
            actor: Some("bob".to_owned()),
            action: PairingAction::Device { code: code.clone() },
        };
        let inspected = answer_with_service("hq", &service, &bob_inspect, Vec::new());
        assert_eq!(inspected.status, 200, "{:?}", inspected.error);
        assert_eq!(
            inspected
                .payload
                .unwrap()
                .decode::<Identified>()
                .unwrap()
                .id,
            joiner_fp
        );

        // Wrong expected_peer_id is refused with 409 without approving the joiner.
        let mismatch = PairingRequest {
            id: "req-bob-mismatch".to_owned(),
            station: "hq".to_owned(),
            actor: Some("bob".to_owned()),
            action: PairingAction::Approve {
                code: code.clone(),
                expected_peer_id:
                    "sha256:0000000000000000000000000000000000000000000000000000000000000000"
                        .to_owned(),
            },
        };
        let mismatched = answer_with_service("hq", &service, &mismatch, Vec::new());
        assert_eq!(mismatched.status, 409, "{:?}", mismatched.error);

        // Matching expected_peer_id approves and completes the join.
        let approve = PairingRequest {
            id: "req-bob-approve".to_owned(),
            station: "hq".to_owned(),
            actor: Some("bob".to_owned()),
            action: PairingAction::Approve {
                code,
                expected_peer_id: joiner_fp,
            },
        };
        let approved = answer_with_service("hq", &service, &approve, Vec::new());
        assert_eq!(approved.status, 200, "{:?}", approved.error);
        let outcome = tokio::time::timeout(Duration::from_secs(5), join_handle)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(outcome.mode, "device flow");
        let _ = stop.send(());
    }
}
