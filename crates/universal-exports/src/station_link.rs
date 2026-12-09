//! The link a Station holds open to this gateway.
//!
//! A Station enrols the key of its link over HTTP, proved as every Station request is
//! (`POST /v1/station/link`), and then dials `GET /v1/links/station`. The link proves that key,
//! names the Station in its first sealed message and is served only when the key is the one
//! enrolled for that Station: a key enrolled for another, or for none, is refused. The enrolment
//! lives in the Registry (`ai6::StationLinkStore`), so every gateway sharing it serves a link for
//! the key any of them enrolled, and a re-enrolment on one ends the old key's links on all of them
//! within `[unex.gateway] station_recheck`.
//!
//! `diptel/1`, opened by the Station, carries what its Runs publish, answered as the HTTP routes
//! answer it (same helpers, same statuses). `a2a/1`, opened here, carries what this gateway asks
//! of the Station: each control and each terminal input is an A2A message to the Station's agent,
//! and its answer is the task the message became. While a Station's link is up its controls and
//! inputs go this way; when it is not, the Station polls the HTTP routes as before.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ai6::wire::link::{
    DIPTEL, Done, Enrolment, FRAME_MEDIA_TYPE, Hello, LINK_PATH, Offer, Order, Publish, Reply,
    Welcome, unframe,
};
use ai6_diptel::control_frames;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Extension, State};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cabuya::auth::{self, Proof, Sealed};
use cabuya::link::{self, Host, Options, Services};
use cabuya::mux::{LinkState, Mux, Side};
use cabuya::peers::{NoEvents, PeerRecord, PeerStore};
use coqui_a2a::model::{Message, Part, Role, SendMessageRequest, SendMessageResponse, Task};
use coqui_a2a::{Client, ClientTimeouts};
use coqui_peer::PeerId;
use coqui_transport_web::Channel;
use tokio::runtime::Handle;

use super::*;
use crate::browser_link::{message_bytes, mux_record_bytes, record_bytes, spawn_link};
use crate::moneypenny::links::socket::SocketChannel;
use crate::station_auth::StationCaller;

/// The least a pump waits for work, so a setting of zero cannot make it spin.
const LEAST_WAIT: Duration = Duration::from_millis(50);

/// What this gateway holds of its Stations' links: which Station has a link up here, and how many
/// have not proved a key yet. The keys are enrolled in the Registry, not here.
#[derive(Default)]
pub(crate) struct StationLinks {
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    /// The live link of each Station, by the flag that ends it.
    proven: HashMap<String, Arc<AtomicBool>>,
    unproven: usize,
}

impl StationLinks {
    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A place among the links that proved nothing yet, or `None` when `limit` is used up.
    fn admit(self: &Arc<Self>, limit: ai6::Limit, wait: Duration) -> Option<Unproven> {
        let mut held = self.held();
        if !limit.allows(held.unproven + 1) {
            return None;
        }
        held.unproven += 1;
        Some(Unproven {
            links: Arc::clone(self),
            deadline: Instant::now() + wait,
        })
    }

    /// The place of `station`'s link once it proved the key enrolled for it. A link the Station
    /// already holds is ended: the new one is the Station's, and the old may be half open.
    /// `None` when `limit` links of other Stations hold the places.
    fn take_place(self: &Arc<Self>, station: &str, limit: ai6::Limit) -> Option<Place> {
        let mut held = self.held();
        if !held.proven.contains_key(station) && !limit.allows(held.proven.len() + 1) {
            return None;
        }
        let ended = Arc::new(AtomicBool::new(false));
        if let Some(old) = held.proven.insert(station.to_owned(), Arc::clone(&ended)) {
            old.store(true, Ordering::SeqCst);
        }
        Some(Place {
            links: Arc::clone(self),
            station: station.to_owned(),
            ended,
        })
    }
}

/// The place of a link that has not proved a key, with the one deadline that covers the proof
/// and the Station's naming itself.
struct Unproven {
    links: Arc<StationLinks>,
    deadline: Instant,
}

impl Unproven {
    fn left(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }
}

impl Drop for Unproven {
    fn drop(&mut self) {
        let mut held = self.links.held();
        held.unproven = held.unproven.saturating_sub(1);
    }
}

/// The place of a Station's proven link, held while it serves.
struct Place {
    links: Arc<StationLinks>,
    station: String,
    ended: Arc<AtomicBool>,
}

impl Place {
    fn ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut held = self.links.held();
        if held
            .proven
            .get(&self.station)
            .is_some_and(|flag| Arc::ptr_eq(flag, &self.ended))
        {
            held.proven.remove(&self.station);
        }
        self.ended.store(true, Ordering::SeqCst);
    }
}

/// What a link may do: exactly what the Station's enrolled key is granted, while the Registry
/// holds that enrolment. The revision pins the enrolment the link proved: a key enrolled again
/// after another is a new enrolment, and the old links of it end.
struct Binding {
    registry: Arc<dyn RegistryBackend>,
    station: String,
    peer: String,
    revision: u64,
}

impl Binding {
    /// The binding of `peer` to what the Registry holds for `station`; `None` when it holds
    /// another key, none, or cannot be read.
    fn of(registry: Arc<dyn RegistryBackend>, station: &str, peer: &str) -> Option<Self> {
        let held = registry.station_link(station).ok().flatten()?;
        (held.peer == peer).then(|| Self {
            registry,
            station: station.to_owned(),
            peer: peer.to_owned(),
            revision: held.revision,
        })
    }

    /// Whether the Registry holds the enrolment this link proved. A Registry that cannot be read
    /// holds none as far as this link is concerned: the Station dials again.
    fn enrolled(&self) -> bool {
        self.registry
            .station_link(&self.station)
            .ok()
            .flatten()
            .is_some_and(|held| held.peer == self.peer && held.revision == self.revision)
    }
}

impl PeerStore for Binding {
    fn get(&self, peer: &str) -> Result<Option<PeerRecord>, cabuya::Error> {
        Ok((peer == self.peer && self.enrolled()).then(|| {
            PeerRecord::new(peer)
                .granting(DIPTEL)
                .claiming("station", &self.station)
        }))
    }

    fn put(&self, _: &PeerRecord) -> Result<(), cabuya::Error> {
        Err(cabuya::Error::Identity(
            "a Station enrols its link key over HTTP".into(),
        ))
    }

    fn remove(&self, _: &str) -> Result<(), cabuya::Error> {
        Err(cabuya::Error::Identity(
            "a Station's link key is replaced by enrolling another".into(),
        ))
    }
}

/// `POST /v1/station/link`: enrols the key a Station links with and says where to dial and whom
/// to expect. A certified Station enrols its own key only, and a re-enrolment replaces the key.
/// The enrolment is kept in the Registry, so the link may be dialled at any gateway sharing it.
pub(crate) async fn enrol(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Extension(caller): Extension<StationCaller>,
    Json(request): Json<Enrolment>,
) -> Result<Json<Offer>, ApiError> {
    gateway.authenticate_station(bearer(&headers)?)?;
    caller.admits(&request.station)?;
    ai6::StationSettings::try_new(request.station.clone(), 1)
        .map_err(|_| ApiError::bad_request())?;
    let peer: PeerId = request.peer.parse().map_err(|_| ApiError::bad_request())?;
    let browser = gateway
        .browser_links
        .clone()
        .ok_or_else(ApiError::unavailable)?;
    let peer = peer.to_string();
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let (station, at) = (request.station.clone(), unix_timestamp()?);
    tokio::task::spawn_blocking(move || {
        let (_, changed) = registry.enrol_station_link(&station, &peer, at)?;
        if changed {
            registry.record_audit(&ai6::AuditRecord {
                id: Uuid::new_v4().to_string(),
                actor: format!("station:{station}"),
                action: "station.link.enrol".to_owned(),
                operation: String::new(),
                resource: Some(format!("station:{station}")),
                target: peer,
                at,
            })?;
        }
        Ok::<_, std::io::Error>(())
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::internal())?;
    Ok(Json(Offer {
        peer: browser.proof().peer_id().to_string(),
        path: LINK_PATH.to_owned(),
        max_message: message_bytes(&gateway),
    }))
}

/// `GET /v1/links/station`: the link itself. It carries its own proof, so it sits outside
/// `/v1/station/`, where every request is proved by its own header.
pub(crate) async fn socket(
    State(gateway): State<Gateway>,
    upgrade: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let browser = gateway
        .browser_links
        .clone()
        .ok_or_else(ApiError::unavailable)?;
    let limits = gateway.config.unex().gateway.clone();
    let place = gateway
        .station_links
        .admit(limits.station_unproven_links, limits.station_proof_wait.0)
        .ok_or_else(ApiError::unavailable)?;
    let bound = record_bytes();
    let buffer = limits.socket_buffer_bytes.or_max();
    Ok(upgrade
        .max_message_size(bound)
        .max_frame_size(bound)
        .max_write_buffer_size(bound.saturating_mul(2).max(buffer))
        .on_upgrade(move |socket| async move {
            let channel = SocketChannel::new(socket, bound.max(buffer));
            if !channel.first_message(place.left()).await {
                channel.close();
                return;
            }
            let runtime = Handle::current();
            spawn_link(move || {
                run(&channel, &gateway, browser.proof(), &runtime, place);
                channel.close();
            });
        }))
}

/// One link, from its proof to its end.
fn run<C: Channel>(
    channel: &C,
    gateway: &Gateway,
    proof: &Proof,
    runtime: &Handle,
    unproven: Unproven,
) {
    let Ok(proven) = auth::prove(proof, channel, unproven.left(), mux_record_bytes()) else {
        return;
    };
    let peer = proven.peer.to_string();
    let sealed = Sealed::new(channel, proven.session);
    let Ok(Some(first)) = sealed.receive(Some(unproven.left())) else {
        return;
    };
    let Ok(hello) = serde_json::from_slice::<Hello>(&first) else {
        return;
    };
    let station = hello.station.clone();
    let links = Arc::clone(&gateway.station_links);
    let Some(registry) = gateway.registry.clone() else {
        return;
    };
    let Some(binding) = Binding::of(registry, &station, &peer) else {
        tracing::info!(
            "a link was refused: {peer} is not the key enrolled for Station \
             {station}"
        );
        return;
    };
    let limits = gateway.config.unex().gateway.clone();
    let Some(place) = links.take_place(&station, limits.station_links) else {
        return;
    };
    drop(unproven);
    let recheck = limits.station_recheck.0;
    let sealed = sealed
        .with_check(|| !place.ended() && binding.enrolled())
        .with_check_every(recheck);
    let max_message = message_bytes(gateway);
    let Ok(welcome) = serde_json::to_vec(&Welcome { max_message }) else {
        return;
    };
    if sealed.send(&welcome).is_err() {
        return;
    }
    let mut options = Options::default();
    options.limits.max_message = max_message;
    options.recheck = recheck;
    let services = {
        let (gateway, runtime, station) = (gateway.clone(), runtime.clone(), station.clone());
        Services::default().with(
            DIPTEL,
            Box::new(move |stream, _| publishing(stream, &gateway, &runtime, &station)),
        )
    };
    let host = Host {
        store: &binding,
        services: &services,
        events: &NoEvents,
    };
    link::serve_with(
        &sealed,
        Side::Answered,
        options,
        None,
        &peer,
        &host,
        |mux| {
            orders(mux, gateway, runtime, &station, hello.fresh, &place);
        },
    );
    sealed.close();
}

/// Answers what the Station publishes on its `diptel/1` stream, one request at a time.
fn publishing(
    stream: &dyn cabuya::mux::LinkStream,
    gateway: &Gateway,
    runtime: &Handle,
    station: &str,
) {
    while let Ok(Some(message)) = stream.receive(None) {
        let reply = match unframe::<Publish>(&message) {
            Some((publish, bytes)) => publish_one(gateway, runtime, station, publish, bytes),
            None => Reply {
                status: StatusCode::BAD_REQUEST.as_u16(),
                registered: None,
            },
        };
        let Ok(reply) = serde_json::to_vec(&reply) else {
            break;
        };
        if stream.send(&reply).is_err() {
            break;
        }
    }
    stream.close();
}

/// Runs `future` on the gateway's runtime and waits for it on this thread; `None` once the runtime
/// is gone, which ends whatever loop asked.
fn on_runtime<T: Send + 'static>(
    runtime: &Handle,
    future: impl std::future::Future<Output = T> + Send + 'static,
) -> Option<T> {
    let (done, waiting) = std::sync::mpsc::sync_channel(1);
    runtime.spawn(async move {
        let _ = done.send(future.await);
    });
    waiting.recv().ok()
}

/// What the HTTP route of `publish` would answer.
fn publish_one(
    gateway: &Gateway,
    runtime: &Handle,
    station: &str,
    publish: Publish,
    bytes: &[u8],
) -> Reply {
    let gateway = gateway.clone();
    let station = station.to_owned();
    let bytes = bytes.to_vec();
    let answered = on_runtime(runtime, async move {
        let token = gateway.config.station_token.clone();
        let status = |outcome: Result<(), ApiError>| Reply {
            status: match outcome {
                Ok(()) => StatusCode::ACCEPTED,
                Err(error) => error.status,
            }
            .as_u16(),
            registered: None,
        };
        match publish {
            Publish::Register(request) => {
                match register_for_station(&gateway, &token, *request, Some(station)).await {
                    Ok(registered) => Reply {
                        status: StatusCode::CREATED.as_u16(),
                        registered: Some(registered),
                    },
                    Err(error) => Reply {
                        status: error.status.as_u16(),
                        registered: None,
                    },
                }
            }
            Publish::Lifecycle {
                run_id,
                sequence,
                report,
            } => status(lifecycle_for_station(&gateway, &token, run_id, sequence, report).await),
            Publish::Terminal { run_id, sequence } => {
                status(terminal_for_station(&gateway, &token, run_id, sequence, bytes).await)
            }
        }
    });
    answered.unwrap_or(Reply {
        status: StatusCode::SERVICE_UNAVAILABLE.as_u16(),
        registered: None,
    })
}

/// Whether orders may still go to the Station on this link.
fn up<C: Channel>(mux: &Mux<'_, C>, place: &Place) -> bool {
    matches!(mux.link_state(), LinkState::Up) && !place.ended()
}

/// Carries what the gateway holds for the Station to it on `a2a/1` until the link ends: its
/// controls, and the input people type at its Runs.
fn orders<C: Channel>(
    mux: &Mux<'_, C>,
    gateway: &Gateway,
    runtime: &Handle,
    station: &str,
    fresh: bool,
    place: &Place,
) {
    std::thread::scope(|scope| {
        scope.spawn(|| controls(mux, gateway, runtime, station, fresh, place));
        scope.spawn(|| inputs(mux, gateway, runtime, station, place));
    });
}

fn client<'m, 'c, C: Channel>(mux: &'m Mux<'c, C>, gateway: &Gateway) -> Client<'m, 'c, C> {
    let mut timeouts = ClientTimeouts::default();
    timeouts.answer = gateway.config.unex().controls.ttl.0;
    Client::new(mux).with_timeouts(timeouts)
}

fn poll_wait(gateway: &Gateway) -> Duration {
    let table = &gateway.config.unex().controls;
    table
        .max_poll_wait
        .get()
        .map_or(table.poll_wait.0, |most| table.poll_wait.0.min(most))
        .max(LEAST_WAIT)
}

fn controls<C: Channel>(
    mux: &Mux<'_, C>,
    gateway: &Gateway,
    runtime: &Handle,
    station: &str,
    mut fresh: bool,
    place: &Place,
) {
    let client = client(mux, gateway);
    while up(mux, place) {
        let wait = poll_wait(gateway);
        let taken = on_runtime(runtime, {
            let (gateway, station, fresh) = (
                gateway.clone(),
                station.to_owned(),
                std::mem::take(&mut fresh),
            );
            async move { gateway.next_control(&station, wait, fresh).await }
        });
        match taken {
            None => return,
            Some(Ok(Some(control))) => {
                let Ok((_, frame)) = control_frames(&control) else {
                    continue;
                };
                let id = control.control_id().as_str().to_owned();
                let context = control.mission_id().as_str().to_owned();
                let Some(request) = order(&Order::Control, &frame, &context) else {
                    continue;
                };
                // Handed over and never answered is what a Station that stopped mid-control
                // leaves; the control expires, or is handed again to the Station's next start.
                // A Station answers for its own controls only, as a certified one does over HTTP.
                if let Some(Done::Control(report)) = answer(client.send_message(&request))
                    && report.station == station
                {
                    let gateway = gateway.clone();
                    let _ = on_runtime(runtime, async move {
                        gateway.finish_station_control(&id, report.into()).await
                    });
                }
            }
            Some(Ok(None)) => {}
            Some(Err(_)) => std::thread::sleep(wait),
        }
    }
}

fn inputs<C: Channel>(
    mux: &Mux<'_, C>,
    gateway: &Gateway,
    runtime: &Handle,
    station: &str,
    place: &Place,
) {
    let client = client(mux, gateway);
    while up(mux, place) {
        let wait = poll_wait(gateway);
        let taken = on_runtime(runtime, {
            let (gateway, station) = (gateway.clone(), station.to_owned());
            async move { gateway.receive_agent_input_for(&station, wait).await }
        });
        let Some(input) = taken else {
            return;
        };
        let Some(input) = input else {
            continue;
        };
        let carried = Order::Input {
            operation_id: input.operation_id.to_string(),
            mission_id: input.mission_id.to_string(),
            run_id: input.run_id.to_string(),
        };
        if let Some(request) = order(&carried, &input.frame, input.run_id.as_str()) {
            let _ = client.send_message(&request);
        }
    }
}

/// The message that carries `order`: the order as a data part and `frame` as a raw part.
fn order(order: &Order, frame: &[u8], context: &str) -> Option<SendMessageRequest> {
    let data = serde_json::to_value(order).ok()?;
    let frame = Part {
        raw: Some(STANDARD.encode(frame)),
        media_type: Some(FRAME_MEDIA_TYPE.to_owned()),
        ..Part::default()
    };
    Some(SendMessageRequest::new(Message {
        message_id: Uuid::new_v4().to_string(),
        context_id: Some(context.to_owned()),
        role: Role::User,
        parts: vec![Part::data(data), frame],
        ..Message::default()
    }))
}

/// What the Station answered: the data part of its task's status message.
fn answer(sent: Result<SendMessageResponse, coqui_a2a::ClientError>) -> Option<Done> {
    let Ok(SendMessageResponse::Task(task)) = sent else {
        return None;
    };
    done_of(&task)
}

fn done_of(task: &Task) -> Option<Done> {
    let message = task.status.message.as_ref()?;
    let data = message.parts.iter().find_map(|part| part.data.clone())?;
    serde_json::from_value(data).ok()
}
