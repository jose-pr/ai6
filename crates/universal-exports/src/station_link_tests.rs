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
    let directory = tempfile::tempdir().unwrap();
    let key = directory.path().join("link-key");
    let kept: Arc<Mutex<Option<Gateway>>> = Arc::default();
    let keep = Arc::clone(&kept);
    let opens = key.clone();
    let served = served_configured(ROLES, None, None, move |gateway| {
        let gateway = gateway.browser_links(&opens, false).unwrap();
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
    let key = rig.key.clone();
    restarted_configured(&rig.served, ai6::UnexLimits::default(), move |gateway| {
        gateway.browser_links(&key, false).unwrap()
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
