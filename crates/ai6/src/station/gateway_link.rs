//! The Station's link to Universal Exports.
//!
//! The Station enrols the key of its link with the gateway over HTTP, proved as every Station
//! request is, and the gateway names itself: its link key, which the Station pins, and where to
//! dial. The link proves that key both ways, names the Station in its first sealed message and
//! is served only if the gateway holds that key enrolled for this Station.
//!
//! Over it the Station opens one `diptel/1` stream and publishes Runs on it, numbered as the
//! HTTP routes number them, and the gateway opens `a2a/1` streams to give the Station its
//! controls and its Runs' terminal input as A2A messages to the Station's agent. While the link
//! is up the Station's HTTP polls for those rest, and a publish that finds the link down, or
//! loses it on the way, goes over HTTP: a repeat of an event the gateway already holds answers
//! `409`, which the publisher already reads as "have it". Every message is typed in
//! [`crate::wire::link`].

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cabuya::auth::{self, Identity, Method, Proof, Sealed, Trust};
use cabuya::link::{self, Host, Options, Services};
use cabuya::mux::{Heartbeat, LinkState, Mux, Side};
use cabuya::peers::{NoEvents, PeerRecord, PeerStore};
use coqui_a2a::error::{A2aError, ErrorKind};
use coqui_a2a::model::{
    AgentCard, CancelTaskRequest, GetTaskRequest, ListTasksRequest, ListTasksResponse, Message,
    Part, Role, SendMessageRequest, SendMessageResponse, Task, TaskState,
};
use coqui_a2a::tasks::TaskStore;
use coqui_a2a::{Agent, Caller, PROTOCOL, Server};
use coqui_peer::PeerId;
use coqui_transport_web::websocket::{Dialer, Frames};
use coqui_transport_web::{Channel, Dialer as _, Kind, Limits as TransportLimits};
use url::Url;

use crate::private_file::open_link_key;
use crate::station::limits::{GatewayLink, PublisherLimits};
use crate::station::publisher::{
    GatewayTrust, LiveLimits, Retry, gateway_agent, sleep_while_running,
};
use crate::wire::link::{
    DIPTEL, Done, ENROLMENT_PATH, Enrolment, Hello, Offer, Order, Publish, Reply, Welcome, frame,
};

/// What carries out an order the gateway gave on the link: the Station's own handling of a control
/// or of terminal input, the same code the HTTP polls reach. It blocks until the order is done.
pub(crate) type Carry = Arc<dyn Fn(Order, Vec<u8>) -> Done + Send + Sync>;

/// Where a Station keeps its link key and what it calls itself.
#[derive(Debug, Clone)]
pub(crate) struct LinkConfig {
    pub(crate) station: String,
    pub(crate) identity: PathBuf,
}

/// One request waiting for the driver of the `diptel/1` stream, and where its answer goes.
struct Call {
    message: Vec<u8>,
    answer: SyncSender<Option<Vec<u8>>>,
}

/// What the Station's other workers see of the link. Cheap to clone.
#[derive(Clone)]
pub(crate) struct LinkHandle(Arc<Shared>);

struct Shared {
    /// The link is up: the gateway gives orders on it, so the Station's HTTP polls rest.
    serving: AtomicBool,
    /// The Station takes orders now; the link is not dialed before.
    ready: AtomicBool,
    /// No link of this process has yet been welcomed.
    fresh: AtomicBool,
    driver: Mutex<Option<SyncSender<Call>>>,
    status: Mutex<Status>,
    /// The Station's own ID, once it takes its controls: the HTTP input poll names it.
    station: Mutex<Option<String>>,
    /// Since when the link has not been up: the start, or the end of the last one.
    down_since: Mutex<Instant>,
}

#[derive(Default)]
struct Status {
    /// Why the link is not up, as the Station last found.
    why: Option<String>,
    /// What was last said on standard error, so each reason is said once.
    said: Option<String>,
}

/// What the Station's health says of the link.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct LinkHealth {
    /// `[publisher] gateway_link`: `auto`, `on` or `off`.
    pub(crate) mode: &'static str,
    pub(crate) up: bool,
    /// Why there is no link, when the setting asks for one.
    pub(crate) error: Option<String>,
}

impl LinkHealth {
    /// The link of a Station that publishes nowhere.
    pub(crate) fn off() -> Self {
        Self {
            mode: GatewayLink::Off.name(),
            up: false,
            error: None,
        }
    }
}

impl LinkHandle {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Shared {
            serving: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            fresh: AtomicBool::new(true),
            driver: Mutex::new(None),
            status: Mutex::new(Status::default()),
            station: Mutex::new(None),
            down_since: Mutex::new(Instant::now()),
        }))
    }

    /// Names the Station, so its HTTP input poll asks for the input of its own Runs.
    pub(crate) fn name_station(&self, station: &str) {
        *self
            .0
            .station
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(station.to_owned());
    }

    /// The Station's ID, once named.
    pub(crate) fn station(&self) -> Option<String> {
        self.0
            .station
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether the gateway gives this Station its controls and input on the link now.
    pub(crate) fn is_up(&self) -> bool {
        self.0.serving.load(Ordering::Acquire)
    }

    /// Lets the link be dialed: the Station takes its orders from here on.
    pub(crate) fn ready(&self) {
        self.0.ready.store(true, Ordering::Release);
    }

    /// Whether this is the first ask of this process for what the gateway handed it and never
    /// heard of: true once, to whichever of the HTTP poll and the link asks first.
    pub(crate) fn take_fresh(&self) -> bool {
        self.0.fresh.swap(false, Ordering::AcqRel)
    }

    fn restore_fresh(&self, fresh: bool) {
        if fresh {
            self.0.fresh.store(true, Ordering::Release);
        }
    }

    /// Publishes `request` on the link and returns what the gateway answered; `None` when the
    /// link is down or was lost on the way, which says nothing of whether the gateway took it.
    pub(crate) fn publish(
        &self,
        request: &Publish,
        payload: &[u8],
        wait: Duration,
    ) -> Option<Reply> {
        let driver = self
            .0
            .driver
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()?;
        let message = frame(request, payload).ok()?;
        let (answer, answered) = mpsc::sync_channel(1);
        driver.send(Call { message, answer }).ok()?;
        let bytes = answered.recv_timeout(wait.saturating_mul(2)).ok()??;
        serde_json::from_slice(&bytes).ok()
    }

    /// The link as the Station's health reports it.
    pub(crate) fn health(&self, mode: GatewayLink) -> LinkHealth {
        let up = self.is_up();
        let error = if up || !mode.dials() {
            None
        } else {
            Some(
                self.status()
                    .why
                    .clone()
                    .unwrap_or_else(|| "the link has not come up yet".to_owned()),
            )
        };
        LinkHealth {
            mode: mode.name(),
            up,
            error,
        }
    }

    /// What keeps a link the setting insists on from being up, for the Station's check-in: `None`
    /// when the link is up, or when the setting leaves it optional (`auto`) or off, which show
    /// only in [`health`](Self::health). A link that has been down no longer than `grace` is no
    /// fault (the Station has just started, or is dialling again after one ended) unless a dial
    /// has failed since.
    pub(crate) fn fault(&self, mode: GatewayLink, grace: Duration) -> Option<String> {
        if mode != GatewayLink::On || self.is_up() {
            return None;
        }
        let why = self.status().why.clone();
        let down = self
            .0
            .down_since
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .elapsed();
        if why.is_none() && down <= grace {
            return None;
        }
        Some(why.unwrap_or_else(|| "the link has not come up yet".to_owned()))
    }

    /// Notes that the link just ended.
    fn mark_down(&self) {
        *self
            .0
            .down_since
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    fn status(&self) -> std::sync::MutexGuard<'_, Status> {
        self.0.status.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Says why the link is not up. With `on` that is a warning, said once for each reason.
    pub(crate) fn failed(&self, mode: GatewayLink, why: &str) {
        let mut status = self.status();
        status.why = Some(why.to_owned());
        if mode == GatewayLink::On && status.said.as_deref() != Some(why) {
            tracing::warn!(
                "[publisher] gateway_link is on and this Station has no link to \
                 Universal Exports ({why}); it publishes over HTTP meanwhile"
            );
            status.said = Some(why.to_owned());
        }
    }

    fn connected(&self) {
        let mut status = self.status();
        status.why = None;
        status.said = None;
    }

    fn attach(&self, driver: SyncSender<Call>) {
        *self.0.driver.lock().unwrap_or_else(PoisonError::into_inner) = Some(driver);
    }

    fn detach(&self) {
        *self.0.driver.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// What the dialing thread has: the Station's own and the gateway's coordinates.
pub(crate) struct Dialing {
    pub(crate) config: LinkConfig,
    pub(crate) handle: LinkHandle,
    pub(crate) origin: Url,
    pub(crate) token: String,
    pub(crate) tls: GatewayTrust,
    pub(crate) limits: LiveLimits,
    pub(crate) running: Arc<AtomicBool>,
    pub(crate) carry: Carry,
}

impl Dialing {
    /// Starts the thread that dials the gateway while the setting says to and the Station is
    /// ready, and dials again when the link ends, until `running` goes false.
    pub(crate) fn spawn(self) -> io::Result<JoinHandle<()>> {
        thread::Builder::new()
            .name("ai6-gateway-link".to_owned())
            .spawn(move || self.run())
    }

    fn run(&self) {
        let mut retry = Retry::new(&self.limits.get());
        while self.running.load(Ordering::Acquire) {
            let limits = self.limits.get();
            retry.tune(&limits);
            if !limits.gateway_link.dials() || !self.handle.0.ready.load(Ordering::Acquire) {
                sleep_while_running(limits.input_retry_delay.0, &self.running);
                continue;
            }
            match self.session(&limits) {
                // A link that held and ended is dialled again at once: no reason is kept for it.
                Ok(()) => retry.reset(),
                Err(why) => self.handle.failed(limits.gateway_link, &why),
            }
            retry.pause(&self.running);
        }
    }

    /// One link, from enrolment to its end. `Err` says why there was none.
    fn session(&self, limits: &PublisherLimits) -> Result<(), String> {
        if let Some(parent) = self
            .config
            .identity
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).map_err(|error| format!("the link key: {error}"))?;
        }
        let identity = open_link_key(&self.config.identity, Method::DEFAULT)
            .map_err(|error| format!("the link key: {error}"))?;
        let offer = self.enrol(limits, &identity)?;
        let gateway: PeerId = offer
            .peer
            .parse()
            .map_err(|_| "the gateway named a link key that is not a peer ID".to_owned())?;
        let url = link_url(&self.origin, &offer.path)?;
        let proof = Proof::builder(identity)
            .responders(Trust::pinned([gateway]))
            .build()
            .map_err(|error| format!("the link key: {error}"))?;
        let mut transport = TransportLimits::default();
        transport.max_message = auth::MAX_PROOF_MESSAGE;
        let mut dialer = Dialer::builder().limits(transport).frames(Frames::Binary);
        if url.scheme() == "wss" {
            dialer = dialer.tls(tls_client()?);
        }
        let mut dialer = dialer.build().map_err(|error| error.to_string())?;
        let wait = limits.link_proof_wait.0;
        let channel = dialer
            .dial(Kind::WebSocket, &url, wait)
            .map_err(|failure| format!("could not connect to the gateway's link: {failure}"))?;
        let result = self.serve(&channel, &proof, &gateway, &offer, limits);
        channel.close();
        result
    }

    /// Enrols the link key and learns whom to dial.
    fn enrol(&self, limits: &PublisherLimits, identity: &Identity) -> Result<Offer, String> {
        let agent = gateway_agent(&self.tls, limits.request_timeout.0);
        let url = self
            .origin
            .join(ENROLMENT_PATH)
            .map_err(|error| error.to_string())?;
        let mut response = agent
            .post(url.as_str())
            .header("Authorization", &format!("Bearer {}", self.token))
            .send_json(Enrolment {
                station: self.config.station.clone(),
                peer: identity.peer_id().to_string(),
            })
            .map_err(|error| match error {
                ureq::Error::StatusCode(503) => "this gateway serves no Station links".to_owned(),
                ureq::Error::StatusCode(404 | 405) => {
                    "this gateway does not know Station links".to_owned()
                }
                ureq::Error::StatusCode(401 | 403) => {
                    "the gateway did not accept this Station's credential".to_owned()
                }
                other => format!("the link key could not be enrolled: {other}"),
            })?;
        response
            .body_mut()
            .read_json()
            .map_err(|_| "the gateway's answer to the enrolment was not understood".to_owned())
    }

    /// Proves, introduces the Station and serves the link until it ends.
    fn serve<C: Channel>(
        &self,
        channel: &C,
        proof: &Proof,
        gateway: &PeerId,
        offer: &Offer,
        limits: &PublisherLimits,
    ) -> Result<(), String> {
        let wait = limits.link_proof_wait.0;
        let established = auth::prove_out(
            proof,
            channel,
            wait,
            proof.method().record_length(offer.max_message),
        )
        .map_err(|error| format!("the gateway did not prove itself: {error}"))?;
        let running = Arc::clone(&self.running);
        let sealed = Sealed::new(channel, established.session)
            .with_check(move || running.load(Ordering::Acquire));
        let fresh = self.handle.take_fresh();
        let hello = serde_json::to_vec(&Hello {
            station: self.config.station.clone(),
            fresh,
        })
        .map_err(|error| error.to_string())?;
        let welcomed = sealed.send(&hello).is_ok()
            && matches!(
                sealed.receive(Some(wait)),
                Ok(Some(bytes)) if serde_json::from_slice::<Welcome>(&bytes).is_ok()
            );
        if !welcomed {
            self.handle.restore_fresh(fresh);
            sealed.close();
            return Err("the gateway did not accept the key this Station enrolled".to_owned());
        }
        self.handle.connected();
        let id = gateway.to_string();
        let store = GatewayOnly(id.clone());
        let services = Server::new(StationAgent {
            store: TaskStore::builder().build(),
            carry: Arc::clone(&self.carry),
        })
        .serving(Services::default());
        let host = Host {
            store: &store,
            services: &services,
            events: &NoEvents,
        };
        let mut options = Options::default();
        options.limits.max_message = offer.max_message;
        options.limits.heartbeat = Some(Heartbeat::new(
            limits.link_heartbeat.0,
            limits.link_heartbeat_misses,
        ));
        let (handle, running) = (self.handle.clone(), Arc::clone(&self.running));
        let request_wait = limits.request_timeout.0;
        handle.0.serving.store(true, Ordering::Release);
        link::serve_with(&sealed, Side::Dialed, options, None, &id, &host, |mux| {
            drive(mux, &handle, &running, request_wait);
            // Without its publishing stream this is not the link the Station set out to hold:
            // end it, and dial again.
            sealed.close();
        });
        handle.0.serving.store(false, Ordering::Release);
        handle.mark_down();
        handle.detach();
        sealed.close();
        Ok(())
    }
}

/// The peers the Station lets open streams: the gateway it pinned, for `a2a/1` alone.
struct GatewayOnly(String);

impl PeerStore for GatewayOnly {
    fn get(&self, peer: &str) -> Result<Option<PeerRecord>, cabuya::Error> {
        Ok((peer == self.0).then(|| PeerRecord::new(peer).granting(PROTOCOL)))
    }

    fn put(&self, _: &PeerRecord) -> Result<(), cabuya::Error> {
        Err(cabuya::Error::Identity(
            "the Station's link trusts only the gateway it enrolled with".into(),
        ))
    }

    fn remove(&self, _: &str) -> Result<(), cabuya::Error> {
        Err(cabuya::Error::Identity(
            "the Station's link trusts only the gateway it enrolled with".into(),
        ))
    }
}

/// Opens the `diptel/1` stream and answers the requests the Station's workers hand it, one at a
/// time, until the link ends. A request the link failed on is answered `None`, and the driver
/// stops: the link is lost, and the worker publishes that request over HTTP.
fn drive<C: Channel>(mux: &Mux<'_, C>, handle: &LinkHandle, running: &AtomicBool, wait: Duration) {
    let Ok(stream) = mux.open(DIPTEL) else {
        return;
    };
    let (driver, calls) = mpsc::sync_channel::<Call>(1);
    handle.attach(driver);
    while running.load(Ordering::Acquire) && matches!(mux.link_state(), LinkState::Up) {
        match calls.recv_timeout(Duration::from_millis(100)) {
            Ok(call) => {
                let answer = stream
                    .send(&call.message)
                    .ok()
                    .and_then(|()| stream.receive(Some(wait)).ok().flatten());
                let failed = answer.is_none();
                let _ = call.answer.send(answer);
                if failed {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    handle.detach();
    stream.close();
}

/// The Station's agent: each order the gateway sends becomes a task, ends in the task's state
/// and says what was done in the status message's data part.
struct StationAgent {
    store: TaskStore,
    carry: Carry,
}

impl Agent for StationAgent {
    fn agent_card(&self, _: &Caller<'_>) -> AgentCard {
        AgentCard {
            name: "AI6 Station".to_owned(),
            description: "Takes the controls and the terminal input the gateway gives a Station."
                .to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            ..AgentCard::default()
        }
    }

    fn send_message(
        &self,
        caller: &Caller<'_>,
        request: SendMessageRequest,
    ) -> Result<SendMessageResponse, A2aError> {
        let (order, frame) = order_of(&request.message)?;
        let task = self.store.create(caller, &request)?;
        self.store
            .update_status(&task.id, TaskState::Working, None)?;
        let done = (self.carry)(order, frame);
        let state = match &done {
            Done::Control(report) if report.outcome == "applied" => TaskState::Completed,
            Done::Input { taken: true } => TaskState::Completed,
            Done::Control(_) | Done::Input { .. } => TaskState::Rejected,
        };
        let data = serde_json::to_value(&done)
            .map_err(|_| A2aError::new(ErrorKind::Internal, "the answer could not be written"))?;
        let message = Message {
            message_id: format!("{}-done", task.id),
            role: Role::Agent,
            parts: vec![Part::data(data)],
            ..Message::default()
        };
        Ok(SendMessageResponse::Task(self.store.update_status(
            &task.id,
            state,
            Some(message),
        )?))
    }

    fn get_task(&self, caller: &Caller<'_>, request: GetTaskRequest) -> Result<Task, A2aError> {
        self.store.get(caller, &request)
    }

    fn list_tasks(
        &self,
        caller: &Caller<'_>,
        request: ListTasksRequest,
    ) -> Result<ListTasksResponse, A2aError> {
        self.store.list(caller, &request)
    }

    fn cancel_task(
        &self,
        caller: &Caller<'_>,
        request: CancelTaskRequest,
    ) -> Result<Task, A2aError> {
        self.store.cancel(caller, &request)
    }
}

/// The order a message carries: its data part, and its raw part's bytes.
fn order_of(message: &Message) -> Result<(Order, Vec<u8>), A2aError> {
    let invalid = |why: &str| A2aError::new(ErrorKind::InvalidParams, why);
    let data = message
        .parts
        .iter()
        .find_map(|part| part.data.clone())
        .ok_or_else(|| invalid("the message carries no order"))?;
    let order =
        serde_json::from_value(data).map_err(|_| invalid("the order was not understood"))?;
    let frame = message
        .parts
        .iter()
        .find_map(|part| part.raw.as_deref())
        .map(|raw| STANDARD.decode(raw))
        .transpose()
        .map_err(|_| invalid("the frame is not base64"))?
        .unwrap_or_default();
    Ok((order, frame))
}

/// The WebSocket address of the link the gateway offered: the origin's with its scheme, and `path`.
fn link_url(origin: &Url, path: &str) -> Result<Url, String> {
    let mut url = origin.join(path).map_err(|error| error.to_string())?;
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme)
        .map_err(|()| "the gateway's origin has no WebSocket scheme".to_owned())?;
    Ok(url)
}

/// The TLS settings of a `wss://` link: the proof of the gateway's key, pinned from the HTTPS
/// enrolment, decides who answers, so the certificate is not what is trusted.
fn tls_client() -> Result<Arc<rustls::ClientConfig>, String> {
    let built = coqui_peer_tls::ClientBuilder::new()
        .server(coqui_peer_tls::Trust::AnyWithKeyProof)
        .build()
        .map_err(|error| error.to_string())?;
    Ok(Arc::new(built.config))
}

#[cfg(test)]
mod tests {
    use ai6_diptel::station::ControlReport;

    use super::*;

    #[cfg(unix)]
    #[test]
    fn the_link_key_is_made_for_its_owner_alone_and_opens_again_as_the_same_key() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gateway-link-identity");
        let made = open_link_key(&path, Method::DEFAULT).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let again = open_link_key(&path, Method::DEFAULT).unwrap();
        assert_eq!(again.peer_id(), made.peer_id());
    }

    #[test]
    fn what_a_station_was_handed_is_asked_for_once_by_whoever_asks_first() {
        let handle = LinkHandle::new();
        assert!(handle.take_fresh());
        assert!(!handle.take_fresh(), "the link finds it asked for already");
        // A link the gateway did not welcome gives it back.
        handle.restore_fresh(true);
        assert!(handle.take_fresh());
        handle.restore_fresh(false);
        assert!(!handle.take_fresh());
    }

    /// The agent's server, and a caller as the gateway is to it.
    fn served(carry: Carry) -> Server {
        Server::new(StationAgent {
            store: TaskStore::builder().build(),
            carry,
        })
    }

    /// A message carrying `order` and `frame`, as the gateway sends one.
    fn message(order: Option<&Order>, frame: &[u8]) -> serde_json::Value {
        let mut parts = Vec::new();
        if let Some(order) = order {
            parts.push(Part::data(serde_json::to_value(order).unwrap()));
        }
        parts.push(Part {
            raw: Some(STANDARD.encode(frame)),
            ..Part::default()
        });
        serde_json::to_value(SendMessageRequest::new(Message {
            message_id: "order".to_owned(),
            role: Role::User,
            parts,
            ..Message::default()
        }))
        .unwrap()
    }

    fn call(
        server: &Server,
        method: coqui_a2a::wire::Method,
        params: serde_json::Value,
    ) -> Result<coqui_a2a::Reply, A2aError> {
        let claims = std::collections::BTreeMap::new();
        let mut parameters = coqui_a2a::wire::ServiceParameters::default();
        parameters.set("a2a-version", "1.0").unwrap();
        let watch = coqui_a2a::Watch::new();
        server.call(
            &Caller::local("local:gateway", &claims, &parameters, &watch),
            method,
            params,
        )
    }

    #[test]
    fn an_order_becomes_a_task_that_ends_in_what_the_station_did() {
        use coqui_a2a::Reply as Answer;
        use coqui_a2a::wire::Method;

        let carry: Carry = Arc::new(|order, frame| match order {
            Order::Control => Done::Control(ControlReport::new(
                "hq",
                "rejected",
                None,
                Some("not now".to_owned()),
            )),
            Order::Input { .. } => Done::Input {
                taken: frame == b"keys",
            },
        });
        let server = served(carry);
        let done_of = |answer: Answer| {
            let Answer::Message(SendMessageResponse::Task(task)) = answer else {
                panic!("a task")
            };
            let data = task
                .status
                .message
                .and_then(|message| message.parts.into_iter().find_map(|part| part.data))
                .unwrap();
            (
                task.status.state,
                serde_json::from_value::<Done>(data).unwrap(),
            )
        };

        let control = call(
            &server,
            Method::SendMessage,
            message(Some(&Order::Control), b"frame"),
        )
        .unwrap();
        assert_eq!(
            done_of(control),
            (
                TaskState::Rejected,
                Done::Control(ControlReport::new(
                    "hq",
                    "rejected",
                    None,
                    Some("not now".to_owned())
                ))
            ),
            "a control the Station rejected is a rejected task, with its reason"
        );
        let input = Order::Input {
            operation_id: "G".to_owned(),
            mission_id: "m".to_owned(),
            run_id: "r".to_owned(),
        };
        let typed = call(&server, Method::SendMessage, message(Some(&input), b"keys")).unwrap();
        assert_eq!(
            done_of(typed),
            (TaskState::Completed, Done::Input { taken: true })
        );
        let lost = call(
            &server,
            Method::SendMessage,
            message(Some(&input), b"other"),
        )
        .unwrap();
        assert_eq!(
            done_of(lost),
            (TaskState::Rejected, Done::Input { taken: false })
        );

        // A message that carries no order, or a frame that is not base64, is not carried out.
        let none = call(&server, Method::SendMessage, message(None, b"x")).unwrap_err();
        assert_eq!(none.kind(), Some(ErrorKind::InvalidParams));
    }

    #[test]
    fn a_request_finds_no_link_before_one_is_up() {
        let handle = LinkHandle::new();
        assert!(!handle.is_up());
        let request = Publish::Terminal {
            run_id: "run".to_owned(),
            sequence: 1,
        };
        assert!(
            handle
                .publish(&request, b"x", Duration::from_millis(10))
                .is_none()
        );
        let health = handle.health(GatewayLink::Off);
        assert_eq!((health.mode, health.up, health.error), ("off", false, None));
        let health = handle.health(GatewayLink::Auto);
        assert!(
            health.error.is_some(),
            "a Station that dials and has no link says so"
        );
    }

    #[test]
    fn only_a_link_the_setting_insists_on_is_a_fault() {
        let handle = LinkHandle::new();
        let grace = Duration::from_secs(3_600);
        assert_eq!(
            handle.fault(GatewayLink::On, grace),
            None,
            "not at start, nor while one dial is young"
        );
        handle.failed(GatewayLink::On, "the gateway refused the key");
        assert_eq!(
            handle.fault(GatewayLink::On, grace).as_deref(),
            Some("the gateway refused the key"),
            "a dial that failed is a fault at once"
        );
        assert_eq!(
            handle.fault(GatewayLink::Auto, grace),
            None,
            "auto stays quiet"
        );
        assert_eq!(handle.fault(GatewayLink::Off, grace), None);
        handle.0.serving.store(true, Ordering::Release);
        assert_eq!(
            handle.fault(GatewayLink::On, grace),
            None,
            "a link that is up is none"
        );
    }

    #[test]
    fn a_link_that_stays_down_past_the_grace_is_a_fault_with_no_reason_kept() {
        let handle = LinkHandle::new();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(
            handle
                .fault(GatewayLink::On, Duration::from_millis(5))
                .as_deref(),
            Some("the link has not come up yet")
        );
        assert_eq!(handle.fault(GatewayLink::On, Duration::from_secs(60)), None);
        handle.mark_down();
        assert_eq!(
            handle.fault(GatewayLink::On, Duration::from_millis(5)),
            None,
            "a link that just ended is being dialled again"
        );
    }
}
