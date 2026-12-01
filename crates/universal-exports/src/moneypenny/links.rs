//! A person's own agent, linked to the gateway.
//!
//! A person asks for a one-time code in the app and gives it to a relay that runs their agent. The
//! relay dials `GET /v1/assistant/agent-link`, a WebSocket carrying a cabuya link whose peers prove
//! a key in-band, so the proof holds through a reverse proxy that ends TLS. A key nobody linked may
//! open one `acp/1` stream that carries the code; a good code binds that key to the person as a
//! link record, once. After that the key alone admits the relay, and every connect asks again
//! whether the person still holds `assistant.own_agent`. Nothing reversible is kept: the Registry
//! holds the key's public id, and the code lives in memory as a digest until it is used or lapses.

mod socket;

use std::collections::HashMap;
use std::path::Path as FsPath;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ai6::directorates::registry::backend::*;
use ai6::{
    AgentLinkBind, AgentLinkRecord, AssistantOwnAgentLimits, AuditRecord, AuthorizationRequest,
    Authorizer, Directory, Limit, Lookup,
};
use axum::Json;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Path, State};
use axum::http::header::{CACHE_CONTROL, RETRY_AFTER};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use cabuya::auth::{self, Identity, Method, Proof, Sealed, Trust};
use cabuya::link::{self, Host, Options, Services};
use cabuya::mux::{CloseReason, Heartbeat, LinkState, LinkStream, Side};
use cabuya::peers::{NoEvents, PeerRecord, PeerStore};
use coqui_transport_web::{Channel as _, Failure};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use self::socket::SocketChannel;
use super::{Assistant, assistant_settings, audit, cut, digest, gateway_limits, now};
use crate::{ApiError, Gateway, authorize_resource_action, bearer, resolve_signed_in};

/// The action that lets a person link their own agent, at [`RESOURCE`].
const ACTION: &str = "assistant.own_agent";
/// Where the action is checked and every audit record is filed.
const RESOURCE: &str = "config:assistant";
/// The stream token that carries the agent's JSON-RPC lines.
const ACP: &str = "acp/1";
/// A claim on the record of a key a link is recorded for: the link's ID.
const CLAIM_LINK: &str = "link";
/// A claim on the record of a key nobody has linked, or whose link was revoked.
const CLAIM_PROVISIONAL: &str = "provisional";
/// Messages the link may carry when `frame_bytes` is `none`: the link library's own bound.
const UNBOUNDED_FRAME: usize = 16 * 1024 * 1024;
/// What the WebSocket allows beyond the sealed record the link's bound gives.
const SOCKET_SLACK: usize = 4096;
/// Intervals of silence after which a quiet link is closed.
const IDLE_MISSES: u32 = 3;
/// How often a running link asks again whether its link and person still stand.
const RECHECK: Duration = Duration::from_secs(1);
/// How long a refused code's stream has to tell the relay why before the link is closed.
const REFUSAL_GRACE: Duration = Duration::from_millis(500);
/// How often a running link looks at its own state.
const WATCH: Duration = Duration::from_millis(50);
/// A link is not touched in the Registry more often than this, in seconds.
const TOUCH_WITHIN: f64 = 60.0;

// ---------------------------------------------------------------------------------------
// Codes
// ---------------------------------------------------------------------------------------

/// Why a code was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodeRefusal {
    Unknown,
    Expired,
}

struct Code {
    person_id: String,
    expires: Instant,
}

/// The codes asked for and not yet used, by the SHA-256 of each: the code itself is kept
/// nowhere, and a person has one at a time.
#[derive(Default)]
struct Codes(Mutex<HashMap<String, Code>>);

impl Codes {
    /// A new code for `person_id` that lasts `ttl`, replacing the one they had.
    fn issue(&self, person_id: &str, ttl: Duration) -> Result<String, ApiError> {
        let mut bytes = [0_u8; 24];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| ApiError::internal())?;
        let code = URL_SAFE_NO_PAD.encode(bytes);
        let at = Instant::now();
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        held.retain(|_, held| held.expires > at && held.person_id != person_id);
        held.insert(
            digest(&code),
            Code {
                person_id: person_id.to_owned(),
                expires: at + ttl,
            },
        );
        Ok(code)
    }

    /// The person `code` was made for. The code is spent either way: a second try with it, or one
    /// past its time, is refused.
    fn redeem(&self, code: &str) -> Result<String, CodeRefusal> {
        let taken = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&digest(code));
        match taken {
            None => Err(CodeRefusal::Unknown),
            Some(held) if held.expires <= Instant::now() => Err(CodeRefusal::Expired),
            Some(held) => Ok(held.person_id),
        }
    }
}

// ---------------------------------------------------------------------------------------
// What the gateway keeps of links
// ---------------------------------------------------------------------------------------

/// One connection of a relay, as far as the gateway has learned who it is.
struct Conn {
    started: Instant,
    /// Set to end the connection at once: a revoke, a refusal or a lost permission.
    closing: AtomicBool,
    /// A code was presented on this connection.
    bind_started: AtomicBool,
    /// This connection's key was linked by a code on it.
    bound: AtomicBool,
    /// A code on this connection was refused.
    refused: AtomicBool,
    /// The link it serves, once it is known.
    link: Mutex<Option<AgentLinkRecord>>,
}

impl Conn {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            closing: AtomicBool::new(false),
            bind_started: AtomicBool::new(false),
            bound: AtomicBool::new(false),
            refused: AtomicBool::new(false),
            link: Mutex::new(None),
        }
    }

    fn link(&self) -> Option<AgentLinkRecord> {
        self.link
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn close(&self) {
        self.closing.store(true, Ordering::SeqCst);
    }
}

/// What the gateway keeps for the links to people's own agents: its own key, the codes waiting to
/// be used and the connections that are up.
pub(crate) struct Links {
    identity: Identity,
    proof: Proof,
    codes: Codes,
    live: Mutex<HashMap<String, Vec<Arc<Conn>>>>,
    unlinked: Arc<AtomicUsize>,
}

impl Links {
    /// Opens the gateway's link key at `path`, making it the first time, by Noise.
    pub(crate) fn open(path: &FsPath) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("the own-agent link key's directory: {error}"))?;
        }
        let identity = Identity::open_or_create(path, Method::DEFAULT)
            .map_err(|error| format!("the own-agent link key: {error}"))?;
        // Every key that proves is admitted: who it is, is the link record's to say, and a key
        // with none may only present a code.
        let proof = Proof::builder(identity.clone())
            .initiators(Trust::asked(|_key, _answering, _source| true))
            .build()
            .map_err(|error| format!("the own-agent link key: {error}"))?;
        Ok(Self {
            identity,
            proof,
            codes: Codes::default(),
            live: Mutex::new(HashMap::new()),
            unlinked: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// The gateway's own peer id, `sha256:HEX` of its link key, which a relay may pin.
    fn peer_id(&self) -> String {
        self.identity.peer_id().to_string()
    }

    fn live(&self) -> std::sync::MutexGuard<'_, HashMap<String, Vec<Arc<Conn>>>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn register(&self, link_id: &str, conn: &Arc<Conn>) {
        self.live()
            .entry(link_id.to_owned())
            .or_default()
            .push(conn.clone());
    }

    fn unregister(&self, link_id: &str, conn: &Arc<Conn>) {
        let mut live = self.live();
        if let Some(conns) = live.get_mut(link_id) {
            conns.retain(|held| !Arc::ptr_eq(held, conn));
            if conns.is_empty() {
                live.remove(link_id);
            }
        }
    }

    /// Ends every connection of link `link_id`; true when one was up.
    fn close_link(&self, link_id: &str) -> bool {
        let live = self.live();
        let conns = live.get(link_id).map_or(&[][..], Vec::as_slice);
        for conn in conns {
            conn.close();
        }
        !conns.is_empty()
    }

    fn connected(&self, link_id: &str) -> bool {
        self.live().contains_key(link_id)
    }
}

/// A place among the connections that are not yet a person's link, given back when the
/// connection becomes one or ends.
struct Unlinked(Option<Arc<AtomicUsize>>);

impl Unlinked {
    /// A place, unless `limit` connections already hold one.
    fn take(counter: &Arc<AtomicUsize>, limit: Limit) -> Option<Self> {
        let held = counter.fetch_add(1, Ordering::SeqCst);
        if limit.allows(held + 1) {
            Some(Self(Some(counter.clone())))
        } else {
            counter.fetch_sub(1, Ordering::SeqCst);
            None
        }
    }

    fn release(&mut self) {
        if let Some(counter) = self.0.take() {
            counter.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Drop for Unlinked {
    fn drop(&mut self) {
        self.release();
    }
}

impl Assistant {
    /// Withdraws every tool token given to harnesses of link `link_id`; how many there were.
    pub(crate) fn withdraw_link_tokens(&self, link_id: &str) -> usize {
        let station = format!("link:{link_id}");
        let mut desk = self.desk();
        let before = desk.tokens.len();
        desk.tokens.retain(|_, grant| grant.station != station);
        before - desk.tokens.len()
    }
}

// ---------------------------------------------------------------------------------------
// Who may link, as the link threads ask
// ---------------------------------------------------------------------------------------

/// Whether a person holds [`ACTION`] now, asked of the directory and the policy as the gateway's
/// own routes ask. A question it cannot answer is a no.
#[derive(Clone)]
struct Authority {
    directory: Arc<dyn Directory>,
    authorizer: Arc<dyn Authorizer>,
}

impl Authority {
    fn allows(&self, person_id: &str) -> bool {
        let Ok(Some(mut person)) = self.directory.lookup(Lookup {
            by: "id".to_owned(),
            value: person_id.to_owned(),
            ..Default::default()
        }) else {
            return false;
        };
        ai6::clear_key(&mut person);
        self.authorizer
            .authorize(AuthorizationRequest {
                person,
                action: ACTION.to_owned(),
                resource: RESOURCE.to_owned(),
                ancestors: Vec::new(),
            })
            .is_ok_and(|decision| decision.allowed)
    }
}

/// What every connection of a relay is served by.
struct Context {
    links: Arc<Links>,
    registry: Arc<dyn RegistryBackend>,
    authority: Authority,
    assistant: Arc<Assistant>,
    settings: AssistantOwnAgentLimits,
    audit_bytes: usize,
}

impl Context {
    /// Files an audit record of `action`; false when it could not be written.
    fn audit(&self, actor: &str, action: &str, target: &str) -> bool {
        let record = AuditRecord {
            id: Uuid::new_v4().to_string(),
            actor: actor.to_owned(),
            action: action.to_owned(),
            operation: String::new(),
            resource: Some(RESOURCE.to_owned()),
            target: cut(target, self.audit_bytes),
            at: now(),
        };
        self.registry.record_audit(&record).is_ok()
    }

    fn max_message(&self) -> usize {
        frame_limit(self.settings.frame_bytes)
    }

    /// Binds `peer` to the person `code` was made for, with `label`.
    fn bind(&self, peer: &str, code: &str, label: &str) -> Result<AgentLinkRecord, Refusal> {
        let person_id = self.links.codes.redeem(code).map_err(Refusal::Code)?;
        if !self.authority.allows(&person_id) {
            return Err(Refusal::NotAllowed(person_id));
        }
        let label = label.trim();
        let label = if label.is_empty() { "my agent" } else { label };
        let link = AgentLinkRecord::new(
            Uuid::new_v4().to_string(),
            person_id.clone(),
            label,
            peer,
            now(),
        );
        match self
            .registry
            .bind_agent_link(&link, self.settings.links_per_person)
        {
            Ok(AgentLinkBind::Bound) => Ok(link),
            Ok(AgentLinkBind::PersonFull) => Err(Refusal::Full(person_id)),
            Ok(AgentLinkBind::PeerTaken) => Err(Refusal::PeerTaken(person_id)),
            Ok(_) => Err(Refusal::Failed),
            Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {
                Err(Refusal::Label(person_id))
            }
            Err(_) => Err(Refusal::Failed),
        }
    }

    /// Whether the link and its person still stand: the record not revoked and the person still
    /// holding the action.
    fn standing(&self, link_id: &str) -> bool {
        match self.registry.agent_link(link_id) {
            Ok(Some(link)) => !link.revoked() && self.authority.allows(&link.person_id),
            _ => false,
        }
    }
}

/// Why a key's code did not bind it.
enum Refusal {
    Code(CodeRefusal),
    NotAllowed(String),
    Full(String),
    PeerTaken(String),
    Label(String),
    Failed,
}

impl Refusal {
    /// What the relay is told: nothing that tells a guess from a near miss.
    fn said(&self) -> &'static str {
        match self {
            Self::Code(_) => "that code is not good",
            Self::NotAllowed(_) => "this person may not link an agent",
            Self::Full(_) => "this person already holds all the links they may",
            Self::PeerTaken(_) => "this key is already linked",
            Self::Label(_) => "the label is not acceptable",
            Self::Failed => "the link could not be recorded",
        }
    }

    /// What the audit record says, and whose it is when the code named a person.
    fn audited(&self) -> (&'static str, Option<&str>) {
        match self {
            Self::Code(CodeRefusal::Unknown) => ("unknown or used code", None),
            Self::Code(CodeRefusal::Expired) => ("expired code", None),
            Self::NotAllowed(person) => (
                "the person no longer holds assistant.own_agent",
                Some(person),
            ),
            Self::Full(person) => ("links_per_person reached", Some(person)),
            Self::PeerTaken(person) => ("the key already has a link", Some(person)),
            Self::Label(person) => ("label out of bounds", Some(person)),
            Self::Failed => ("the Registry could not record the link", None),
        }
    }
}

/// What a stream opened by a key that is not linked says: a code and a name for the relay.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    code: String,
    #[serde(default)]
    label: String,
}

fn hello(metadata: &[u8]) -> Option<Hello> {
    serde_json::from_slice(metadata).ok()
}

/// The largest message a link carries.
fn frame_limit(frame_bytes: Limit) -> usize {
    frame_bytes
        .get()
        .and_then(|bytes| usize::try_from(bytes).ok())
        .unwrap_or(UNBOUNDED_FRAME)
}

// ---------------------------------------------------------------------------------------
// The link
// ---------------------------------------------------------------------------------------

/// Who may open what, on one connection, asked at every open and again each second for what runs.
struct LinkPeers {
    context: Arc<Context>,
    conn: Arc<Conn>,
}

impl PeerStore for LinkPeers {
    fn get(&self, peer: &str) -> Result<Option<PeerRecord>, cabuya::Error> {
        if self.conn.closing.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let link = self
            .context
            .registry
            .agent_link_for_peer(peer)
            .map_err(|error| cabuya::Error::Identity(error.to_string()))?;
        match link {
            Some(link) if !link.revoked() => {
                if !self.context.authority.allows(&link.person_id) {
                    return Ok(None);
                }
                Ok(Some(
                    PeerRecord::new(peer)
                        .claiming(CLAIM_LINK, &link.link_id)
                        .granting(ACP),
                ))
            }
            // No link, or a revoked one: this key may present a code, and nothing else.
            _ => Ok(Some(
                PeerRecord::new(peer)
                    .claiming(CLAIM_PROVISIONAL, "1")
                    .granting(ACP),
            )),
        }
    }

    fn put(&self, _record: &PeerRecord) -> Result<(), cabuya::Error> {
        Err(cabuya::Error::Identity(
            "links are recorded by a code, not over a link".to_owned(),
        ))
    }

    fn remove(&self, _peer: &str) -> Result<(), cabuya::Error> {
        Err(cabuya::Error::Identity(
            "links are revoked in the app, not over a link".to_owned(),
        ))
    }
}

/// Serves one proven peer's streams: a key nobody linked presents its code once; a linked key's
/// `acp/1` stream is held for the conversation that Phase 3 attaches.
fn handle(
    stream: &dyn LinkStream,
    accepted: &link::Accepted,
    context: &Arc<Context>,
    conn: &Arc<Conn>,
    unlinked: &Mutex<Unlinked>,
) {
    if !accepted.claims.contains_key(CLAIM_LINK) {
        if conn.bind_started.swap(true, Ordering::SeqCst) {
            stream.close_with(CloseReason::Refused, "one code a connection");
            return;
        }
        let Some(presented) = hello(&accepted.metadata) else {
            context.audit(
                &format!("peer {}", accepted.peer),
                "moneypenny.own_agent.refused",
                "no code",
            );
            conn.refused.store(true, Ordering::SeqCst);
            stream.close_with(CloseReason::Refused, "present a code first");
            return;
        };
        match context.bind(&accepted.peer, &presented.code, &presented.label) {
            Ok(link) => {
                if !context.audit(
                    &link.person_id,
                    "moneypenny.own_agent.linked",
                    &format!("{} {}", link.link_id, link.peer_id),
                ) {
                    // A link that cannot be audited is not left standing.
                    let _ = context.registry.revoke_agent_link(&link.link_id, now());
                    conn.refused.store(true, Ordering::SeqCst);
                    stream.close_with(CloseReason::Refused, "the link could not be audited");
                    return;
                }
                conn.bound.store(true, Ordering::SeqCst);
                unlinked
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .release();
                context.links.register(&link.link_id, conn);
                *conn.link.lock().unwrap_or_else(PoisonError::into_inner) = Some(link);
            }
            Err(refusal) => {
                let (why, person) = refusal.audited();
                context.audit(
                    person.unwrap_or(&format!("peer {}", accepted.peer)),
                    "moneypenny.own_agent.refused",
                    &format!("{} {why}", accepted.peer),
                );
                conn.refused.store(true, Ordering::SeqCst);
                stream.close_with(CloseReason::Refused, refusal.said());
                return;
            }
        }
    }
    hold(stream, conn);
}

/// Keeps `stream` until it ends or the connection is closed.
fn hold(stream: &dyn LinkStream, conn: &Conn) {
    loop {
        if conn.closing.load(Ordering::SeqCst) {
            return;
        }
        match stream.receive(Some(Duration::from_millis(250))) {
            // What the agent says is read by the conversation that Phase 3 attaches here.
            Ok(Some(_)) | Err(Failure::Timeout) => {}
            Ok(None) | Err(_) => return,
        }
    }
}

/// Proves one connection and serves its link until it ends.
fn run(channel: &SocketChannel, context: &Arc<Context>, unlinked: Unlinked) {
    let settings = &context.settings;
    let max_message = context.max_message();
    let proof = &context.links.proof;
    channel.set_max_receive(auth::MAX_PROOF_MESSAGE);
    let Ok(established) = auth::prove(
        proof,
        channel,
        settings.hello_timeout.0,
        proof.method().record_length(max_message),
    ) else {
        channel.close();
        return;
    };
    let peer = established.peer.to_string();
    let conn = Arc::new(Conn::new());
    let unlinked = Arc::new(Mutex::new(unlinked));
    let sealed = Sealed::new(channel, established.session).with_check({
        let conn = conn.clone();
        move || !conn.closing.load(Ordering::SeqCst)
    });

    // A key with a link is recognised at once, and asked again about its person.
    match context.registry.agent_link_for_peer(&peer) {
        Ok(Some(link)) if !link.revoked() => {
            if context.authority.allows(&link.person_id) {
                let _ = context
                    .registry
                    .touch_agent_link(&link.link_id, now(), TOUCH_WITHIN);
                if context.audit(
                    &link.person_id,
                    "moneypenny.own_agent.connected",
                    &format!("{} {}", link.link_id, link.peer_id),
                ) {
                    unlinked
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .release();
                    context.links.register(&link.link_id, &conn);
                    *conn.link.lock().unwrap_or_else(PoisonError::into_inner) = Some(link);
                } else {
                    conn.close();
                }
            } else {
                context.audit(
                    &link.person_id,
                    "moneypenny.own_agent.refused",
                    &format!(
                        "{} the person no longer holds assistant.own_agent",
                        link.link_id
                    ),
                );
                conn.close();
            }
        }
        Ok(_) => {}
        Err(_) => conn.close(),
    }

    let services = Services::default().with_admission(
        ACP,
        {
            let (context, conn, unlinked) = (context.clone(), conn.clone(), unlinked.clone());
            Box::new(move |stream, accepted| handle(stream, accepted, &context, &conn, &unlinked))
        },
        {
            let conn = conn.clone();
            Box::new(move |record, metadata| admit(record, metadata, &conn))
        },
    );
    let store = LinkPeers {
        context: context.clone(),
        conn: conn.clone(),
    };
    let mut options = Options::default();
    options.limits.max_message = max_message;
    options.limits.max_frame = options.limits.max_frame.min(max_message);
    options.limits.max_streams = 4;
    options.limits.max_per_protocol = 2;
    options.limits.heartbeat = Some(Heartbeat::new(settings.idle_ping.0, IDLE_MISSES));
    let host = Host {
        store: &store,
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
        |mux| watch(mux, channel, context, &conn),
    );
    sealed.close();
    channel.close();
    if let Some(link) = conn.link() {
        context.links.unregister(&link.link_id, &conn);
        context.assistant.withdraw_link_tokens(&link.link_id);
        context.audit(
            &link.person_id,
            "moneypenny.own_agent.disconnected",
            &link.link_id,
        );
    }
}

/// Whether `record` may open a stream with `metadata` now: a linked key always; a key nobody
/// linked only to present a code, and only before a code was refused or it was bound.
fn admit(record: &PeerRecord, metadata: &[u8], conn: &Conn) -> Result<(), &'static str> {
    if conn.closing.load(Ordering::SeqCst) {
        return Err("this link is closed");
    }
    if record.claims.contains_key(CLAIM_LINK) {
        return Ok(());
    }
    if conn.bound.load(Ordering::SeqCst) {
        return Err("this link was revoked");
    }
    if conn.refused.load(Ordering::SeqCst) {
        return Err("that code was refused");
    }
    hello(metadata)
        .map(|_| ())
        .ok_or("a key that is not linked presents a code first")
}

/// Ends the connection when it is told to, when a key nobody linked has not said hello in time,
/// or when its link or person no longer stands.
fn watch(
    mux: &cabuya::mux::Mux<'_, Sealed<'_, SocketChannel>>,
    channel: &SocketChannel,
    context: &Arc<Context>,
    conn: &Arc<Conn>,
) {
    let hello_within = context.settings.hello_timeout.0;
    let mut checked = Instant::now();
    let mut refused_since: Option<Instant> = None;
    while matches!(mux.link_state(), LinkState::Up) {
        let linked = conn.link().is_some();
        let late = !linked && conn.started.elapsed() >= hello_within;
        if conn.refused.load(Ordering::SeqCst) {
            refused_since.get_or_insert_with(Instant::now);
        }
        // The refusal reaches the relay before the link is closed on it.
        let refused = refused_since.is_some_and(|at| at.elapsed() >= REFUSAL_GRACE);
        let lapsed = linked
            && checked.elapsed() >= RECHECK
            && conn
                .link()
                .is_some_and(|link| !context.standing(&link.link_id));
        if linked && checked.elapsed() >= RECHECK {
            checked = Instant::now();
        }
        if conn.closing.load(Ordering::SeqCst) || late || refused || lapsed {
            conn.close();
            channel.close();
            return;
        }
        std::thread::sleep(WATCH);
    }
}

// ---------------------------------------------------------------------------------------
// The routes
// ---------------------------------------------------------------------------------------

/// What the routes that need the links need of the gateway.
struct Served {
    links: Arc<Links>,
    registry: Arc<dyn RegistryBackend>,
    settings: AssistantOwnAgentLimits,
}

async fn prepare(gateway: &Gateway) -> Result<Served, ApiError> {
    let links = gateway
        .agent_links
        .clone()
        .ok_or_else(ApiError::unavailable)?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let settings = assistant_settings(gateway)
        .await
        .map_err(|_| ApiError::unavailable())?
        .own_agent()
        .clone();
    Ok(Served {
        links,
        registry,
        settings,
    })
}

/// The person asking, signed in and holding [`ACTION`].
async fn permitted(gateway: &Gateway, headers: &HeaderMap) -> Result<ai6::Person, ApiError> {
    let person = resolve_signed_in(gateway, bearer(headers)?).await?;
    authorize_resource_action(gateway, person.clone(), RESOURCE.to_owned(), ACTION).await?;
    Ok(person)
}

async fn filed(
    gateway: &Gateway,
    person: &ai6::Person,
    action: &str,
    target: &str,
) -> Result<(), ApiError> {
    audit(
        gateway,
        person,
        action,
        String::new(),
        Some(RESOURCE.to_owned()),
        target,
    )
    .await
    .map_err(|_| ApiError::internal())
}

/// `POST /v1/user/assistant/agent-links`: a one-time code that binds a relay to the person.
/// Needs `assistant.own_agent` on `config:assistant`. The code is returned once and kept as a
/// digest; asking again replaces it.
pub(crate) async fn create(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let person = permitted(&gateway, &headers).await?;
    if gateway.assistant().is_none() {
        return Err(ApiError::unavailable());
    }
    let served = prepare(&gateway).await?;
    let registry = served.registry.clone();
    let owner = person.id.clone();
    let standing = tokio::task::spawn_blocking(move || registry.agent_links(Some(&owner)))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?
        .iter()
        .filter(|link| !link.revoked())
        .count();
    if !served.settings.links_per_person.allows(standing + 1) {
        return Err(ApiError::refused(
            StatusCode::CONFLICT,
            format!(
                "you hold {standing} links to your own agents, and [assistant.own_agent] \
                 links_per_person allows {}; revoke one first",
                served.settings.links_per_person
            ),
        ));
    }
    filed(
        &gateway,
        &person,
        "moneypenny.own_agent.code_created",
        &person.id,
    )
    .await?;
    let ttl = served.settings.code_ttl.0;
    let code = served.links.codes.issue(&person.id, ttl)?;
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Json(json!({
            "code": code,
            "expires_at": now() + ttl.as_secs_f64(),
            "gateway_peer_id": served.links.peer_id(),
        })),
    )
        .into_response())
}

/// `GET /v1/user/assistant/agent-links`: the person's own links, oldest first, revoked ones
/// included. Needs `assistant.own_agent` on `config:assistant`.
pub(crate) async fn list(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let person = permitted(&gateway, &headers).await?;
    let served = prepare(&gateway).await?;
    let (registry, owner) = (served.registry.clone(), person.id.clone());
    let links = tokio::task::spawn_blocking(move || registry.agent_links(Some(&owner)))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    let links: Vec<_> = links
        .iter()
        .map(|link| {
            json!({
                "link_id": link.link_id,
                "label": link.label,
                "peer_id": link.peer_id,
                "created_at": link.created_at,
                "last_seen": link.last_seen,
                "revoked_at": link.revoked_at,
                "connected": !link.revoked() && served.links.connected(&link.link_id),
            })
        })
        .collect();
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Json(json!({ "links": links })),
    )
        .into_response())
}

/// `DELETE /v1/user/assistant/agent-links/{id}`: revokes one of the person's links. The link is
/// closed and the tool tokens given to its agent are withdrawn before this answers. Needs
/// `assistant.own_agent` on `config:assistant`; another person's link is `404`.
pub(crate) async fn revoke(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let person = permitted(&gateway, &headers).await?;
    let served = prepare(&gateway).await?;
    let (registry, wanted) = (served.registry.clone(), id.clone());
    let link = tokio::task::spawn_blocking(move || registry.agent_link(&wanted))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::not_found())?
        .filter(|link| link.person_id == person.id)
        .ok_or_else(ApiError::not_found)?;
    filed(
        &gateway,
        &person,
        "moneypenny.own_agent.revoked",
        &format!("{} {}", link.link_id, link.peer_id),
    )
    .await?;
    let (registry, revoked) = (served.registry.clone(), id.clone());
    tokio::task::spawn_blocking(move || registry.revoke_agent_link(&revoked, now()))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    served.links.close_link(&id);
    let withdrawn = gateway
        .assistant
        .as_ref()
        .map_or(0, |assistant| assistant.withdraw_link_tokens(&id));
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Json(json!({"revoked": true, "link_id": id, "tokens_withdrawn": withdrawn})),
    )
        .into_response())
}

/// `GET /v1/assistant/agent-link`: the relay's WebSocket. It carries a link whose peers prove
/// their keys in-band; there is no bearer, and the proof is the credential. A key with a link of a
/// person who still holds `assistant.own_agent` is admitted; any other may present one code.
pub(crate) async fn socket(State(gateway): State<Gateway>, upgrade: WebSocketUpgrade) -> Response {
    let Some(assistant) = gateway.assistant() else {
        return ApiError::unavailable().into_response();
    };
    let (Ok(served), Some(access)) = (prepare(&gateway).await, gateway.access.clone()) else {
        return ApiError::unavailable().into_response();
    };
    let Some(unlinked) = Unlinked::take(&served.links.unlinked, served.settings.unlinked) else {
        let mut busy = ApiError::refused(
            StatusCode::TOO_MANY_REQUESTS,
            "too many links are being set up; try again shortly".to_owned(),
        )
        .into_response();
        busy.headers_mut()
            .insert(RETRY_AFTER, axum::http::HeaderValue::from_static("5"));
        return busy;
    };
    let context = Arc::new(Context {
        links: served.links,
        registry: served.registry,
        authority: Authority {
            directory: access.directory.clone(),
            authorizer: access.authorizer(),
        },
        assistant,
        audit_bytes: gateway_limits(&gateway).audit_target_bytes.or_max(),
        settings: served.settings,
    });
    let record = context
        .links
        .proof
        .method()
        .record_length(context.max_message());
    upgrade
        .max_message_size(record.saturating_add(SOCKET_SLACK))
        .on_upgrade(move |websocket| async move {
            let channel = SocketChannel::new(websocket);
            let _ = tokio::task::spawn_blocking(move || {
                run(&channel, &context, unlinked);
            })
            .await;
        })
}
