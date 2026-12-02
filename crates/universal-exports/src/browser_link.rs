//! A browser's Noise link. The authenticated HTTP request records the peer ID on the sign-in;
//! the encrypted link then names that sign-in and proves possession of the paired key.

use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use cabuya::auth::{self, Identity, Method, Proof, Sealed, Trust};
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
    open: Arc<AtomicUsize>,
    webtransport: bool,
}

impl Gateway {
    /// Enables the browser link routes with a persistent Noise identity.
    ///
    /// # Errors
    ///
    /// The key cannot be read or created, or it is of another method.
    pub fn with_browser_links(
        mut self,
        path: &Path,
        webtransport: bool,
    ) -> Result<Self, cabuya::Error> {
        let identity = Identity::open_or_create(path, Method::Noise)?;
        let proof = Proof::builder(identity)
            .initiators(Trust::asked(|_, _, _| true))
            .build()?;
        self.browser_links = Some(Arc::new(BrowserLinks {
            proof,
            open: Arc::default(),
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
                limits.handshake = gateway.config.unex().attach.hello_timeout.0;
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
                    let Some(place) = links.admit(&gateway) else {
                        continue;
                    };
                    let (gateway, links, runtime, stopping) = (
                        gateway.clone(),
                        Arc::clone(&links),
                        runtime.clone(),
                        Arc::clone(&stopping),
                    );
                    spawn_link(move || {
                        let _place = place;
                        if let Ok(channel) = pending.handshake() {
                            run(&channel, gateway, &links, &runtime, &stopping);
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
    fn admit(&self, gateway: &Gateway) -> Option<Place> {
        let count = gateway.config.unex().gateway.browser_links.or_max();
        let mut open = self.open.load(Ordering::Relaxed);
        while open < count {
            match self.open.compare_exchange_weak(
                open,
                open + 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(Place(Arc::clone(&self.open))),
                Err(current) => open = current,
            }
        }
        None
    }
}

struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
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
    person_by_id(&gateway, record.person_id().to_owned()).await?;
    let sign_in = root_id(&record).to_owned();
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let limit = gateway
        .config
        .unex()
        .gateway
        .browser_keys_per_sign_in
        .or_max();
    let id = sign_in.clone();
    let paired =
        tokio::task::spawn_blocking(move || registry.pair_browser_key(&id, &pair.peer, limit))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(|error| match error.kind() {
                io::ErrorKind::InvalidInput => ApiError::bad_request(),
                io::ErrorKind::StorageFull => ApiError::refused(
                    StatusCode::TOO_MANY_REQUESTS,
                    "sign-in has too many browser keys".into(),
                ),
                _ => ApiError::internal(),
            })?;
    if !paired {
        return Err(ApiError::unauthorized());
    }
    Ok(Json(Paired {
        sign_in,
        peer: links.proof.peer_id().to_string(),
        webtransport: links.webtransport,
        max_message: message_bytes(&gateway.config.unex().gateway),
    }))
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

fn record_bytes() -> usize {
    Method::Noise
        .record_length(mux_record_bytes())
        .max(auth::MAX_PROOF_MESSAGE)
}

fn message_bytes(limits: &ai6::UnexGatewayLimits) -> usize {
    // Credit in the shared stream protocol is expressed in u32 bytes.
    limits.browser_message_bytes.or_max().min(u32::MAX as usize)
}

fn mux_record_bytes() -> usize {
    let limits = cabuya::mux::Limits::default();
    // One encoded mux record (including Open metadata), or one proof record.
    limits.max_frame + limits.max_metadata
}

pub(crate) async fn socket(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    require_origin(&gateway, &headers)?;
    let links = gateway
        .browser_links
        .clone()
        .ok_or_else(ApiError::unavailable)?;
    let place = links.admit(&gateway).ok_or_else(ApiError::unavailable)?;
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
            if !channel.first_message(limits.attach.hello_timeout.0).await {
                channel.close();
                return;
            }
            let runtime = Handle::current();
            spawn_link(move || {
                let _place = place;
                run(&channel, gateway, &links, &runtime, &AtomicBool::new(false));
                channel.close();
            });
        }))
}

fn spawn_link(body: impl FnOnce() + Send + 'static) {
    if std::thread::Builder::new()
        .name("browser-link".into())
        .spawn(body)
        .is_err()
    {
        eprintln!("universal-exports: a browser link could not start its thread");
    }
}

fn run<C: Channel>(
    channel: &C,
    gateway: Gateway,
    links: &BrowserLinks,
    runtime: &Handle,
    stop: &AtomicBool,
) {
    let Some(registry) = gateway.registry.clone() else {
        return;
    };
    let limits = gateway.config.unex();
    let wait = limits.attach.hello_timeout.0;
    let Ok(proven) = auth::prove(&links.proof, channel, wait, mux_record_bytes()) else {
        return;
    };
    let peer = proven.peer.to_string();
    let sealed = Sealed::new(channel, proven.session);
    let Ok(Some(sign_in)) = sealed.receive(Some(wait)) else {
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
    let recheck = limits.attach.recheck_every.0;
    let sealed = sealed
        .with_check(|| {
            !stop.load(Ordering::Relaxed) && binding.active().is_ok_and(|record| record.is_some())
        })
        .with_check_every(recheck);
    if runtime.block_on(binding.person(&gateway)).is_err() || sealed.send(b"ok").is_err() {
        return;
    }
    let mut options = Options::default();
    let streams = limits.gateway.browser_streams.or_max();
    options.limits.max_streams = streams;
    options.limits.max_per_protocol = streams;
    options.limits.max_message = message_bytes(&limits.gateway);
    options.recheck = recheck;
    let (terminal_gateway, terminal_binding, terminal_runtime) =
        (gateway.clone(), Arc::clone(&binding), runtime.clone());
    let (chat_binding, chat_runtime) = (Arc::clone(&binding), runtime.clone());
    let services = Services::default()
        .with(
            DIPTEL,
            Box::new(move |stream, open| {
                if open.metadata == b"attach" {
                    let max = terminal_gateway.config.unex().attach.socket_bytes.or_max();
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
                with_stream(
                    stream,
                    terminal_gateway.config.limits.max_frame_bytes,
                    false,
                    |socket| {
                        terminal_runtime.block_on(serve_socket(
                            socket,
                            terminal_gateway.clone(),
                            attachment,
                            run,
                        ))
                    },
                );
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
