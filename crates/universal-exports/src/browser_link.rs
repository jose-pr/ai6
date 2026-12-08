//! A browser's Noise link. The authenticated HTTP request records the peer ID on the sign-in;
//! the encrypted link then names that sign-in and proves possession of the paired key.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use cabuya::auth::{self, Method, Proof, Sealed, Trust};
use cabuya::link::{self, Host, Options, Services};
use cabuya::mux::{CloseReason, LinkStream, Side};
use cabuya::peers::{NoEvents, PeerRecord, PeerStore};
use coqui_transport_web::{Channel, Failure, Limits};
use futures_util::{Sink, Stream, sink, stream};
use tokio::runtime::Handle;

use super::*;
use crate::moneypenny::links::socket::SocketChannel;

#[cfg(test)]
#[path = "browser_link_tests.rs"]
mod tests;

const DIPTEL: &str = "diptel/1";
const MONEYPENNY: &str = "moneypenny/1";
const SIGN_IN_BYTES: usize = 36; // Canonical UUID, sent as the first sealed message.

pub(crate) struct BrowserLinks {
    proof: Proof,
    admission: Arc<Mutex<Admission>>,
    webtransport: bool,
}

impl Gateway {
    /// Enables the browser link routes with a persistent Noise identity.
    ///
    /// # Errors
    ///
    /// The key cannot be read or created, or it is of another method.
    pub fn browser_links(mut self, path: &Path, webtransport: bool) -> Result<Self, cabuya::Error> {
        let identity = crate::link_key::open_link_key(path, Method::Noise)?;
        let proof = Proof::builder(identity)
            .initiators(Trust::asked(|_, _, _| true))
            .build()?;
        self.browser_links = Some(Arc::new(BrowserLinks {
            proof,
            admission: Arc::default(),
            webtransport,
        }));
        Ok(self)
    }

    /// Starts the opt-in UDP listener. Drop the returned guard to stop accepting links.
    ///
    /// # Errors
    ///
    /// WebTransport is off, TLS or the UDP listener could not start, or no Tokio runtime is active.
    pub fn start_browser_webtransport(
        &self,
        address: SocketAddr,
        tls: Arc<rustls::ServerConfig>,
    ) -> io::Result<BrowserWebTransport> {
        let links = self
            .browser_links
            .as_ref()
            .filter(|links| links.webtransport)
            .ok_or_else(|| io::Error::other("browser WebTransport is off"))?;
        let runtime = Handle::try_current().map_err(io::Error::other)?;
        let gateway = self.clone();
        let links = Arc::clone(links);
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let (ready, waiting) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("browser-webtransport".into())
            .spawn(move || {
                let mut limits = Limits::default();
                limits.max_message = record_bytes();
                limits.handshake = gateway.config.unex().gateway.browser_proof_wait.0;
                let listener = coqui_transport_web::webtransport::Listener::builder(address, tls)
                    .origins(vec![gateway.public_origin().to_owned()])
                    .limits(limits)
                    .build();
                let listener = match listener {
                    Ok(listener) => listener,
                    Err(error) => {
                        let _ = ready.send(Err(io::Error::other(error)));
                        return;
                    }
                };
                let _ = ready.send(Ok(listener.local_addr()));
                while !stopping.load(Ordering::Relaxed) {
                    let pending = match listener.next(Some(Duration::from_millis(250))) {
                        Ok(pending) => pending,
                        Err(Failure::Timeout) => continue,
                        Err(_) => break,
                    };
                    let Some(place) = links.admit(&gateway, pending.peer_addr().ip()) else {
                        continue;
                    };
                    let (gateway, links, runtime, stopping) = (
                        gateway.clone(),
                        Arc::clone(&links),
                        runtime.clone(),
                        Arc::clone(&stopping),
                    );
                    spawn_link(move || {
                        if let Ok(channel) = pending.handshake() {
                            run(&channel, gateway, &links, &runtime, &stopping, place);
                            channel.close();
                        }
                    });
                }
            })?;
        let address = waiting.recv().map_err(io::Error::other)??;
        Ok(BrowserWebTransport {
            address,
            stop,
            thread: Some(thread),
        })
    }
}

/// The browser WebTransport listener, while its gateway serves.
#[derive(Debug)]
pub struct BrowserWebTransport {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl BrowserWebTransport {
    /// The UDP address the listener bound.
    pub fn local_addr(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for BrowserWebTransport {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl BrowserLinks {
    /// The gateway's link key's proof, which Station links use too.
    pub(crate) fn proof(&self) -> &Proof {
        &self.proof
    }

    /// A place among the links that have proved nothing yet, or `None` when the gateway holds
    /// as many as `browser_unproven_links` allows, or `address` holds as many as
    /// `browser_unproven_per_address` does. The link has `browser_proof_wait` from now to
    /// prove itself.
    fn admit(&self, gateway: &Gateway, address: IpAddr) -> Option<Unproven> {
        let limits = &gateway.config.unex().gateway;
        let address = crate::login_limit::network(address);
        let mut held = held(&self.admission);
        let at_address = held.addresses.get(&address).copied().unwrap_or(0);
        if !limits.browser_unproven_links.allows(held.unproven + 1)
            || !limits.browser_unproven_per_address.allows(at_address + 1)
        {
            return None;
        }
        // A wait the clock cannot add to now admits nobody, and takes no place.
        let deadline = Instant::now().checked_add(limits.browser_proof_wait.0)?;
        held.unproven += 1;
        *held.addresses.entry(address).or_default() += 1;
        Some(Unproven {
            admission: Arc::clone(&self.admission),
            address,
            deadline,
        })
    }

    /// The place of a link that has proved a paired key and named its sign-in, or `None` when
    /// `browser_links` or `browser_links_per_sign_in` is used up. Proven links never share a
    /// budget with unproven ones.
    fn prove(&self, gateway: &Gateway, sign_in: &str) -> Option<Proven> {
        let limits = &gateway.config.unex().gateway;
        let mut held = held(&self.admission);
        let of_sign_in = held.sign_ins.get(sign_in).copied().unwrap_or(0);
        if !limits.browser_links.allows(held.proven + 1)
            || !limits.browser_links_per_sign_in.allows(of_sign_in + 1)
        {
            return None;
        }
        held.proven += 1;
        *held.sign_ins.entry(sign_in.to_owned()).or_default() += 1;
        Some(Proven {
            admission: Arc::clone(&self.admission),
            sign_in: sign_in.to_owned(),
        })
    }
}

/// What the gateway holds open for browser links. One lock, so a check and its count agree.
#[derive(Default)]
struct Admission {
    proven: usize,
    unproven: usize,
    addresses: HashMap<IpAddr, usize>,
    sign_ins: HashMap<String, usize>,
}

fn held(admission: &Mutex<Admission>) -> MutexGuard<'_, Admission> {
    admission.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The place of a link that has not yet proved a paired key, with the one deadline that
/// covers everything it must do before it does.
struct Unproven {
    admission: Arc<Mutex<Admission>>,
    address: IpAddr,
    deadline: Instant,
}

impl Unproven {
    fn left(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }
}

impl Drop for Unproven {
    fn drop(&mut self) {
        let mut held = held(&self.admission);
        held.unproven = held.unproven.saturating_sub(1);
        if let Some(count) = held.addresses.get_mut(&self.address) {
            *count -= 1;
            if *count == 0 {
                held.addresses.remove(&self.address);
            }
        }
    }
}

/// The place of a link that proved its key, held while it serves.
struct Proven {
    admission: Arc<Mutex<Admission>>,
    sign_in: String,
}

impl Drop for Proven {
    fn drop(&mut self) {
        let mut held = held(&self.admission);
        held.proven = held.proven.saturating_sub(1);
        if let Some(count) = held.sign_ins.get_mut(&self.sign_in) {
            *count -= 1;
            if *count == 0 {
                held.sign_ins.remove(&self.sign_in);
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pair {
    peer: String,
}

#[derive(Serialize)]
pub(crate) struct Paired {
    sign_in: String,
    peer: String,
    webtransport: bool,
    max_message: usize,
}

async fn token_record(gateway: &Gateway, token: &str) -> Result<ai6::AccessTokenRecord, ApiError> {
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let digest = access_token_digest(token);
    tokio::task::spawn_blocking(move || registry.find_access_token(&digest))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?
        .ok_or_else(ApiError::unauthorized)
}

pub(crate) async fn pair(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Json(pair): Json<Pair>,
) -> Result<Json<Paired>, ApiError> {
    require_origin(&gateway, &headers)?;
    let links = gateway
        .browser_links
        .as_ref()
        .ok_or_else(ApiError::unavailable)?;
    let token = bearer(&headers)?;
    let record = token_record(&gateway, token).await?;
    let person = person_by_id(&gateway, record.person_id().to_owned()).await?;
    let sign_in = root_id(&record).to_owned();
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    require_session_cookie(&registry, &headers, &sign_in).await?;
    let limit = gateway
        .config
        .unex()
        .gateway
        .browser_keys_per_sign_in
        .or_max();
    let (id, peer) = (sign_in.clone(), pair.peer.clone());
    let write = registry.clone();
    let paired = tokio::task::spawn_blocking(move || write.pair_browser_key(&id, &peer, limit))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|error| match error.kind() {
            io::ErrorKind::InvalidInput => ApiError::bad_request(),
            _ => ApiError::internal(),
        })?
        .ok_or_else(ApiError::unauthorized)?;
    let actor = crate::actor_of(&person);
    let mut events = Vec::new();
    for gone in &paired.evicted {
        events.push(("browser_link.evict", gone.clone()));
    }
    if paired.added {
        events.push(("browser_link.pair", pair.peer.clone()));
    }
    for (action, target) in events {
        let audit = ai6::AuditRecord {
            id: Uuid::new_v4().to_string(),
            actor: actor.clone(),
            action: action.to_owned(),
            operation: String::new(),
            resource: Some(format!("sign-in:{sign_in}")),
            target,
            at: unix_timestamp()?,
        };
        let registry = registry.clone();
        tokio::task::spawn_blocking(move || registry.record_audit(&audit))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(|_| ApiError::internal())?;
    }
    Ok(Json(Paired {
        sign_in,
        peer: links.proof.peer_id().to_string(),
        webtransport: links.webtransport,
        max_message: message_bytes(&gateway),
    }))
}

/// A sign-in that holds a session cookie pairs a key only with that cookie in hand, so a
/// bearer taken from the page cannot pair the thief's key. The cookie is HttpOnly and scoped
/// to `/v1/auth`, which is why pairing lives there.
async fn require_session_cookie(
    registry: &Arc<dyn RegistryBackend>,
    headers: &HeaderMap,
    sign_in: &str,
) -> Result<(), ApiError> {
    let (root, id) = (registry.clone(), sign_in.to_owned());
    let root = tokio::task::spawn_blocking(move || root.login_by_id(&id))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?
        .ok_or_else(ApiError::unauthorized)?;
    if !root.is_session_cookie() {
        return Ok(());
    }
    let value = session_cookie(headers).ok_or_else(ApiError::unauthorized)?;
    let digest = session_cookie_digest(value);
    let found = registry.clone();
    let cookie = tokio::task::spawn_blocking(move || found.find_session_cookie(&digest))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    match cookie {
        Some(cookie) if cookie.token_id() == sign_in => Ok(()),
        _ => Err(ApiError::unauthorized()),
    }
}

fn root_id(record: &ai6::AccessTokenRecord) -> &str {
    record.sign_in().unwrap_or_else(|| record.token_id())
}

/// A proven peer and its selected sign-in. The same key can be paired independently by
/// different people; the sign-in selector never authenticates without that key.
pub(crate) struct Binding {
    registry: Arc<dyn RegistryBackend>,
    sign_in: String,
    peer: String,
}

impl Binding {
    fn active(&self) -> io::Result<Option<ai6::AccessTokenRecord>> {
        Ok(self
            .registry
            .login_by_id(&self.sign_in)?
            .filter(|record| record.has_browser_key(&self.peer)))
    }

    async fn person(&self, gateway: &Gateway) -> Result<Person, ApiError> {
        let (registry, id, peer) = (
            self.registry.clone(),
            self.sign_in.clone(),
            self.peer.clone(),
        );
        let record = tokio::task::spawn_blocking(move || {
            Binding {
                registry,
                sign_in: id,
                peer,
            }
            .active()
        })
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?
        .ok_or_else(ApiError::unauthorized)?;
        person_by_id(gateway, record.person_id().into()).await
    }

    pub(crate) async fn resolve(&self, gateway: &Gateway, token: &str) -> Result<Person, ApiError> {
        let record = token_record(gateway, token).await?;
        if root_id(&record) != self.sign_in {
            return Err(ApiError::unauthorized());
        }
        self.person(gateway).await
    }
}

impl PeerStore for Binding {
    fn get(&self, peer: &str) -> Result<Option<PeerRecord>, cabuya::Error> {
        let record = self
            .active()
            .map_err(|error| cabuya::Error::Identity(error.to_string()))?;
        Ok((self.peer == peer && record.is_some())
            .then(|| PeerRecord::new(peer).granting(DIPTEL).granting(MONEYPENNY)))
    }

    fn put(&self, _: &PeerRecord) -> Result<(), cabuya::Error> {
        Err(cabuya::Error::Identity(
            "pair browser keys through HTTP".into(),
        ))
    }

    fn remove(&self, _: &str) -> Result<(), cabuya::Error> {
        Err(cabuya::Error::Identity(
            "revoke the browser's sign-in".into(),
        ))
    }
}

pub(crate) fn record_bytes() -> usize {
    Method::Noise
        .record_length(mux_record_bytes())
        .max(auth::MAX_PROOF_MESSAGE)
}

/// The most one Attach message may carry on a link.
fn attach_bytes(gateway: &Gateway) -> usize {
    gateway.config.unex().attach.socket_bytes.or_max()
}

/// The most one Run message may carry on a link.
fn run_bytes(gateway: &Gateway) -> usize {
    gateway.config.limits.max_frame_bytes
}

/// The link's message size: the largest any protocol on it needs, which the mux holds for
/// every stream. Each protocol's own, smaller, limit is enforced when its stream opens.
pub(crate) fn message_bytes(gateway: &Gateway) -> usize {
    // Credit in the shared stream protocol is expressed in u32 bytes.
    [
        attach_bytes(gateway),
        run_bytes(gateway),
        moneypenny::socket_limit(gateway),
    ]
    .into_iter()
    .max()
    .unwrap_or_default()
    .min(u32::MAX as usize)
}

pub(crate) fn mux_record_bytes() -> usize {
    let limits = cabuya::mux::Limits::default();
    // One encoded mux record (including Open metadata), or one proof record.
    limits.max_frame + limits.max_metadata
}

pub(crate) async fn socket(
    State(gateway): State<Gateway>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    require_origin(&gateway, &headers)?;
    let links = gateway
        .browser_links
        .clone()
        .ok_or_else(ApiError::unavailable)?;
    let address = connection.map(|Extension(ConnectInfo(address))| address);
    let source = gateway.resume_guard().source(&headers, address);
    let place = links
        .admit(&gateway, source)
        .ok_or_else(ApiError::unavailable)?;
    let bound = record_bytes();
    let buffer = gateway.config.unex().gateway.socket_buffer_bytes.or_max();
    Ok(upgrade
        .max_message_size(bound)
        .max_frame_size(bound)
        .max_write_buffer_size(bound.saturating_mul(2).max(buffer))
        .on_upgrade(move |socket| async move {
            let limits = gateway.config.unex();
            let channel = SocketChannel::new(
                socket,
                bound.max(limits.gateway.socket_buffer_bytes.or_max()),
            );
            if !channel.first_message(place.left()).await {
                channel.close();
                return;
            }
            let runtime = Handle::current();
            spawn_link(move || {
                run(
                    &channel,
                    gateway,
                    &links,
                    &runtime,
                    &AtomicBool::new(false),
                    place,
                );
                channel.close();
            });
        }))
}

pub(crate) fn spawn_link(body: impl FnOnce() + Send + 'static) {
    if std::thread::Builder::new()
        .name("browser-link".into())
        .spawn(body)
        .is_err()
    {
        tracing::error!("a browser link could not start its thread");
    }
}

fn run<C: Channel>(
    channel: &C,
    gateway: Gateway,
    links: &BrowserLinks,
    runtime: &Handle,
    stop: &AtomicBool,
    unproven: Unproven,
) {
    let Some(registry) = gateway.registry.clone() else {
        return;
    };
    let limits = gateway.config.unex();
    // One deadline covers the proof, the sign-in selector and the check of the paired key.
    let Ok(proven) = auth::prove(&links.proof, channel, unproven.left(), mux_record_bytes()) else {
        return;
    };
    let peer = proven.peer.to_string();
    let sealed = Sealed::new(channel, proven.session);
    let Ok(Some(sign_in)) = sealed.receive(Some(unproven.left())) else {
        return;
    };
    if sign_in.len() != SIGN_IN_BYTES {
        return;
    }
    let Ok(sign_in) = String::from_utf8(sign_in) else {
        return;
    };
    let binding = Arc::new(Binding {
        registry,
        sign_in,
        peer,
    });
    let paired = runtime
        .block_on(async { tokio::time::timeout(unproven.left(), binding.person(&gateway)).await });
    if !matches!(paired, Ok(Ok(_))) {
        return;
    }
    let Some(_place) = links.prove(&gateway, &binding.sign_in) else {
        return;
    };
    drop(unproven);
    let recheck = limits.attach.recheck_every.0;
    let sealed = sealed
        .with_check(|| {
            !stop.load(Ordering::Relaxed) && binding.active().is_ok_and(|record| record.is_some())
        })
        .with_check_every(recheck);
    if sealed.send(b"ok").is_err() {
        return;
    }
    let mut options = Options::default();
    let streams = limits.gateway.browser_streams.or_max();
    options.limits.max_streams = streams;
    options.limits.max_per_protocol = streams;
    options.limits.max_message = message_bytes(&gateway);
    options.recheck = recheck;
    let (terminal_gateway, terminal_binding, terminal_runtime) =
        (gateway.clone(), Arc::clone(&binding), runtime.clone());
    let (chat_binding, chat_runtime) = (Arc::clone(&binding), runtime.clone());
    let services = Services::default()
        .with(
            DIPTEL,
            Box::new(move |stream, open| {
                if open.metadata == b"attach" {
                    let max = attach_bytes(&terminal_gateway);
                    with_stream(stream, max, true, |socket| {
                        terminal_runtime.block_on(crate::run_attach::attached(
                            socket,
                            terminal_gateway.clone(),
                            Some(&terminal_binding),
                        ))
                    });
                    return;
                }
                let Ok(request) = serde_json::from_slice(&open.metadata) else {
                    stream.close_with(CloseReason::Refused, "invalid Run attachment");
                    return;
                };
                let result = terminal_runtime.block_on(open_run(
                    &terminal_gateway,
                    &terminal_binding,
                    request,
                ));
                let Ok(attachment) = result else {
                    stream.close_with(CloseReason::Refused, "Run attachment refused");
                    return;
                };
                let run = attachment.run_id.clone();
                with_stream(stream, run_bytes(&terminal_gateway), false, |socket| {
                    terminal_runtime.block_on(serve_socket(
                        socket,
                        terminal_gateway.clone(),
                        attachment,
                        run,
                    ))
                });
            }),
        )
        .with(
            MONEYPENNY,
            Box::new(move |stream, _| {
                if gateway.assistant().is_none() {
                    stream.close_with(CloseReason::Refused, "Moneypenny is unavailable");
                    return;
                }
                with_stream(stream, moneypenny::socket_limit(&gateway), true, |socket| {
                    chat_runtime.block_on(moneypenny::converse(
                        socket,
                        gateway.clone(),
                        Some(&chat_binding),
                    ))
                });
            }),
        );
    let host = Host {
        store: binding.as_ref(),
        services: &services,
        events: &NoEvents,
    };
    link::serve(&sealed, Side::Answered, options, None, &binding.peer, &host);
    sealed.close();
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunRequest {
    run_id: String,
    after: u64,
    write: bool,
}

async fn open_run(
    gateway: &Gateway,
    binding: &Binding,
    request: RunRequest,
) -> Result<Attachment, ApiError> {
    let person = binding.person(gateway).await?;
    let run_id = RunId::new(request.run_id).map_err(|_| ApiError::bad_request())?;
    let (operation_id, mission_id) = gateway
        .inner
        .lock()
        .await
        .runs
        .get(&run_id)
        .map(|run| (run.operation_id.clone(), run.mission_id.clone()))
        .ok_or_else(ApiError::not_found)?;
    let grant = AttachGrant {
        operation_id,
        mission_id,
        run_id,
        mode: if request.write {
            AttachMode::Write
        } else {
            AttachMode::Read
        },
    };
    if request.write {
        let read = AttachGrant {
            mode: AttachMode::Read,
            ..grant.clone()
        };
        authorize_attachment(gateway, person.clone(), &read).await?;
    }
    authorize_attachment(gateway, person, &grant).await?;
    let timed = TimedGrant {
        grant,
        expires: Instant::now() + gateway.config.attach_token_ttl(),
    };
    let mut inner = gateway.inner.lock().await;
    prune_expired(&mut inner);
    Ok(gateway.activate_attachment(&mut inner, timed, request.after)?)
}

pub(crate) type AppSender = Pin<Box<dyn Sink<Message, Error = ()> + Send>>;

/// The existing application protocols share their handler between both carriers.
pub(crate) struct AppSocket {
    pub(crate) sender: AppSender,
    pub(crate) receiver: Pin<Box<dyn Stream<Item = Result<Message, ()>> + Send>>,
}

impl AppSocket {
    pub(crate) fn websocket(socket: WebSocket) -> Self {
        let (sender, receiver) = socket.split();
        Self {
            sender: Box::pin(sender.sink_map_err(|_| ())),
            receiver: Box::pin(receiver.map(|message| message.map_err(|_| ()))),
        }
    }
}

fn with_stream(stream: &dyn LinkStream, max: usize, text: bool, body: impl FnOnce(AppSocket)) {
    std::thread::scope(|scope| {
        // One message prefetched. A slow application leaves the rest in the mux's credit window.
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        scope.spawn(move || {
            while let Ok(Some(bytes)) = stream.receive(None) {
                let message = if bytes.len() > max {
                    // The link carries the largest message any protocol needs; this one's own
                    // limit is what its stream may send.
                    stream.close_with(CloseReason::Broken, "message exceeds the protocol's limit");
                    Err(())
                } else if text {
                    String::from_utf8(bytes)
                        .map(|value| Message::Text(value.into()))
                        .map_err(|_| ())
                } else {
                    Ok(Message::Binary(bytes.into()))
                };
                let invalid = message.is_err();
                if tx.blocking_send(message).is_err() || invalid {
                    break;
                }
            }
        });
        // Cabuya and the transport may block, including on WebTransport's private runtime.
        // Wait for each write on the application side without entering the transport there.
        type Write = (Message, tokio::sync::oneshot::Sender<Result<(), ()>>);
        let (writes, mut writer) = tokio::sync::mpsc::channel::<Write>(1);
        scope.spawn(move || {
            while let Some((message, done)) = writer.blocking_recv() {
                let result = match message {
                    Message::Binary(bytes) => stream.send(&bytes).map_err(|_| ()),
                    Message::Text(text) => stream.send(text.as_bytes()).map_err(|_| ()),
                    Message::Close(_) => {
                        stream.close();
                        Ok(())
                    }
                    Message::Ping(_) | Message::Pong(_) => Err(()),
                };
                let _ = done.send(result);
                if result.is_err() {
                    break;
                }
            }
        });
        let sender = sink::unfold(writes, |writes, message| async move {
            let (done, wrote) = tokio::sync::oneshot::channel();
            writes.send((message, done)).await.map_err(|_| ())?;
            wrote.await.map_err(|_| ())??;
            Ok(writes)
        });
        let receiver = stream::unfold(rx, |mut rx| async {
            rx.recv().await.map(|message| (message, rx))
        });
        body(AppSocket {
            sender: Box::pin(sender),
            receiver: Box::pin(receiver),
        });
        stream.close();
    });
}
