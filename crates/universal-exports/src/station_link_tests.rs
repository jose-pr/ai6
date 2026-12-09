//! The link a Station holds to the gateway: enrolment, proof, what a Station publishes on it and
//! what the gateway orders on it.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai6::wire::RunRegistration;
use ai6::wire::link::{
    DIPTEL, Done, Enrolment, FRAME_MEDIA_TYPE, Hello, Offer, Order, Publish, Reply, Welcome, frame,
};
use ai6_diptel::station::{ControlReport, LifecycleReport};
use ai6_diptel::{
    ControlId, FrameReceiver, IncomingFrame, MissionControl, MissionId, OperationId, RunId,
    TerminalData, TerminalDirection, terminal_frames,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cabuya::auth::{self, Identity, Method, Proof, Sealed, Trust};
use cabuya::link::{self, Host, Options, Services};
use cabuya::mux::{LinkState, Mux, Side};
use cabuya::peers::{NoEvents, PeerRecord, PeerStore};
use coqui_a2a::error::A2aError;
use coqui_a2a::model::{
    AgentCard, Message, Part, Role, SendMessageRequest, SendMessageResponse, Task, TaskState,
    TaskStatus,
};
use coqui_a2a::{Agent, Caller, PROTOCOL, Server};
use coqui_peer::PeerId;
use coqui_transport_web::websocket::{Channel, Dialer, Frames};
use coqui_transport_web::{Channel as _, Dialer as _, Kind, Limits as TransportLimits};
use reqwest::StatusCode;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};

use ai6::directorates::registry::backend::{AuditStore, StationLinkStore};

use crate::controls::tests::{
    ROLES, Restarted, STATION_TOKEN, Served, ask, restarted_configured, served_configured,
};
use crate::{AttachGrant, AttachMode, Gateway};

const WAIT: Duration = Duration::from_secs(10);

/// A gateway with a link key, served over the Registry the controls tests use, and a handle to it.
struct Rig {
    served: Served,
    gateway: Gateway,
    /// The link key file the gateway opened; gateways of one site share it.
    key: std::path::PathBuf,
    _directory: tempfile::TempDir,
}

async fn rig() -> Rig {
    rig_with(ROLES, |gateway| gateway).await
}

/// As [`rig`], under `roles`, with `tune` applied to the gateway before its link key is opened.
async fn rig_with(roles: &str, tune: impl FnOnce(Gateway) -> Gateway + Send + 'static) -> Rig {
    let directory = tempfile::tempdir().unwrap();
    let key = directory.path().join("link-key");
    let kept: Arc<Mutex<Option<Gateway>>> = Arc::default();
    let keep = Arc::clone(&kept);
    let opens = key.clone();
    let served = served_configured(roles, None, None, move |gateway| {
        let gateway = tune(gateway).browser_links(&opens, false).unwrap();
        *keep.lock().unwrap() = Some(gateway.clone());
        gateway
    })
    .await;
    let gateway = kept.lock().unwrap().take().unwrap();
    Rig {
        served,
        gateway,
        key,
        _directory: directory,
    }
}

/// A second gateway on the Registry and the link key of `rig`, as another process of one site.
async fn second_gateway(rig: &Rig) -> Restarted {
    second_gateway_with(rig, |gateway| gateway).await
}

/// As [`second_gateway`], with `tune` applied to it before its link key is opened.
async fn second_gateway_with(rig: &Rig, tune: impl FnOnce(Gateway) -> Gateway) -> Restarted {
    let key = rig.key.clone();
    restarted_configured(&rig.served, ai6::UnexLimits::default(), move |gateway| {
        tune(gateway).browser_links(&key, false).unwrap()
    })
    .await
}

fn identity() -> Identity {
    Identity::generate(Method::Noise).unwrap()
}

/// Enrols `identity` as the link key of `station`, as the Station does before it dials.
async fn enrol(base: &str, station: &str, identity: &Identity) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("{base}/v1/station/link"))
        .bearer_auth(STATION_TOKEN)
        .json(&Enrolment {
            station: station.to_owned(),
            peer: identity.peer_id().to_string(),
        })
        .send()
        .await
        .unwrap()
}

async fn offer(base: &str, station: &str, identity: &Identity) -> Offer {
    let response = enrol(base, station, identity).await;
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.unwrap()
}

/// What a Station grants the gateway: `a2a/1`.
struct Grants(String);

impl PeerStore for Grants {
    fn get(&self, peer: &str) -> Result<Option<PeerRecord>, cabuya::Error> {
        Ok((peer == self.0).then(|| PeerRecord::new(peer).granting(PROTOCOL)))
    }

    fn put(&self, _: &PeerRecord) -> Result<(), cabuya::Error> {
        Ok(())
    }

    fn remove(&self, _: &str) -> Result<(), cabuya::Error> {
        Ok(())
    }
}

/// Dials the link as `station`, proving `identity`, and runs `body` once the gateway welcomes it;
/// `None` when it did not.
fn connect<R>(
    base: &str,
    offer: &Offer,
    identity: &Identity,
    station: &str,
    body: impl FnOnce(&Sealed<'_, Channel>) -> R,
) -> Option<R> {
    let url = format!("{}/{}", base.replacen("http", "ws", 1), offer.path);
    let mut transport = TransportLimits::default();
    transport.max_message = auth::MAX_PROOF_MESSAGE;
    let mut dialer = Dialer::builder()
        .limits(transport)
        .frames(Frames::Binary)
        .build()
        .unwrap();
    let channel = dialer
        .dial(Kind::WebSocket, &url.parse().unwrap(), WAIT)
        .unwrap();
    let gateway: PeerId = offer.peer.parse().unwrap();
    let proof = Proof::builder(identity.clone())
        .responders(Trust::pinned([gateway]))
        .build()
        .unwrap();
    let established = auth::prove_out(
        &proof,
        &channel,
        WAIT,
        proof.method().record_length(offer.max_message),
    )
    .unwrap();
    let sealed = Sealed::new(&channel, established.session);
    sealed
        .send(
            &serde_json::to_vec(&Hello {
                station: station.to_owned(),
                fresh: true,
            })
            .unwrap(),
        )
        .unwrap();
    let welcomed = matches!(
        sealed.receive(Some(WAIT)),
        Ok(Some(bytes)) if serde_json::from_slice::<Welcome>(&bytes).is_ok()
    );
    let result = welcomed.then(|| body(&sealed));
    sealed.close();
    channel.close();
    result
}

/// Serves the link as a Station until `stop`, with `agent` for the gateway's orders, and runs
/// `opener` beside it.
fn serve<C: coqui_transport_web::Channel>(
    sealed: &C,
    offer: &Offer,
    agent: impl Agent + 'static,
    opener: impl FnOnce(&Mux<'_, C>) + Send,
) {
    let services = Server::new(agent).serving(Services::default());
    let store = Grants(offer.peer.clone());
    let host = Host {
        store: &store,
        services: &services,
        events: &NoEvents,
    };
    let mut options = Options::default();
    options.limits.max_message = offer.max_message;
    options.recheck = Duration::from_millis(50);
    // The Station leaves when its opener is done: closing the channel ends the link.
    link::serve_with(
        sealed,
        Side::Dialed,
        options,
        None,
        &offer.peer,
        &host,
        |mux| {
            opener(mux);
            sealed.close();
        },
    );
}

/// A Station's agent that records each order and answers it as a Station that did it.
struct Script {
    orders: mpsc::Sender<(Order, Vec<u8>)>,
}

impl Agent for Script {
    fn agent_card(&self, _: &Caller<'_>) -> AgentCard {
        AgentCard {
            name: "test Station".to_owned(),
            ..AgentCard::default()
        }
    }

    fn send_message(
        &self,
        _: &Caller<'_>,
        request: SendMessageRequest,
    ) -> Result<SendMessageResponse, A2aError> {
        let data = request
            .message
            .parts
            .iter()
            .find_map(|part| part.data.clone())
            .unwrap();
        let order: Order = serde_json::from_value(data).unwrap();
        let raw = request
            .message
            .parts
            .iter()
            .find(|part| part.raw.is_some())
            .unwrap();
        assert_eq!(raw.media_type.as_deref(), Some(FRAME_MEDIA_TYPE));
        let frame = STANDARD.decode(raw.raw.as_deref().unwrap()).unwrap();
        let done = match &order {
            Order::Control => Done::Control(ControlReport::new(
                "worker",
                "applied",
                Some("abandoned".to_owned()),
                None,
            )),
            Order::Input { .. } => Done::Input { taken: true },
        };
        self.orders.send((order, frame)).unwrap();
        let message = Message {
            message_id: "answer".to_owned(),
            role: Role::Agent,
            parts: vec![Part::data(serde_json::to_value(&done).unwrap())],
            ..Message::default()
        };
        Ok(SendMessageResponse::Task(Task {
            id: "task-1".to_owned(),
            context_id: request.message.context_id,
            status: TaskStatus {
                state: TaskState::Completed,
                message: Some(message),
                ..TaskStatus::default()
            },
            ..Task::default()
        }))
    }
}

/// One request on the `diptel/1` stream and its answer.
fn publish<C: coqui_transport_web::Channel>(
    stream: &C,
    request: &Publish,
    payload: &[u8],
) -> Reply {
    stream.send(&frame(request, payload).unwrap()).unwrap();
    serde_json::from_slice(&stream.receive(Some(WAIT)).unwrap().unwrap()).unwrap()
}

async fn control_status(rig: &Rig, id: &str) -> String {
    let status: serde_json::Value = reqwest::Client::new()
        .get(format!(
            "{}/v1/user/operations/G/missions/mission-g/actions/{id}",
            rig.served.base
        ))
        .bearer_auth(&rig.served.viewer)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    status["status"].as_str().unwrap().to_owned()
}

/// Holds a Station's link open until `stop`, or until the link ends.
fn hold<C: coqui_transport_web::Channel>(mux: &Mux<'_, C>, stop: &AtomicBool) {
    while !stop.load(Ordering::SeqCst) && matches!(mux.link_state(), LinkState::Up) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_station_on_the_link_publishes_a_run_and_takes_a_control() {
    let rig = rig().await;
    let station = identity();
    let base = rig.served.base.clone();
    let offer = offer(&base, "worker", &station).await;
    let (orders, taken) = mpsc::channel();
    let (published, published_at) = tokio::sync::oneshot::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let linked = {
        let (stop, offer) = (Arc::clone(&stop), offer.clone());
        tokio::task::spawn_blocking(move || {
            connect(&base, &offer, &station, "worker", |sealed| {
                serve(sealed, &offer, Script { orders }, |mux| {
                    let stream = mux.open(DIPTEL).unwrap();
                    let registered = publish(
                        &stream,
                        &Publish::Register(Box::new(RunRegistration {
                            operation_id: "G".to_owned(),
                            mission_id: "mission-g".to_owned(),
                            run_id: "run-linked".to_owned(),
                            mission: None,
                        })),
                        &[],
                    );
                    assert_eq!(registered.status, 201);
                    assert_eq!(registered.registered.unwrap().next_sequence, 1);
                    let output = |sequence| Publish::Terminal {
                        run_id: "run-linked".to_owned(),
                        sequence,
                    };
                    assert_eq!(publish(&stream, &output(1), b"first").status, 202);
                    let state = Publish::Lifecycle {
                        run_id: "run-linked".to_owned(),
                        sequence: 2,
                        report: LifecycleReport::new("G", "mission-g", "working", None),
                    };
                    assert_eq!(publish(&stream, &state, &[]).status, 202);
                    // Sent again, an event the gateway holds is a conflict, as over HTTP.
                    assert_eq!(publish(&stream, &output(3), b"third").status, 202);
                    assert_eq!(publish(&stream, &output(3), b"third").status, 409);
                    let unknown = Publish::Terminal {
                        run_id: "run-nobody".to_owned(),
                        sequence: 1,
                    };
                    assert_eq!(publish(&stream, &unknown, b"x").status, 404);
                    let _ = published.send(());
                    hold(mux, &stop);
                });
            })
        })
    };
    tokio::time::timeout(WAIT, published_at)
        .await
        .expect("the Station published on the link")
        .unwrap();

    // A control the gateway holds for the Station reaches it on the link, and what the Station
    // answers is the control's outcome.
    let asked = ask(
        &rig.served,
        &rig.served.operator,
        "G",
        "mission-g",
        json!({"action": "cancel", "idempotency_key": "cancel-linked"}),
    )
    .await;
    assert_eq!(asked.status(), StatusCode::ACCEPTED);
    let queued: serde_json::Value = asked.json().await.unwrap();
    let control_id = queued["control_id"].as_str().unwrap().to_owned();
    let (order, frame_bytes) =
        tokio::task::spawn_blocking(move || taken.recv_timeout(WAIT).unwrap())
            .await
            .unwrap();
    assert_eq!(order, Order::Control);
    let mut receiver = FrameReceiver::new();
    let template = MissionControl::new(
        ControlId::new("schema").unwrap(),
        OperationId::new("schema").unwrap(),
        MissionId::new("schema").unwrap(),
        ai6_diptel::ControlAction::Cancel,
    );
    receiver
        .accept(&ai6_diptel::control_frames(&template).unwrap().0)
        .unwrap();
    match receiver.accept(&frame_bytes).unwrap() {
        Some(IncomingFrame::Control(control)) => {
            assert_eq!(control.control_id().as_str(), control_id);
        }
        other => panic!("expected the control, got {other:?}"),
    }
    let mut state = String::new();
    for _ in 0..100 {
        state = control_status(&rig, &control_id).await;
        if state == "applied" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(state, "applied", "the outcome the Station answered with");

    stop.store(true, Ordering::SeqCst);
    assert!(linked.await.unwrap().is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn terminal_input_reaches_the_station_on_the_link() {
    let rig = rig().await;
    let station = identity();
    let base = rig.served.base.clone();
    let offer = offer(&base, "worker", &station).await;
    let (orders, taken) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let linked = {
        let (stop, offer) = (Arc::clone(&stop), offer.clone());
        tokio::task::spawn_blocking(move || {
            connect(&base, &offer, &station, "worker", |sealed| {
                let watching = Arc::clone(&stop);
                serve(sealed, &offer, Script { orders }, |mux| {
                    hold(mux, &watching)
                });
            })
        })
    };
    // A person attached to the Run with the write lease types.
    let run = RunId::new("run-g").unwrap();
    let token = rig
        .gateway
        .issue_attach_token(
            STATION_TOKEN,
            AttachGrant {
                operation_id: OperationId::new("G").unwrap(),
                mission_id: MissionId::new("mission-g").unwrap(),
                run_id: run.clone(),
                mode: AttachMode::Write,
            },
        )
        .await
        .unwrap();
    let ticket = rig.gateway.exchange_attach_token(&token).await.unwrap();
    let writer = rig.gateway.attach(&run, &ticket, 0).await.unwrap();
    let typed =
        TerminalData::new(run.clone(), 1, TerminalDirection::Input, b"ls\r".to_vec()).unwrap();
    let (_, input) = terminal_frames(&typed).unwrap();
    rig.gateway
        .submit_input(&run, &writer.connection_id, input.clone())
        .await
        .unwrap();
    let (order, bytes) = tokio::task::spawn_blocking(move || taken.recv_timeout(WAIT).unwrap())
        .await
        .unwrap();
    assert_eq!(
        order,
        Order::Input {
            operation_id: "G".to_owned(),
            mission_id: "mission-g".to_owned(),
            run_id: "run-g".to_owned(),
        }
    );
    assert_eq!(bytes, input, "the frame the person's keys made, unchanged");
    stop.store(true, Ordering::SeqCst);
    linked.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_proved_by_a_key_that_is_not_enrolled_for_the_station_is_refused() {
    let rig = rig().await;
    let base = rig.served.base.clone();
    let enrolled = identity();
    let offer = offer(&base, "worker", &enrolled).await;
    let stranger = identity();
    let (a, b, c) = {
        let (base, offer) = (base.clone(), offer.clone());
        tokio::task::spawn_blocking(move || {
            let welcome = |identity: &Identity, station: &str| {
                connect(&base, &offer, identity, station, |_| ()).is_some()
            };
            (
                // The key enrolled, for the Station it was enrolled for.
                welcome(&enrolled, "worker"),
                // A key nobody enrolled, naming that Station.
                welcome(&stranger, "worker"),
                // The enrolled key, naming a Station it was not enrolled for.
                welcome(&enrolled, "hq"),
            )
        })
        .await
        .unwrap()
    };
    assert!(a, "the enrolled key is welcomed");
    assert!(!b, "a key that is not the Station's is refused");
    assert!(!c, "a key enrolled for another Station is refused");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_station_that_proves_itself_may_enrol_and_only_as_itself() {
    let rig = rig().await;
    let key = identity();
    let anonymous = reqwest::Client::new()
        .post(format!("{}/v1/station/link", rig.served.base))
        .json(&Enrolment {
            station: "worker".to_owned(),
            peer: key.peer_id().to_string(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    let not_a_peer = reqwest::Client::new()
        .post(format!("{}/v1/station/link", rig.served.base))
        .bearer_auth(STATION_TOKEN)
        .json(&json!({"station": "worker", "peer": "not a peer id"}))
        .send()
        .await
        .unwrap();
    assert_eq!(not_a_peer.status(), StatusCode::BAD_REQUEST);
    // Another key enrolled for the Station replaces the first: the first is refused from then on.
    let first = offer(&rig.served.base, "worker", &key).await;
    let second_key = identity();
    offer(&rig.served.base, "worker", &second_key).await;
    let base = rig.served.base.clone();
    let welcomed = tokio::task::spawn_blocking(move || {
        connect(&base, &first, &key, "worker", |_| ()).is_some()
    })
    .await
    .unwrap();
    assert!(!welcomed, "the key it replaced is no longer the Station's");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_station_that_links_again_takes_the_place_of_its_old_link() {
    let rig = rig().await;
    let station = identity();
    let base = rig.served.base.clone();
    let offer = offer(&base, "worker", &station).await;
    let (first_up, first_is_up) = mpsc::channel();
    let never = Arc::new(AtomicBool::new(false));
    let first = {
        let (base, offer, station, never) = (
            base.clone(),
            offer.clone(),
            station.clone(),
            Arc::clone(&never),
        );
        tokio::task::spawn_blocking(move || {
            connect(&base, &offer, &station, "worker", |sealed| {
                let (orders, _kept) = mpsc::channel();
                first_up.send(()).unwrap();
                // Returns only when the link ends: nothing here ends it.
                serve(sealed, &offer, Script { orders }, |mux| hold(mux, &never));
            })
        })
    };
    tokio::task::spawn_blocking(move || first_is_up.recv_timeout(WAIT).unwrap())
        .await
        .unwrap();
    // The Station dials again, and its first link is ended by the gateway, not by the Station.
    let second = tokio::task::spawn_blocking({
        let (base, offer, station) = (base.clone(), offer.clone(), station.clone());
        move || {
            connect(&base, &offer, &station, "worker", |_| {
                std::thread::sleep(Duration::from_millis(300));
            })
        }
    })
    .await
    .unwrap();
    assert!(second.is_some(), "the new link is welcomed");
    let ended = tokio::time::timeout(WAIT, first)
        .await
        .expect("the old link ended on its own")
        .unwrap();
    assert!(ended.is_some());
    assert!(!never.load(Ordering::SeqCst));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_enrolment_made_on_one_gateway_is_served_by_another() {
    let rig = rig().await;
    let other = second_gateway(&rig).await;
    let station = identity();
    let offer = offer(&rig.served.base, "worker", &station).await;
    let base = other.base.clone();
    let welcomed = tokio::task::spawn_blocking(move || {
        connect(&base, &offer, &station, "worker", |_| ()).is_some()
    })
    .await
    .unwrap();
    assert!(
        welcomed,
        "the second gateway serves the key the first enrolled"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_re_enrolment_on_another_gateway_ends_the_link_held_here() {
    let rig = rig().await;
    let other = second_gateway(&rig).await;
    let station = identity();
    let base = rig.served.base.clone();
    let offer = offer(&base, "worker", &station).await;
    let (up, is_up) = mpsc::channel();
    let never = Arc::new(AtomicBool::new(false));
    let linked = {
        let (base, offer, station, never) = (
            base.clone(),
            offer.clone(),
            station.clone(),
            Arc::clone(&never),
        );
        tokio::task::spawn_blocking(move || {
            connect(&base, &offer, &station, "worker", |sealed| {
                let (orders, _kept) = mpsc::channel();
                up.send(()).unwrap();
                // Returns only when the link ends: nothing here ends it.
                serve(sealed, &offer, Script { orders }, |mux| hold(mux, &never));
            })
        })
    };
    tokio::task::spawn_blocking(move || is_up.recv_timeout(WAIT).unwrap())
        .await
        .unwrap();
    // The Station enrols a new key at the other gateway.
    self::offer(&other.base, "worker", &identity()).await;
    let ended = tokio::time::timeout(WAIT, linked)
        .await
        .expect("the link ended within the recheck")
        .unwrap();
    assert!(ended.is_some());
    assert!(!never.load(Ordering::SeqCst), "the gateway ended it");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_key_is_refused_by_every_gateway() {
    let rig = rig().await;
    let other = second_gateway(&rig).await;
    let (old, new) = (identity(), identity());
    let first = offer(&rig.served.base, "worker", &old).await;
    self::offer(&other.base, "worker", &new).await;
    let (a, b) = (rig.served.base.clone(), other.base.clone());
    let welcomed = tokio::task::spawn_blocking(move || {
        let at =
            |base: &str, key: &Identity| connect(base, &first, key, "worker", |_| ()).is_some();
        [at(&a, &old), at(&b, &old), at(&a, &new), at(&b, &new)]
    })
    .await
    .unwrap();
    assert_eq!(
        welcomed,
        [false, false, true, true],
        "the key it replaced is refused by both, the new one welcomed by both"
    );
}

// ---------------------------------------------------------------------------------------------
// Enrolments in the Registry: credentials, the copy of them, links on more than one gateway.
// ---------------------------------------------------------------------------------------------

/// A link a Station holds, dialled in the background, and what ends it.
struct Held {
    ended: tokio::task::JoinHandle<Option<()>>,
    never: Arc<AtomicBool>,
}

/// Dials the link as `station` at `base` and holds it until the gateway ends it; returns once it
/// is up.
async fn hold_link(base: &str, offer: &Offer, key: &Identity, station: &str) -> Held {
    let (up, is_up) = mpsc::channel();
    let never = Arc::new(AtomicBool::new(false));
    let ended = {
        let (base, offer, key, station, never) = (
            base.to_owned(),
            offer.clone(),
            key.clone(),
            station.to_owned(),
            Arc::clone(&never),
        );
        tokio::task::spawn_blocking(move || {
            connect(&base, &offer, &key, &station, |sealed| {
                let (orders, _kept) = mpsc::channel();
                up.send(()).unwrap();
                // Returns only when the link ends: nothing here ends it.
                serve(sealed, &offer, Script { orders }, |mux| hold(mux, &never));
            })
        })
    };
    tokio::task::spawn_blocking(move || is_up.recv_timeout(WAIT).expect("the link came up"))
        .await
        .unwrap();
    Held { ended, never }
}

impl Held {
    /// Waits for the gateway to end the link.
    async fn ended_by_the_gateway(self, why: &str) {
        let held = tokio::time::timeout(WAIT, self.ended)
            .await
            .unwrap_or_else(|_| panic!("the link did not end: {why}"))
            .unwrap();
        assert!(held.is_some());
        assert!(!self.never.load(Ordering::SeqCst), "the gateway ended it");
    }

    /// Ends the link from the Station's side.
    async fn stop(self) {
        self.never.store(true, Ordering::SeqCst);
        let _ = self.ended.await;
    }
}

#[cfg(feature = "cli")]
mod certified {
    use super::*;
    use ai6::directorates::q::sealing::{
        Certificate, STATION_PROOF_HEADER, SealingKey, SigningKey, StationCertificate,
        StationCredential,
    };
    pub(super) use ai6::directorates::q::sealing::{Revocation, Trust};

    pub(super) fn now() -> f64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64()
    }

    pub(super) fn root() -> SigningKey {
        SigningKey::generate()
    }

    /// A Station's credential under a certificate `root` signed with `serial`.
    pub(super) fn credential(root: &SigningKey, station: &str, serial: u64) -> StationCredential {
        let answers = Arc::new(SigningKey::generate());
        let sealing = SealingKey::generate().public_key().to_text();
        let held = StationCertificate {
            certificate: Certificate::issue_station(
                root,
                station,
                &sealing,
                &answers.public_key(),
                false,
                serial,
                (now() - 60.0, now() + 3600.0),
            ),
            issuer: None,
        };
        StationCredential::new(answers, move |_| Ok(held.clone()))
    }

    /// A Trust that pins `root` and reads revocations at once.
    pub(super) fn trust(root: &SigningKey) -> Trust {
        Trust::builder(vec![root.public_key()])
            .revocation_refresh(0.0)
            .build()
    }

    /// Enrols `key` for `station` proved by `credential`.
    pub(super) async fn enrol(
        base: &str,
        station: &str,
        key: &Identity,
        credential: &StationCredential,
    ) -> reqwest::Response {
        let target = "/v1/station/link";
        let proof = credential.header_value("POST", target, now()).unwrap();
        reqwest::Client::new()
            .post(format!("{base}{target}"))
            .header(STATION_PROOF_HEADER, proof)
            .json(&Enrolment {
                station: station.to_owned(),
                peer: key.peer_id().to_string(),
            })
            .send()
            .await
            .unwrap()
    }

    pub(super) async fn offer(
        base: &str,
        station: &str,
        key: &Identity,
        credential: &StationCredential,
    ) -> Offer {
        let response = enrol(base, station, key, credential).await;
        assert_eq!(response.status(), StatusCode::OK);
        response.json().await.unwrap()
    }

    /// Reads one Station's input from `base` with the proof of `credential`.
    pub(super) async fn next_input(
        base: &str,
        credential: &StationCredential,
    ) -> reqwest::Response {
        let target = "/v1/station/inputs/next?wait_ms=50";
        let proof = credential.header_value("GET", target, now()).unwrap();
        reqwest::Client::new()
            .get(format!("{base}{target}"))
            .header(STATION_PROOF_HEADER, proof)
            .send()
            .await
            .unwrap()
    }
}

/// The roles of `ROLES`, where the operator who audits `worker` may also manage its configuration.
fn roles_with_unlink() -> String {
    let widened = ROLES.replacen(
        "[role.station-auditor]
        actions = [\"audit.read\"]",
        "[role.station-auditor]
        actions = [\"audit.read\", \"config.manage\"]",
        1,
    );
    assert_ne!(widened, ROLES, "the auditor role is where it was");
    widened
}

#[cfg(feature = "cli")]
fn pinned(root: &ai6::directorates::q::sealing::SigningKey) -> certified::Trust {
    certified::trust(root)
}

#[cfg(feature = "cli")]
#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_certificate_ends_its_stations_link_on_every_gateway() {
    let root = certified::root();
    let trust = pinned(&root);
    let rig = rig_with(ROLES, {
        let trust = trust.clone();
        move |gateway| gateway.secret_trust(trust)
    })
    .await;
    let other = second_gateway_with(&rig, {
        let trust = trust.clone();
        move |gateway| gateway.secret_trust(trust)
    })
    .await;
    let (worker, hq) = (identity(), identity());
    let (worker_credential, hq_credential) = (
        certified::credential(&root, "worker", 1),
        certified::credential(&root, "hq", 2),
    );
    // Each Station enrols at one gateway and holds its link at the other.
    let offer_worker =
        certified::offer(&rig.served.base, "worker", &worker, &worker_credential).await;
    let offer_hq = certified::offer(&other.base, "hq", &hq, &hq_credential).await;
    let at_other = hold_link(&other.base, &offer_worker, &worker, "worker").await;
    let at_first = hold_link(&rig.served.base, &offer_hq, &hq, "hq").await;
    assert!(
        !at_other.ended.is_finished() && !at_first.ended.is_finished(),
        "both links hold while their certificates stand"
    );
    for (station, serial) in [("worker", 1), ("hq", 2)] {
        assert!(
            trust
                .revoke(&Revocation::issue(
                    &root,
                    &format!("station:{station}"),
                    serial,
                    certified::now()
                ))
                .unwrap()
        );
    }
    at_other
        .ended_by_the_gateway("worker's certificate is revoked")
        .await;
    at_first
        .ended_by_the_gateway("hq's certificate is revoked")
        .await;
    // A link proved by the revoked certificate's enrolment is not served again either.
    let base = other.base.clone();
    let welcomed = tokio::task::spawn_blocking(move || {
        connect(&base, &offer_worker, &worker, "worker", |_| ()).is_some()
    })
    .await
    .unwrap();
    assert!(
        !welcomed,
        "the enrolment its revoked certificate made is not served"
    );
}

#[cfg(feature = "cli")]
use certified::Revocation;

#[tokio::test(flavor = "multi_thread")]
async fn turning_the_shared_token_off_ends_the_links_it_enrolled() {
    let rig = rig().await;
    let station = identity();
    let offer = offer(&rig.served.base, "worker", &station).await;
    let held = hold_link(&rig.served.base, &offer, &station, "worker").await;
    assert!(!held.ended.is_finished());
    rig.gateway
        .set_shared_station_token(crate::SharedStationToken::Refused);
    held.ended_by_the_gateway("the shared token is no longer accepted")
        .await;
    // Nor is a new link served on that enrolment.
    let base = rig.served.base.clone();
    let welcomed = tokio::task::spawn_blocking(move || {
        connect(&base, &offer, &station, "worker", |_| ()).is_some()
    })
    .await
    .unwrap();
    assert!(!welcomed);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_operator_removes_a_stations_link_key_and_its_links_end_on_every_gateway() {
    let rig = rig_with(&roles_with_unlink(), |gateway| gateway).await;
    let other = second_gateway(&rig).await;
    let station = identity();
    let offer = offer(&rig.served.base, "worker", &station).await;
    let held = hold_link(&other.base, &offer, &station, "worker").await;
    let delete = |token: String, base: String, station: &'static str| async move {
        reqwest::Client::new()
            .delete(format!("{base}/v1/user/stations/{station}/link"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
    };
    assert_eq!(
        delete(rig.served.viewer.clone(), rig.served.base.clone(), "worker").await,
        StatusCode::FORBIDDEN,
        "config.manage is the operator's"
    );
    assert!(!held.ended.is_finished());
    assert_eq!(
        delete(
            rig.served.operator.clone(),
            rig.served.base.clone(),
            "worker"
        )
        .await,
        StatusCode::NO_CONTENT
    );
    held.ended_by_the_gateway("an operator removed the enrolment")
        .await;
    assert_eq!(
        delete(
            rig.served.operator.clone(),
            rig.served.base.clone(),
            "worker"
        )
        .await,
        StatusCode::NOT_FOUND,
        "nothing left to remove"
    );
    assert!(
        rig.served
            .registry
            .station_link("worker")
            .unwrap()
            .is_none()
    );
    let audited = rig.served.registry.list_audit(200).unwrap();
    assert!(
        audited
            .iter()
            .any(|entry| entry.action == "station.link.remove"
                && entry.resource.as_deref() == Some("station:worker")),
        "{audited:?}"
    );
    // The Station enrols again by its next request, and its link is served.
    let again = self::offer(&rig.served.base, "worker", &station).await;
    assert_eq!(
        rig.served
            .registry
            .station_link("worker")
            .unwrap()
            .unwrap()
            .revision,
        2
    );
    let held = hold_link(&other.base, &again, &station, "worker").await;
    held.stop().await;
}

#[cfg(feature = "cli")]
#[tokio::test(flavor = "multi_thread")]
async fn the_shared_token_may_not_replace_a_certified_stations_enrolment_and_each_is_audited() {
    let root = certified::root();
    let trust = pinned(&root);
    let rig = rig_with(ROLES, move |gateway| {
        gateway
            .secret_trust(trust)
            .station_auth(crate::SharedStationToken::Allowed, 1_000)
    })
    .await;
    let credential = certified::credential(&root, "worker", 7);
    let (first, second) = (identity(), identity());
    certified::offer(&rig.served.base, "worker", &first, &credential).await;
    let refused = enrol(&rig.served.base, "worker", &second).await;
    assert_eq!(
        refused.status(),
        StatusCode::FORBIDDEN,
        "the shared token names no Station"
    );
    let held = rig.served.registry.station_link("worker").unwrap().unwrap();
    assert_eq!(
        (held.peer, held.serial),
        (first.peer_id().to_string(), Some(7))
    );
    // It enrols a Station nobody certified.
    offer(&rig.served.base, "hq", &second).await;
    let audited = rig.served.registry.list_audit(200).unwrap();
    let actors: Vec<_> = audited
        .iter()
        .filter(|entry| entry.action == "station.link.enrol")
        .map(|entry| entry.actor.as_str())
        .collect();
    let mut actors = actors;
    actors.sort_unstable();
    assert_eq!(actors, ["shared-token", "station:worker serial 7"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newer_link_on_another_gateway_ends_the_older_one() {
    let rig = rig().await;
    let other = second_gateway(&rig).await;
    let station = identity();
    let offer = offer(&rig.served.base, "worker", &station).await;
    let older = hold_link(&rig.served.base, &offer, &station, "worker").await;
    let newer = hold_link(&other.base, &offer, &station, "worker").await;
    older
        .ended_by_the_gateway("the Station's newer link, held at another gateway")
        .await;
    assert!(
        !newer.ended.is_finished(),
        "the newer link is the Station's"
    );
    newer.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn enrolling_the_key_already_held_writes_nothing_and_audits_nothing() {
    let rig = rig().await;
    let station = identity();
    offer(&rig.served.base, "worker", &station).await;
    offer(&rig.served.base, "worker", &station).await;
    let held = rig.served.registry.station_link("worker").unwrap().unwrap();
    assert_eq!(held.revision, 1);
    let audited = rig.served.registry.list_audit(200).unwrap();
    assert_eq!(
        audited
            .iter()
            .filter(|entry| entry.action == "station.link.enrol")
            .count(),
        1,
        "{audited:?}"
    );
}

/// A Registry's factor documents that counts what is asked of it.
struct Counting {
    inner: ai6::FileRegistry,
    changes: std::sync::atomic::AtomicUsize,
    gets: std::sync::atomic::AtomicUsize,
    failing: AtomicBool,
}

impl ai6::directorates::registry::factors::FactorStore for Counting {
    fn factor_get(&self, family: &str, key: &str) -> std::io::Result<Option<String>> {
        self.gets.fetch_add(1, Ordering::SeqCst);
        self.inner.factor_get(family, key)
    }

    fn factor_documents(&self, family: &str) -> std::io::Result<Vec<(String, String)>> {
        self.inner.factor_documents(family)
    }

    fn factor_changes(
        &self,
        family: &str,
        after: u64,
    ) -> std::io::Result<ai6::directorates::registry::factors::FactorChanges> {
        self.changes.fetch_add(1, Ordering::SeqCst);
        if self.failing.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("the Registry is down"));
        }
        self.inner.factor_changes(family, after)
    }

    fn factor_update(
        &self,
        family: &str,
        key: &str,
        edit: &mut ai6::directorates::registry::factors::FactorEdit<'_>,
    ) -> std::io::Result<()> {
        self.inner.factor_update(family, key, edit)
    }

    fn factor_retain(
        &self,
        family: &str,
        keep: &mut ai6::directorates::registry::factors::FactorKeep<'_>,
    ) -> std::io::Result<usize> {
        self.inner.factor_retain(family, keep)
    }
}

#[test]
fn many_links_read_the_copy_and_the_registry_is_asked_once_per_poll() {
    let directory = tempfile::tempdir().unwrap();
    let counting = Arc::new(Counting {
        inner: ai6::FileRegistry::open(directory.path()),
        changes: 0.into(),
        gets: 0.into(),
        failing: AtomicBool::new(false),
    });
    counting
        .inner
        .enrol_station_link("worker", "sha256:aa", None, 10.0)
        .unwrap();
    let cache = Arc::new(crate::station_link::LinkCache::new(counting.clone()));
    cache.poll().unwrap();
    // Two hundred links recheck the Station five times each.
    let readers: Vec<_> = (0..8)
        .map(|_| {
            let cache = Arc::clone(&cache);
            std::thread::spawn(move || {
                for _ in 0..125 {
                    assert!(cache.current("worker", Duration::from_secs(60)).is_some());
                }
            })
        })
        .collect();
    for reader in readers {
        reader.join().unwrap();
    }
    assert_eq!(
        counting.changes.load(Ordering::SeqCst),
        1,
        "one poll, however many links"
    );
    assert_eq!(
        counting.gets.load(Ordering::SeqCst),
        0,
        "a link never reads the Registry"
    );
    cache.poll().unwrap();
    assert_eq!(
        counting.changes.load(Ordering::SeqCst),
        2,
        "one per interval"
    );
}

#[test]
fn a_copy_older_than_the_staleness_serves_nothing_and_a_registry_that_answers_again_serves_again() {
    let directory = tempfile::tempdir().unwrap();
    let counting = Arc::new(Counting {
        inner: ai6::FileRegistry::open(directory.path()),
        changes: 0.into(),
        gets: 0.into(),
        failing: AtomicBool::new(false),
    });
    counting
        .inner
        .enrol_station_link("worker", "sha256:aa", None, 10.0)
        .unwrap();
    let cache = crate::station_link::LinkCache::new(counting.clone());
    assert!(
        cache.current("worker", Duration::from_secs(60)).is_none(),
        "nothing was ever read"
    );
    cache.poll().unwrap();
    assert!(cache.current("worker", Duration::from_secs(60)).is_some());
    counting.failing.store(true, Ordering::SeqCst);
    assert!(cache.poll().is_err());
    std::thread::sleep(Duration::from_millis(40));
    assert!(
        cache.current("worker", Duration::from_millis(10)).is_none(),
        "the Registry has not answered lately: fail closed"
    );
    assert!(
        cache.current("worker", Duration::from_secs(60)).is_some(),
        "within a longer staleness the last answer still holds"
    );
    counting.failing.store(false, Ordering::SeqCst);
    cache.poll().unwrap();
    assert!(cache.current("worker", Duration::from_millis(10)).is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn gateways_with_different_link_keys_on_one_registry_say_so() {
    let rig = rig().await;
    let same = second_gateway(&rig).await;
    let other_key = rig._directory.path().join("another-link-key");
    let different = restarted_configured(&rig.served, ai6::UnexLimits::default(), {
        let key = other_key.clone();
        move |gateway| gateway.browser_links(&key, false).unwrap()
    })
    .await;
    assert!(
        rig.gateway.record_link_key_as("host-a").unwrap().is_empty(),
        "the first to record agrees with itself"
    );
    assert!(
        same.gateway
            .record_link_key_as("host-b")
            .unwrap()
            .is_empty(),
        "a replica with the same key"
    );
    let disagreeing = different.gateway.record_link_key_as("host-c").unwrap();
    assert_eq!(disagreeing.len(), 2, "{disagreeing:?}");
    assert!(disagreeing.iter().any(|line| line.starts_with("host-a (")));
    assert!(disagreeing.iter().any(|line| line.starts_with("host-b (")));
    // A restart of a host with its key restored replaces its record: no one disagrees.
    assert!(
        rig.gateway
            .record_link_key_as("host-a")
            .unwrap()
            .iter()
            .all(|line| line.starts_with("host-c (")),
        "the others see the different one"
    );
}

/// Types `text` into `run` as a person attached with the write lease, and returns the frame.
async fn type_into(rig: &Rig, run: &str, text: &[u8]) -> Vec<u8> {
    let run = RunId::new(run).unwrap();
    let token = rig
        .gateway
        .issue_attach_token(
            STATION_TOKEN,
            AttachGrant {
                operation_id: OperationId::new("G").unwrap(),
                mission_id: MissionId::new("mission-g").unwrap(),
                run_id: run.clone(),
                mode: AttachMode::Write,
            },
        )
        .await
        .unwrap();
    let ticket = rig.gateway.exchange_attach_token(&token).await.unwrap();
    let writer = rig.gateway.attach(&run, &ticket, 0).await.unwrap();
    let typed = TerminalData::new(run.clone(), 1, TerminalDirection::Input, text.to_vec()).unwrap();
    let (_, input) = terminal_frames(&typed).unwrap();
    rig.gateway
        .submit_input(&run, &writer.connection_id, input.clone())
        .await
        .unwrap();
    input
}

/// Registers `run` of Mission `mission-g` as held by `station`.
async fn register_for(rig: &Rig, run: &str, station: &str) {
    rig.gateway
        .register_run_for(
            STATION_TOKEN,
            OperationId::new("G").unwrap(),
            MissionId::new("mission-g").unwrap(),
            RunId::new(run).unwrap(),
            Some(station),
        )
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn input_typed_into_another_stations_run_never_reaches_this_station_on_the_link() {
    let rig = rig().await;
    register_for(&rig, "run-hq", "hq").await;
    register_for(&rig, "run-worker", "worker").await;
    let station = identity();
    let base = rig.served.base.clone();
    let offer = offer(&base, "worker", &station).await;
    let (orders, taken) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let linked = {
        let (stop, offer) = (Arc::clone(&stop), offer.clone());
        tokio::task::spawn_blocking(move || {
            connect(&base, &offer, &station, "worker", |sealed| {
                let watching = Arc::clone(&stop);
                serve(sealed, &offer, Script { orders }, |mux| {
                    hold(mux, &watching)
                });
            })
        })
    };
    // Typed first, so it would be taken first if the link took whatever came.
    type_into(&rig, "run-hq", b"for hq\r").await;
    let own = type_into(&rig, "run-worker", b"for worker\r").await;
    let ((order, bytes), more) = tokio::task::spawn_blocking(move || {
        let first = taken.recv_timeout(WAIT).unwrap();
        let more = taken.recv_timeout(Duration::from_millis(1_500)).ok();
        (first, more)
    })
    .await
    .unwrap();
    assert!(more.is_none(), "nothing else reached the Station: {more:?}");
    assert_eq!(
        order,
        Order::Input {
            operation_id: "G".to_owned(),
            mission_id: "mission-g".to_owned(),
            run_id: "run-worker".to_owned(),
        },
        "the Station's own Run's input, and not hq's"
    );
    assert_eq!(bytes, own);
    stop.store(true, Ordering::SeqCst);
    linked.await.unwrap();
    // hq's input is still waiting for hq.
    let for_hq = rig
        .gateway
        .receive_agent_input_for("hq", Duration::from_millis(500))
        .await
        .expect("hq's input waited for hq");
    assert_eq!(for_hq.run_id.as_str(), "run-hq");
}

#[tokio::test(flavor = "multi_thread")]
async fn input_typed_into_another_stations_run_never_reaches_this_station_over_http() {
    let rig = rig().await;
    register_for(&rig, "run-hq", "hq").await;
    register_for(&rig, "run-worker", "worker").await;
    type_into(&rig, "run-hq", b"for hq\r").await;
    let poll = |station: &'static str| {
        let base = rig.served.base.clone();
        async move {
            reqwest::Client::new()
                .get(format!(
                    "{base}/v1/station/inputs/next?station={station}&wait_ms=50"
                ))
                .bearer_auth(STATION_TOKEN)
                .send()
                .await
                .unwrap()
        }
    };
    assert_eq!(
        poll("worker").await.status(),
        StatusCode::NO_CONTENT,
        "worker is not handed what was typed into hq's Run"
    );
    let named = reqwest::Client::new()
        .get(format!(
            "{}/v1/station/inputs/next?wait_ms=50",
            rig.served.base
        ))
        .bearer_auth(STATION_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(
        named.status(),
        StatusCode::NO_CONTENT,
        "nor a caller of the shared token that names no Station"
    );
    let theirs = poll("hq").await;
    assert_eq!(theirs.status(), StatusCode::OK);
    assert_eq!(theirs.headers()["x-ai6-run-id"].to_str().unwrap(), "run-hq");
}

#[cfg(feature = "cli")]
#[tokio::test(flavor = "multi_thread")]
async fn a_certified_station_takes_the_input_of_its_own_runs_alone_over_http() {
    let root = certified::root();
    let trust = pinned(&root);
    let rig = rig_with(ROLES, move |gateway| gateway.secret_trust(trust)).await;
    register_for(&rig, "run-hq", "hq").await;
    register_for(&rig, "run-worker", "worker").await;
    type_into(&rig, "run-hq", b"for hq\r").await;
    let worker = certified::credential(&root, "worker", 1);
    let hq = certified::credential(&root, "hq", 2);
    assert_eq!(
        certified::next_input(&rig.served.base, &worker)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    let theirs = certified::next_input(&rig.served.base, &hq).await;
    assert_eq!(theirs.status(), StatusCode::OK);
    assert_eq!(theirs.headers()["x-ai6-run-id"].to_str().unwrap(), "run-hq");
}
