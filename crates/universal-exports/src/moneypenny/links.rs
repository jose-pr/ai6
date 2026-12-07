//! A person's own agent, linked to the gateway.
//!
//! A person asks for a one-time code in the app and gives it to a relay that runs their agent. The
//! relay dials `GET /v1/assistant/agent-link`, a WebSocket carrying a cabuya link whose peers prove
//! a key in-band, so the proof holds through a reverse proxy that ends TLS. A key nobody linked may
//! open one `acp/1` stream that carries the code; a good code binds that key to the person as a
//! link record, once, and the link is pending until the person confirms it. After that the key
//! alone admits the relay, and every connect asks again whether the person still holds
//! `assistant.own_agent`. Nothing reversible is kept: the Registry holds the key's public id and
//! the SHA-256 of a code until it is used or lapses, so every gateway on that Registry serves a
//! code and sees a revoke within a second.

pub(crate) mod socket;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::Path as FsPath;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ai6::directorates::registry::backend::*;
use ai6::{
    AgentLinkRecord, AssistantOwnAgentLimits, AuditRecord, AuthorizationRequest, Authorizer,
    CodeBind, Directory, Limit, Lookup,
};
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, RETRY_AFTER};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use cabuya::auth::{self, Identity, Method, Proof, Sealed, Trust};
use cabuya::link::{self, Host, Options, Services};
use cabuya::mux::{CloseReason, Heartbeat, LinkState, LinkStream, Side};
use cabuya::peers::{NoEvents, PeerRecord, PeerStore};
use coqui_transport_web::{Channel as _, Failure};
use futures::SinkExt as _;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use self::socket::SocketChannel;
use super::{Assistant, audit, cut, digest, gateway_limits, now};
use crate::login_limit::LoginGuard;
use crate::{ApiError, Gateway, authorize_resource_action, bearer, resolve_signed_in};

/// The action that lets a person link their own agent, at [`RESOURCE`].
pub(super) const ACTION: &str = "assistant.own_agent";
/// Where the action is checked and every audit record is filed.
pub(super) const RESOURCE: &str = "config:assistant";
/// The stream token that carries the agent's JSON-RPC lines.
const ACP: &str = "acp/1";
/// A claim on the record of a key a link is recorded for: the link's ID.
const CLAIM_LINK: &str = "link";
/// A claim on the record of a key nobody has linked, or whose link was revoked.
const CLAIM_PROVISIONAL: &str = "provisional";
/// A claim on the record of a key whose link its person confirmed: the only stream that may be
/// given tools.
const CLAIM_TOOLS: &str = "tools";
/// The audit action of every refusal.
const REFUSED: &str = "moneypenny.own_agent.refused";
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
/// How often an attached `acp/1` stream polls for outgoing/incoming JSON-RPC messages.
const STREAM_POLL: Duration = Duration::from_millis(25);
/// Messages each way an attachment queues; an agent that fills its queue is cut off, a
/// conversation that fills its own waits.
const STREAM_QUEUE: usize = 256;
/// How long an outbound message waits on a full stream queue before giving up.
const STREAM_SEND_LIMIT: Duration = Duration::from_secs(30);
/// A link is not touched in the Registry more often than this, in seconds.
const TOUCH_WITHIN: f64 = 60.0;

// ---------------------------------------------------------------------------------------
// What the gateway keeps of links
// ---------------------------------------------------------------------------------------

/// The ACP line transport returned by [`Links::attach`]: one JSON-RPC message per send/receive.
pub(crate) type AttachedLines = agent_client_protocol::Lines<
    futures::sink::SinkMapErr<
        futures::channel::mpsc::Sender<String>,
        fn(futures::channel::mpsc::SendError) -> std::io::Error,
    >,
    futures::channel::mpsc::Receiver<std::io::Result<String>>,
>;

struct StreamAttachment {
    outgoing: futures::channel::mpsc::Receiver<String>,
    incoming: futures::channel::mpsc::Sender<std::io::Result<String>>,
}

/// One connection of a relay, as far as the gateway has learned who it is.
struct Conn {
    /// When the socket was accepted: the whole of `hello_timeout` is counted from here.
    started: Instant,
    /// When its key was proved: `code_timeout` is counted from here.
    proved: Instant,
    /// Set to end the connection at once: a revoke, a replacement, a refusal or a lost permission.
    closing: AtomicBool,
    /// A code was presented on this connection.
    bind_started: AtomicBool,
    /// This connection's key was linked by a code on it.
    bound: AtomicBool,
    /// This connection was refused: a code, or a stream with none.
    refused: AtomicBool,
    /// Its stream was opened on a confirmed link and may be given tools. The conversation that attaches later reads this and
    /// gives a pending link's connection no tool and no MCP token.
    tools: AtomicBool,
    /// The link it serves, once it is known and counted among the live ones.
    link: Mutex<Option<AgentLinkRecord>>,
    /// The place it holds while its key has no link.
    place: Mutex<Option<UnlinkedPlace>>,
    /// The attached conversation's ACP line channel on `acp/1`.
    attached: Mutex<Option<StreamAttachment>>,
}

impl Conn {
    fn new(started: Instant) -> Self {
        Self {
            started,
            proved: Instant::now(),
            closing: AtomicBool::new(false),
            bind_started: AtomicBool::new(false),
            bound: AtomicBool::new(false),
            refused: AtomicBool::new(false),
            tools: AtomicBool::new(false),
            link: Mutex::new(None),
            place: Mutex::new(None),
            attached: Mutex::new(None),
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

    fn closed(&self) -> bool {
        self.closing.load(Ordering::SeqCst)
    }

    /// Gives back the place a key without a link held.
    fn release_place(&self) {
        self.place
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

/// Where refused codes of one address are audited: the start of the window and how many.
struct Refusals {
    window_start: Instant,
    count: u32,
}

/// What the places held at the moment come to.
#[derive(Default)]
struct Places {
    unlinked: usize,
    unlinked_by: HashMap<IpAddr, usize>,
    sockets: usize,
    sockets_by: HashMap<IpAddr, usize>,
}

/// An address as a place is counted against it: an IPv6 address by its /48, the smallest block a
/// provider routes to one customer, so a host cannot take a new address by changing its /64.
fn network(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(v6) => {
            let mut octets = v6.octets();
            octets[6..].fill(0);
            IpAddr::V6(octets.into())
        }
        v4 => v4,
    }
}

/// What the gateway keeps for the links to people's own agents: its own key, the connections that
/// are up and what each address holds. The codes are the Registry's.
pub(crate) struct Links {
    identity: Identity,
    proof: Proof,
    /// The live connection of each link, by link ID: a new one replaces the old.
    live: Mutex<HashMap<String, Arc<Conn>>>,
    places: Mutex<Places>,
    /// Addresses held off until the time given, for what they were refused.
    holds: Mutex<HashMap<IpAddr, Instant>>,
    refusals: Mutex<HashMap<IpAddr, Refusals>>,
}

/// A socket's place while it proves its key; given back when the proof is done.
struct SocketPlace {
    links: Arc<Links>,
    source: IpAddr,
}

impl Drop for SocketPlace {
    fn drop(&mut self) {
        let mut places = self.links.places();
        places.sockets = places.sockets.saturating_sub(1);
        if let Some(held) = places.sockets_by.get_mut(&self.source) {
            *held = held.saturating_sub(1);
            if *held == 0 {
                places.sockets_by.remove(&self.source);
            }
        }
    }
}

/// A place among the connections of keys that have no link, given back when the connection
/// becomes a link or ends.
struct UnlinkedPlace {
    links: Arc<Links>,
    source: IpAddr,
}

impl Drop for UnlinkedPlace {
    fn drop(&mut self) {
        let mut places = self.links.places();
        places.unlinked = places.unlinked.saturating_sub(1);
        if let Some(held) = places.unlinked_by.get_mut(&self.source) {
            *held = held.saturating_sub(1);
            if *held == 0 {
                places.unlinked_by.remove(&self.source);
            }
        }
    }
}

impl Links {
    /// Opens the gateway's link key at `path`, making it the first time, by Noise.
    pub(crate) fn open(path: &FsPath) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("the own-agent link key's directory: {error}"))?;
        }
        let identity = ai6::private_file::open_link_key(path, Method::DEFAULT)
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
            live: Mutex::new(HashMap::new()),
            places: Mutex::new(Places::default()),
            holds: Mutex::new(HashMap::new()),
            refusals: Mutex::new(HashMap::new()),
        })
    }

    /// The gateway's own peer id, `sha256:HEX` of its link key, which a relay may pin.
    fn peer_id(&self) -> String {
        self.identity.peer_id().to_string()
    }

    fn places(&self) -> std::sync::MutexGuard<'_, Places> {
        self.places.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn live(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Conn>>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A place for a socket from `source` to prove its key, unless `per_address` from that address
    /// or `global` in all already hold one.
    fn take_socket(
        self: &Arc<Self>,
        source: IpAddr,
        per_address: Limit,
        global: Limit,
    ) -> Option<SocketPlace> {
        let source = network(source);
        let mut places = self.places();
        let (all, here) = (
            places.sockets,
            places.sockets_by.get(&source).copied().unwrap_or(0),
        );
        if !global.allows(all + 1) || !per_address.allows(here + 1) {
            return None;
        }
        places.sockets += 1;
        *places.sockets_by.entry(source).or_insert(0) += 1;
        Some(SocketPlace {
            links: self.clone(),
            source,
        })
    }

    /// A place for a connection of a key without a link from `source`, unless `global` such
    /// connections or `per_address` from that address already hold one.
    fn take_unlinked(
        self: &Arc<Self>,
        source: IpAddr,
        global: Limit,
        per_address: Limit,
    ) -> Option<UnlinkedPlace> {
        let source = network(source);
        let mut places = self.places();
        let here = places.unlinked_by.get(&source).copied().unwrap_or(0);
        if !global.allows(places.unlinked + 1) || !per_address.allows(here + 1) {
            return None;
        }
        places.unlinked += 1;
        *places.unlinked_by.entry(source).or_insert(0) += 1;
        Some(UnlinkedPlace {
            links: self.clone(),
            source,
        })
    }

    /// Holds `source` off for `wait`.
    fn hold(&self, source: IpAddr, wait: Duration) {
        let at = Instant::now();
        let mut holds = self.holds.lock().unwrap_or_else(PoisonError::into_inner);
        holds.retain(|_, until| *until > at);
        holds.insert(network(source), at + wait);
    }

    /// How much longer `source` is held off, when it is.
    fn held_off(&self, source: IpAddr) -> Option<Duration> {
        let at = Instant::now();
        self.holds
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&network(source))
            .and_then(|until| until.checked_duration_since(at))
            .filter(|left| !left.is_zero())
    }

    /// Counts a refusal from `source`: how many earlier ones went unaudited, when this one is the
    /// first of a new window and says so (`Some(n)`, `n` possibly 0), and `None` when it is one
    /// more in the window already audited.
    fn count_refusal(&self, source: IpAddr, window: Duration) -> Option<u32> {
        let at = Instant::now();
        let mut refusals = self.refusals.lock().unwrap_or_else(PoisonError::into_inner);
        refusals.retain(|_, held| at.duration_since(held.window_start) < window.saturating_mul(2));
        let held = refusals.entry(network(source)).or_insert(Refusals {
            window_start: at,
            count: 0,
        });
        if held.count > 0 && at.duration_since(held.window_start) >= window {
            let skipped = held.count - 1;
            *held = Refusals {
                window_start: at,
                count: 1,
            };
            return Some(skipped);
        }
        held.count += 1;
        (held.count == 1).then_some(0)
    }

    /// Makes `conn` the live connection of `link`, ending the one it replaces, unless the
    /// person already holds `cap` live connections on their other links.
    fn register(&self, link: &AgentLinkRecord, conn: &Arc<Conn>, cap: Limit) -> bool {
        let mut live = self.live();
        let others = live
            .iter()
            .filter(|(id, held)| {
                **id != link.link_id
                    && !held.closed()
                    && held
                        .link()
                        .is_some_and(|other| other.person_id == link.person_id)
            })
            .count();
        if !cap.allows(others + 1) {
            return false;
        }
        *conn.link.lock().unwrap_or_else(PoisonError::into_inner) = Some(link.clone());
        if let Some(old) = live.insert(link.link_id.clone(), conn.clone()) {
            old.close();
        }
        true
    }

    /// Stops counting `conn` as live; true when it was the live connection of its link, and not
    /// one a newer connection replaced.
    fn unregister(&self, link_id: &str, conn: &Arc<Conn>) -> bool {
        let mut live = self.live();
        if live
            .get(link_id)
            .is_some_and(|held| Arc::ptr_eq(held, conn))
        {
            live.remove(link_id);
            true
        } else {
            false
        }
    }

    /// Ends the connection of link `link_id`; true when one was up.
    pub(crate) fn close_link(&self, link_id: &str) -> bool {
        match self.live().get(link_id) {
            Some(conn) => {
                conn.close();
                true
            }
            None => false,
        }
    }

    pub(crate) fn connected(&self, link_id: &str) -> bool {
        self.live().get(link_id).is_some_and(|conn| !conn.closed())
    }

    /// Whether the live connection of `link_id` opened its stream on a confirmed link.
    pub(crate) fn tools(&self, link_id: &str) -> bool {
        self.live()
            .get(link_id)
            .is_some_and(|conn| !conn.closed() && conn.tools.load(Ordering::SeqCst))
    }

    /// Attaches to the live `acp/1` stream of `link_id`: refuses a pending, disconnected or
    /// closed connection. Each message sent or received is one JSON-RPC line.
    ///
    /// A link carries one conversation at a time: while an attachment is live, a second one is
    /// refused as [`Unattached::Busy`] and the first keeps the stream.
    pub(crate) fn attach(&self, link_id: &str) -> Result<Attachment, Unattached> {
        let conn = {
            let live = self.live();
            let conn = live.get(link_id).ok_or(Unattached::Gone)?.clone();
            if conn.closed() || !conn.tools.load(Ordering::SeqCst) {
                return Err(Unattached::Gone);
            }
            conn
        };
        let (outgoing_tx, outgoing_rx) = futures::channel::mpsc::channel::<String>(STREAM_QUEUE);
        let (incoming_tx, incoming_rx) =
            futures::channel::mpsc::channel::<std::io::Result<String>>(STREAM_QUEUE);
        {
            let mut slot = conn.attached.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.as_ref().is_some_and(|held| !held.incoming.is_closed()) {
                return Err(Unattached::Busy);
            }
            *slot = Some(StreamAttachment {
                outgoing: outgoing_rx,
                incoming: incoming_tx,
            });
        }
        Ok(Attachment {
            outgoing: outgoing_tx,
            incoming: incoming_rx,
            conn,
        })
    }
}

/// Why [`Links::attach`] gave no stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unattached {
    /// The link has no live connection that may be given tools.
    Gone,
    /// Another conversation holds the stream.
    Busy,
}

/// The conversation's end of a link's `acp/1` stream: one JSON-RPC message a line, as the agent
/// wrote it. It ends when the connection does.
pub(crate) struct Attachment {
    outgoing: futures::channel::mpsc::Sender<String>,
    incoming: futures::channel::mpsc::Receiver<std::io::Result<String>>,
    #[cfg_attr(not(test), allow(dead_code, reason = "read by the tests"))]
    conn: Arc<Conn>,
}

impl Attachment {
    /// The ACP line transport over the stream.
    pub(crate) fn into_lines(self) -> AttachedLines {
        let outgoing = self.outgoing.sink_map_err(
            (|error| std::io::Error::other(error))
                as fn(futures::channel::mpsc::SendError) -> std::io::Error,
        );
        agent_client_protocol::Lines::new(outgoing, self.incoming)
    }

    /// Sends one message to the agent; false when the connection is gone.
    #[cfg(test)]
    pub(crate) fn send(&mut self, line: String) -> bool {
        !self.conn.closed() && self.outgoing.try_send(line).is_ok()
    }

    /// The agent's next message, `None` when the stream ends.
    #[cfg(test)]
    pub(crate) async fn receive(&mut self) -> Option<String> {
        use futures::StreamExt as _;
        self.incoming.next().await?.ok()
    }

    /// Whether the connection has ended.
    #[cfg(test)]
    pub(crate) fn ended(&self) -> bool {
        self.conn.closed()
    }
}

impl Assistant {
    /// Withdraws every tool token given to harnesses of link `link_id`; how many there were.
    pub(crate) fn withdraw_link_tokens(&self, link_id: &str) -> usize {
        let station = format!("link:{link_id}");
        let mut desk = self.desk();
        let before = desk.tokens.len();
        desk.tokens.retain(|_, grant| grant.station != station);
        // The conversation's own copy of it goes too, or the next worker would take it back.
        for conversation in desk.store.conversations.values_mut() {
            if conversation
                .token
                .as_ref()
                .is_some_and(|(_, held_by, _)| *held_by == station)
            {
                conversation.token = None;
            }
        }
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
    /// Where the socket came from, as the gateway counts a login.
    source: IpAddr,
    /// The gateway's count of what an address was refused, shared with refused sign-in resumes.
    refusals: Arc<LoginGuard>,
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

    /// A refusal from this connection's address: counted against the address, which is held off
    /// once it has been refused too often, and audited once per window with a count of the
    /// rest. What an unauthenticated peer can make the Registry write is bounded by that.
    fn refuse(&self, actor: &str, target: &str, unknown_key: bool) {
        // A linked key refused (its person lost the action) is no guess at a code, and does not
        // hold its address off from the relays that are linked.
        if unknown_key && let Some(wait) = self.refusals.tried_address(self.source) {
            self.links.hold(self.source, wait);
        }
        let window = self.settings.refusal_window.0;
        match self.links.count_refusal(self.source, window) {
            Some(0) => {
                self.audit(actor, REFUSED, &format!("{target} (from {})", self.source));
            }
            Some(skipped) => {
                self.audit(
                    actor,
                    REFUSED,
                    &format!("{skipped} more refused from {} before this", self.source),
                );
                self.audit(actor, REFUSED, &format!("{target} (from {})", self.source));
            }
            None => {}
        }
    }

    fn max_message(&self) -> usize {
        frame_limit(self.settings.frame_bytes)
    }

    /// Binds `peer` to the person `code` was made for, with `label`. The Registry spends the code
    /// and stores the link in one write, so another gateway cannot bind it too.
    fn bind(&self, peer: &str, code: &str, label: &str) -> Result<AgentLinkRecord, Refusal> {
        let digest = digest(code);
        let at = now();
        // A code nobody holds, or that lapsed, is refused on a read: a wrong guess is no write.
        let Some(person_id) = self
            .registry
            .agent_link_code_person(&digest, at)
            .map_err(|_| Refusal::Failed)?
        else {
            return Err(Refusal::Code(CodeRefusal::Unknown));
        };
        if !self.authority.allows(&person_id) {
            let _ = self.registry.remove_agent_link_code(&digest);
            return Err(Refusal::NotAllowed(person_id));
        }
        let label = label.trim();
        let label = if label.is_empty() { "my agent" } else { label };
        match self.registry.bind_agent_link_by_code(
            &digest,
            &Uuid::new_v4().to_string(),
            label,
            peer,
            at,
            self.settings.links_per_person,
        ) {
            Ok(CodeBind::Bound(link)) => Ok(link),
            Ok(CodeBind::UnknownCode) => Err(Refusal::Code(CodeRefusal::Unknown)),
            Ok(CodeBind::ExpiredCode) => Err(Refusal::Code(CodeRefusal::Expired)),
            Ok(CodeBind::PersonFull(person)) => Err(Refusal::Full(person)),
            Ok(CodeBind::PeerTaken(person)) => Err(Refusal::PeerTaken(person)),
            Ok(_) => Err(Refusal::Failed),
            Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => Err(Refusal::Label),
            Err(_) => Err(Refusal::Failed),
        }
    }

    /// Whether `link` still admits its key: not revoked, and not a link its person never
    /// confirmed in time.
    fn stands(&self, link: &AgentLinkRecord) -> bool {
        !link.revoked() && !link.lapsed(now(), self.registry.limits().agent_links.pending_ttl)
    }

    /// Whether the link and its person still stand: the record not revoked or lapsed, the
    /// person still holding the action, and (when the connection opened without `CLAIM_TOOLS`)
    /// not yet confirmed so a confirmed link reconnects with `CLAIM_TOOLS`.
    fn still_standing(&self, link_id: &str, had_tools: bool) -> bool {
        match self.registry.agent_link(link_id) {
            Ok(Some(link)) => {
                self.stands(&link)
                    && self.authority.allows(&link.person_id)
                    && (had_tools || !link.may_use_tools())
            }
            _ => false,
        }
    }
}

/// Why a code was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodeRefusal {
    Unknown,
    Expired,
}

/// Why a key's code did not bind it.
enum Refusal {
    Code(CodeRefusal),
    NotAllowed(String),
    Full(String),
    PeerTaken(String),
    Label,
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
            Self::Label => "the label is not acceptable",
            Self::Failed => "the link could not be recorded",
        }
    }

    /// What the audit record says, and whose it is when the code named a person.
    fn audited(&self) -> (&'static str, Option<&str>) {
        match self {
            Self::Code(CodeRefusal::Unknown) => ("unknown, used or expired code", None),
            Self::Code(CodeRefusal::Expired) => ("expired code", None),
            Self::NotAllowed(person) => (
                "the person no longer holds assistant.own_agent",
                Some(person),
            ),
            Self::Full(person) => ("links_per_person reached", Some(person)),
            Self::PeerTaken(person) => ("the key already has a link", Some(person)),
            Self::Label => ("label out of bounds", None),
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
        // A connection that was refused or is ending asks the Registry nothing more.
        if self.conn.closed() || self.conn.refused.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let link = self
            .context
            .registry
            .agent_link_for_peer(peer)
            .map_err(|error| cabuya::Error::Identity(error.to_string()))?;
        match link {
            Some(link) if self.context.stands(&link) => {
                if !self.context.authority.allows(&link.person_id) {
                    return Ok(None);
                }
                let mut record = PeerRecord::new(peer)
                    .claiming(CLAIM_LINK, &link.link_id)
                    .granting(ACP);
                // What the conversation may be given is the record's to say, and a pending link
                // is given nothing: only a confirmed link's stream carries this claim.
                if link.may_use_tools() {
                    record = record.claiming(CLAIM_TOOLS, "yes");
                }
                Ok(Some(record))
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
/// `acp/1` stream is held for the conversation that attaches later.
fn handle(
    stream: &dyn LinkStream,
    accepted: &link::Accepted,
    context: &Arc<Context>,
    conn: &Arc<Conn>,
) {
    if !accepted.claims.contains_key(CLAIM_LINK) {
        if conn.bind_started.swap(true, Ordering::SeqCst) {
            stream.close_with(CloseReason::Refused, "one code a connection");
            return;
        }
        let Some(presented) = hello(&accepted.metadata) else {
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
                conn.release_place();
                if !context
                    .links
                    .register(&link, conn, context.settings.connections_per_person)
                {
                    context.refuse(&link.person_id, "connections_per_person reached", false);
                    conn.close();
                    return;
                }
            }
            Err(refusal) => {
                let (why, person) = refusal.audited();
                context.refuse(
                    person.unwrap_or(&format!("peer {}", accepted.peer)),
                    &format!("{} {why}", accepted.peer),
                    true,
                );
                conn.refused.store(true, Ordering::SeqCst);
                stream.close_with(CloseReason::Refused, refusal.said());
                return;
            }
        }
    }
    conn.tools
        .store(accepted.claims.contains_key(CLAIM_TOOLS), Ordering::SeqCst);
    if accepted.claims.contains_key(CLAIM_TOOLS)
        && let Some(link) = conn.link()
    {
        super::own_agent::on_link_connected(&context.assistant, &link.link_id);
    }
    hold(stream, conn);
}

fn deliver_stream(stream: &dyn LinkStream, bytes: &[u8], conn: &Conn) -> bool {
    let deadline = Instant::now() + STREAM_SEND_LIMIT;
    loop {
        if conn.closed() {
            return false;
        }
        match stream.send(bytes) {
            Ok(()) => return true,
            Err(Failure::NoProgress) if Instant::now() < deadline => {
                std::thread::sleep(STREAM_POLL);
            }
            Err(_) => return false,
        }
    }
}

/// Keeps `stream` until it ends or the connection is closed, forwarding JSON-RPC messages for an
/// attached conversation.
fn hold(stream: &dyn LinkStream, conn: &Conn) {
    loop {
        if conn.closed() {
            break;
        }
        let pending = {
            let mut guard = conn.attached.lock().unwrap_or_else(PoisonError::into_inner);
            let mut pending = Vec::new();
            let mut detached = false;
            if let Some(attached) = guard.as_mut() {
                loop {
                    match attached.outgoing.try_recv() {
                        Ok(line) => pending.push(line),
                        Err(err) if err.is_closed() => {
                            detached = true;
                            break;
                        }
                        Err(_) => break,
                    }
                }
                if detached {
                    *guard = None;
                }
            }
            pending
        };
        for line in pending {
            if line.contains(['\n', '\r']) || !deliver_stream(stream, line.as_bytes(), conn) {
                conn.close();
                break;
            }
        }
        if conn.closed() {
            break;
        }
        match stream.receive(Some(STREAM_POLL)) {
            Ok(Some(bytes)) => {
                let text = String::from_utf8_lossy(&bytes);
                let line = text.trim();
                if !line.is_empty() {
                    let mut flooded = false;
                    {
                        let mut guard =
                            conn.attached.lock().unwrap_or_else(PoisonError::into_inner);
                        if let Some(attached) = guard.as_mut()
                            && let Err(error) = attached.incoming.try_send(Ok(line.to_owned()))
                        {
                            // A full queue is an agent talking faster than anyone listens; a
                            // closed one is a conversation that has gone.
                            if error.is_full() {
                                flooded = true;
                            } else {
                                *guard = None;
                            }
                        }
                    }
                    if flooded {
                        conn.close();
                        break;
                    }
                }
            }
            Err(Failure::Timeout) => {}
            Ok(None) | Err(_) => break,
        }
    }
    conn.tools.store(false, Ordering::SeqCst);
    conn.attached
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
}

/// A key that has a link: asked about its person, counted among the live connections, audited.
fn admit_known(context: &Arc<Context>, conn: &Arc<Conn>, link: AgentLinkRecord) {
    if !context.authority.allows(&link.person_id) {
        context.refuse(
            &link.person_id,
            &format!(
                "{} the person no longer holds assistant.own_agent",
                link.link_id
            ),
            false,
        );
        conn.close();
        return;
    }
    if !context
        .links
        .register(&link, conn, context.settings.connections_per_person)
    {
        context.refuse(
            &link.person_id,
            &format!("{} connections_per_person reached", link.link_id),
            false,
        );
        conn.close();
        return;
    }
    let _ = context
        .registry
        .touch_agent_link(&link.link_id, now(), TOUCH_WITHIN);
    if !context.audit(
        &link.person_id,
        "moneypenny.own_agent.connected",
        &format!("{} {}", link.link_id, link.peer_id),
    ) {
        conn.close();
    }
}

/// Proves one connection and serves its link until it ends.
fn run(channel: &SocketChannel, context: &Arc<Context>, proving: SocketPlace, started: Instant) {
    let settings = &context.settings;
    let max_message = context.max_message();
    let proof = &context.links.proof;
    channel.set_max_receive(auth::MAX_PROOF_MESSAGE);
    let within = settings.proof_timeout.0.min(settings.hello_timeout.0);
    let Ok(established) = auth::prove(
        proof,
        channel,
        within,
        proof.method().record_length(max_message),
    ) else {
        channel.close();
        return;
    };
    drop(proving);
    let peer = established.peer.to_string();
    let conn = Arc::new(Conn::new(started));
    let sealed = Sealed::new(channel, established.session).with_check({
        let conn = conn.clone();
        move || !conn.closed()
    });

    // A key with a link is recognised at once and costs no place; any other holds one while it
    // may present a code.
    match context.registry.agent_link_for_peer(&peer) {
        Ok(Some(link)) if context.stands(&link) => admit_known(context, &conn, link),
        Ok(_) if context.links.held_off(context.source).is_some() => {
            // Refused too often from this address: a key without a link is not heard, and a
            // linked relay behind the same address was admitted above.
            conn.close();
        }
        Ok(_) => {
            match context.links.take_unlinked(
                context.source,
                settings.unlinked,
                settings.unlinked_per_address,
            ) {
                Some(place) => {
                    *conn.place.lock().unwrap_or_else(PoisonError::into_inner) = Some(place);
                }
                None => {
                    context.refuse(
                        &format!("peer {peer}"),
                        "no place for a key without a link",
                        true,
                    );
                    conn.close();
                }
            }
        }
        Err(_) => conn.close(),
    }

    let services = Services::default().with_admission(
        ACP,
        {
            let (context, conn) = (context.clone(), conn.clone());
            Box::new(move |stream, accepted| handle(stream, accepted, &context, &conn))
        },
        {
            let (context, conn) = (context.clone(), conn.clone());
            Box::new(move |record, metadata| admit(record, metadata, &conn, &context))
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
        // A connection a newer one replaced leaves the newer one's tokens alone.
        if context.links.unregister(&link.link_id, &conn) {
            context.assistant.withdraw_link_tokens(&link.link_id);
            super::own_agent::on_link_disconnected(&context.assistant, &link.link_id);
        }
        context.audit(
            &link.person_id,
            "moneypenny.own_agent.disconnected",
            &link.link_id,
        );
    }
}

/// Whether `record` may open a stream with `metadata` now: a linked key always; a key nobody
/// linked only to present a code, and only before a code was refused or it was bound. A stream
/// with none is a refusal of the connection, which then ends.
fn admit(
    record: &PeerRecord,
    metadata: &[u8],
    conn: &Conn,
    context: &Context,
) -> Result<(), &'static str> {
    if conn.closed() {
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
    if hello(metadata).is_some() {
        return Ok(());
    }
    if !conn.refused.swap(true, Ordering::SeqCst) {
        context.refuse("a key without a link", "a stream with no code", true);
    }
    Err("a key that is not linked presents a code first")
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
    let code_within = context.settings.code_timeout.0;
    let mut checked = Instant::now();
    let mut refused_since: Option<Instant> = None;
    while matches!(mux.link_state(), LinkState::Up) {
        let linked = conn.link().is_some();
        let late = !linked
            && (conn.started.elapsed() >= hello_within || conn.proved.elapsed() >= code_within);
        // A key that proved and then presented nothing is a refusal from its address like a
        // refused code, so a client cannot hold the places for a key without a link for free.
        if late
            && !conn.closed()
            && !conn.refused.load(Ordering::SeqCst)
            && !conn.bind_started.load(Ordering::SeqCst)
        {
            context.refuse("a key without a link", "no code within the time", true);
        }
        if conn.refused.load(Ordering::SeqCst) {
            refused_since.get_or_insert_with(Instant::now);
        }
        // The refusal reaches the relay before the link is closed on it.
        let refused = refused_since.is_some_and(|at| at.elapsed() >= REFUSAL_GRACE);
        let lapsed = linked
            && checked.elapsed() >= RECHECK
            && conn.link().is_some_and(|link| {
                !context.still_standing(&link.link_id, conn.tools.load(Ordering::SeqCst))
            });
        if linked && checked.elapsed() >= RECHECK {
            checked = Instant::now();
        }
        if conn.closed() || late || refused || lapsed {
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
}

fn prepare(gateway: &Gateway) -> Result<Served, ApiError> {
    Ok(Served {
        links: gateway
            .agent_links
            .clone()
            .ok_or_else(ApiError::unavailable)?,
        registry: gateway.registry.clone().ok_or_else(ApiError::unavailable)?,
    })
}

/// The person asking, signed in.
pub(super) async fn signed_in(
    gateway: &Gateway,
    headers: &HeaderMap,
) -> Result<ai6::Person, ApiError> {
    resolve_signed_in(gateway, bearer(headers)?).await
}

/// The person asking, signed in and holding [`ACTION`]: linking needs it, cutting off does not.
pub(super) async fn permitted(
    gateway: &Gateway,
    headers: &HeaderMap,
) -> Result<ai6::Person, ApiError> {
    let person = signed_in(gateway, headers).await?;
    authorize_resource_action(gateway, person.clone(), RESOURCE.to_owned(), ACTION).await?;
    Ok(person)
}

/// Whether `person` manages accounts, which lets them see and revoke anyone's links.
async fn administers(gateway: &Gateway, person: &ai6::Person) -> bool {
    authorize_resource_action(
        gateway,
        person.clone(),
        ai6::CONFIG_ACCOUNTS.to_owned(),
        "account.manage",
    )
    .await
    .is_ok()
}

pub(super) async fn filed(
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

/// One link as the routes show it.
#[derive(Serialize)]
struct LinkView<'a> {
    tools: bool,
    link_id: &'a str,
    person_id: &'a str,
    label: &'a str,
    peer_id: &'a str,
    created_at: f64,
    pending: bool,
    confirmed_at: Option<f64>,
    last_seen: Option<f64>,
    revoked_at: Option<f64>,
    connected: bool,
}

fn link_json(link: &AgentLinkRecord, connected: bool, tools: bool) -> LinkView<'_> {
    LinkView {
        tools,
        link_id: &link.link_id,
        person_id: &link.person_id,
        label: &link.label,
        peer_id: &link.peer_id,
        created_at: link.created_at,
        pending: link.pending(),
        confirmed_at: link.confirmed_at,
        last_seen: link.last_seen,
        revoked_at: link.revoked_at,
        connected: !link.revoked() && connected,
    }
}

/// What the code route answers: the code, once, and the gateway's key.
fn created_body<P: Serialize>(code: &str, expires_at: f64, gateway_peer_id: P) -> impl Serialize {
    #[derive(Serialize)]
    struct Created<'a, P> {
        code: &'a str,
        expires_at: f64,
        gateway_peer_id: P,
    }
    Created {
        code,
        expires_at,
        gateway_peer_id,
    }
}

/// What the revoke route answers.
fn revoked_body<N: Serialize>(link_id: &str, tokens_withdrawn: N, audited: bool) -> impl Serialize {
    #[derive(Serialize)]
    struct Revoked<'a, N> {
        revoked: bool,
        link_id: &'a str,
        tokens_withdrawn: N,
        audited: bool,
    }
    Revoked {
        revoked: true,
        link_id,
        tokens_withdrawn,
        audited,
    }
}

/// What the list route answers.
#[derive(Serialize)]
struct LinkList<'a> {
    links: Vec<LinkView<'a>>,
}

/// `POST /v1/user/assistant/agent-links`: a one-time code that binds a relay to the person.
/// Needs `assistant.own_agent` on `config:assistant`. The code is returned once and kept in the
/// Registry as a digest; asking again replaces it.
pub(crate) async fn create(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let person = permitted(&gateway, &headers).await?;
    let assistant = gateway.assistant().ok_or_else(ApiError::unavailable)?;
    let settings = assistant.config().own_agent.clone();
    let served = prepare(&gateway)?;
    let registry = served.registry.clone();
    let owner = person.id.clone();
    let (at_now, lapse) = (now(), served.registry.limits().agent_links.pending_ttl);
    let standing = tokio::task::spawn_blocking(move || registry.agent_links(Some(&owner)))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?
        .iter()
        .filter(|link| !link.revoked() && !link.lapsed(at_now, lapse))
        .count();
    if !settings.links_per_person.allows(standing + 1) {
        return Err(ApiError::refused(
            StatusCode::CONFLICT,
            format!(
                "you hold {standing} links to your own agents, and [assistant.own_agent] \
                 links_per_person allows {}; revoke one first",
                settings.links_per_person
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
    let mut bytes = [0_u8; 24];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| ApiError::internal())?;
    let code = URL_SAFE_NO_PAD.encode(bytes);
    let (at, ttl) = (now(), settings.code_ttl.0);
    let (registry, owner, held) = (served.registry.clone(), person.id.clone(), digest(&code));
    tokio::task::spawn_blocking(move || {
        registry.put_agent_link_code(&held, &owner, at + ttl.as_secs_f64(), at)
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::internal())?;
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Json(created_body(
            &code,
            at + ttl.as_secs_f64(),
            served.links.peer_id(),
        )),
    )
        .into_response())
}

/// What `GET /v1/user/assistant/agent-links` may be asked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListQuery {
    /// Another person's links; needs `account.manage` on `config:accounts`.
    person_id: Option<String>,
    /// Everyone's; the same.
    all: Option<bool>,
}

/// `GET /v1/user/assistant/agent-links`: the person's own links, oldest first, revoked ones
/// included, whether or not they still hold `assistant.own_agent`. `?person_id=ID` and `?all=true`
/// name others', which needs `account.manage` on `config:accounts` and is audited.
pub(crate) async fn list(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Response, ApiError> {
    let person = signed_in(&gateway, &headers).await?;
    let served = prepare(&gateway)?;
    let whose = match (&query.person_id, query.all) {
        (None, None | Some(false)) => Some(person.id.clone()),
        (Some(other), None | Some(false)) if *other == person.id => Some(person.id.clone()),
        (Some(other), None | Some(false)) => Some(other.clone()),
        (None, Some(true)) => None,
        (Some(_), Some(true)) => return Err(ApiError::bad_request()),
    };
    if whose.as_deref() != Some(person.id.as_str()) {
        if !administers(&gateway, &person).await {
            return Err(ApiError::forbidden());
        }
        filed(
            &gateway,
            &person,
            "moneypenny.own_agent.listed",
            whose.as_deref().unwrap_or("everyone"),
        )
        .await?;
    }
    let registry = served.registry.clone();
    let links = tokio::task::spawn_blocking(move || registry.agent_links(whose.as_deref()))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    let links: Vec<_> = links
        .iter()
        .map(|link| {
            link_json(
                link,
                served.links.connected(&link.link_id),
                served.links.tools(&link.link_id),
            )
        })
        .collect();
    Ok(([(CACHE_CONTROL, "no-store")], Json(LinkList { links })).into_response())
}

/// `DELETE /v1/user/assistant/agent-links/{id}`: revokes a link. The record is revoked, the link
/// closed and the tool tokens given to its agent withdrawn before this answers; the audit record
/// follows, and a failure to write it is reported in the answer and does not undo the revoke. A
/// person revokes their own whether or not they still hold `assistant.own_agent`, and a holder of
/// `account.manage` on `config:accounts` anyone's; another person's link is `404` to the rest.
pub(crate) async fn revoke(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let person = signed_in(&gateway, &headers).await?;
    let served = prepare(&gateway)?;
    let (registry, wanted) = (served.registry.clone(), id.clone());
    let link = tokio::task::spawn_blocking(move || registry.agent_link(&wanted))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::not_found())?
        .ok_or_else(ApiError::not_found)?;
    let by_admin = link.person_id != person.id;
    if by_admin && !administers(&gateway, &person).await {
        return Err(ApiError::not_found());
    }
    let (registry, revoked) = (served.registry.clone(), id.clone());
    let revoked = tokio::task::spawn_blocking(move || registry.revoke_agent_link(&revoked, now()))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?
        .ok_or_else(ApiError::not_found)?;
    served.links.close_link(&id);
    let withdrawn = gateway.assistant.as_ref().map_or(0, |assistant| {
        let count = assistant.withdraw_link_tokens(&id);
        super::own_agent::on_link_disconnected(assistant, &id);
        count
    });
    let audited = filed(
        &gateway,
        &person,
        "moneypenny.own_agent.revoked",
        &format!(
            "{} {}{}",
            revoked.link_id,
            revoked.peer_id,
            if by_admin {
                format!(" of {}", revoked.person_id)
            } else {
                String::new()
            }
        ),
    )
    .await
    .is_ok();
    if !audited {
        tracing::error!("the revoke of agent link {id} could not be audited; it stands");
    }
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Json(revoked_body(&id, withdrawn, audited)),
    )
        .into_response())
}

/// `POST /v1/user/assistant/agent-links/{id}/confirm`: the person confirms a pending link of
/// their own, which until then connects and is given no tools. Needs `assistant.own_agent` on
/// `config:assistant`; another person's link is `404`, and a revoked one `409`.
pub(crate) async fn confirm(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let person = permitted(&gateway, &headers).await?;
    let served = prepare(&gateway)?;
    let (registry, wanted) = (served.registry.clone(), id.clone());
    let link = tokio::task::spawn_blocking(move || registry.agent_link(&wanted))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::not_found())?
        .filter(|link| link.person_id == person.id)
        .ok_or_else(ApiError::not_found)?;
    if link.revoked() {
        return Err(ApiError::refused(
            StatusCode::CONFLICT,
            "that link was revoked".to_owned(),
        ));
    }
    let lapse = served.registry.limits().agent_links.pending_ttl;
    if link.lapsed(now(), lapse) {
        return Err(ApiError::refused(
            StatusCode::CONFLICT,
            "that link was not confirmed in time; ask for a new code".to_owned(),
        ));
    }
    filed(
        &gateway,
        &person,
        "moneypenny.own_agent.confirmed",
        &format!("{} {}", link.link_id, link.peer_id),
    )
    .await?;
    let (registry, confirmed) = (served.registry.clone(), id.clone());
    let link = tokio::task::spawn_blocking(move || registry.confirm_agent_link(&confirmed, now()))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?
        .ok_or_else(ApiError::not_found)?;
    if link.pending() {
        // It lapsed or was revoked between the check and the write.
        return Err(ApiError::refused(
            StatusCode::CONFLICT,
            "that link was not confirmed in time; ask for a new code".to_owned(),
        ));
    }
    // Close any live pending connection so its relay redials and opens its stream with `CLAIM_TOOLS`.
    served.links.close_link(&id);
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Json(link_json(
            &link,
            served.links.connected(&id),
            served.links.tools(&id),
        )),
    )
        .into_response())
}

fn busy(wait: Duration) -> Response {
    let mut busy = ApiError::refused(
        StatusCode::TOO_MANY_REQUESTS,
        "too many links are being set up from here; try again shortly".to_owned(),
    )
    .into_response();
    if let Ok(seconds) = HeaderValue::from_str(&wait.as_secs().max(1).to_string()) {
        busy.headers_mut().insert(RETRY_AFTER, seconds);
    }
    busy
}

/// `GET /v1/assistant/agent-link`: the relay's WebSocket. It carries a link whose peers prove
/// their keys in-band; there is no bearer, and the proof is the credential. A key with a link of a
/// person who still holds `assistant.own_agent` is admitted; any other may present one code.
///
/// What an address may hold open is counted before anything is read from the Registry or the
/// roster, a socket costs no thread until it has sent its first message, and the link's loop runs
/// on a thread of its own and not on the pool the Registry routes share.
pub(crate) async fn socket(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    connection: Option<Extension<axum::extract::ConnectInfo<SocketAddr>>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let started = Instant::now();
    let Some(assistant) = gateway.assistant() else {
        return ApiError::unavailable().into_response();
    };
    let (Some(links), Some(registry), Some(access)) = (
        gateway.agent_links.clone(),
        gateway.registry.clone(),
        gateway.access.clone(),
    ) else {
        return ApiError::unavailable().into_response();
    };
    let settings = assistant.config().own_agent.clone();
    let address = connection.map(|Extension(axum::extract::ConnectInfo(address))| address);
    let source = gateway.login_guard().source(&headers, address);
    let Some(proving) = links.take_socket(source, settings.sockets_per_address, settings.sockets)
    else {
        return busy(Duration::from_secs(5));
    };
    let context = Arc::new(Context {
        links,
        registry,
        authority: Authority {
            directory: access.directory.clone(),
            authorizer: access.authorizer(),
        },
        assistant,
        audit_bytes: gateway_limits(&gateway).audit_target_bytes.or_max(),
        settings,
        source,
        refusals: gateway.resume_guard(),
    });
    let record = context
        .links
        .proof
        .method()
        .record_length(context.max_message());
    upgrade
        .max_message_size(record.saturating_add(SOCKET_SLACK))
        .on_upgrade(move |websocket| async move {
            let channel = SocketChannel::new(
                websocket,
                record.saturating_mul(2).saturating_add(SOCKET_SLACK),
            );
            let within = context
                .settings
                .proof_timeout
                .0
                .min(context.settings.hello_timeout.0);
            // A socket that says nothing costs a task, not a thread.
            if !channel.first_message(within).await {
                channel.close();
                return;
            }
            let spawned = std::thread::Builder::new()
                .name("own-agent-link".to_owned())
                .spawn(move || run(&channel, &context, proving, started));
            if spawned.is_err() {
                tracing::error!("an own-agent link could not start its thread");
            }
        })
}

#[cfg(test)]
mod bodies {
    use super::*;

    #[test]
    fn the_link_routes_answer_in_their_recorded_form() {
        let mut link = AgentLinkRecord::new("l1", "p1", "my \"relay\"", "sha256:ab", 10.5);
        let mut lines = Vec::new();
        for (connected, tools) in [(true, false), (false, true)] {
            lines.push(serde_json::to_string(&link_json(&link, connected, tools)).unwrap());
        }
        link.confirmed_at = Some(11.0);
        link.last_seen = Some(12.25);
        lines.push(serde_json::to_string(&link_json(&link, true, true)).unwrap());
        link.revoked_at = Some(13.0);
        lines.push(serde_json::to_string(&link_json(&link, true, true)).unwrap());
        let listed = LinkList {
            links: vec![link_json(&link, false, false)],
        };
        lines.push(serde_json::to_string(&listed).unwrap());
        lines.push(serde_json::to_string(&created_body("c0de", 99.5, "sha256:cd")).unwrap());
        lines.push(serde_json::to_string(&revoked_body("l1", 3_usize, true)).unwrap());
        assert_eq!(
            lines,
            [
                r#"{"tools":false,"link_id":"l1","person_id":"p1","label":"my \"relay\"","peer_id":"sha256:ab","created_at":10.5,"pending":true,"confirmed_at":null,"last_seen":null,"revoked_at":null,"connected":true}"#,
                r#"{"tools":true,"link_id":"l1","person_id":"p1","label":"my \"relay\"","peer_id":"sha256:ab","created_at":10.5,"pending":true,"confirmed_at":null,"last_seen":null,"revoked_at":null,"connected":false}"#,
                r#"{"tools":true,"link_id":"l1","person_id":"p1","label":"my \"relay\"","peer_id":"sha256:ab","created_at":10.5,"pending":false,"confirmed_at":11.0,"last_seen":12.25,"revoked_at":null,"connected":true}"#,
                r#"{"tools":true,"link_id":"l1","person_id":"p1","label":"my \"relay\"","peer_id":"sha256:ab","created_at":10.5,"pending":false,"confirmed_at":11.0,"last_seen":12.25,"revoked_at":13.0,"connected":false}"#,
                r#"{"links":[{"tools":false,"link_id":"l1","person_id":"p1","label":"my \"relay\"","peer_id":"sha256:ab","created_at":10.5,"pending":false,"confirmed_at":11.0,"last_seen":12.25,"revoked_at":13.0,"connected":false}]}"#,
                r#"{"code":"c0de","expires_at":99.5,"gateway_peer_id":"sha256:cd"}"#,
                r#"{"revoked":true,"link_id":"l1","tokens_withdrawn":3,"audited":true}"#,
            ]
        );
    }
}

#[cfg(test)]
mod addresses {
    use super::*;

    fn v6(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn an_ipv6_address_is_counted_by_its_48_and_an_ipv4_one_by_itself() {
        assert_eq!(
            network(v6("2001:db8:1:1::5")),
            network(v6("2001:db8:1:ffff::9")),
            "two /64s of one /48 are one source"
        );
        assert_ne!(
            network(v6("2001:db8:1::5")),
            network(v6("2001:db8:2::5")),
            "another /48 is another source"
        );
        let v4: IpAddr = "192.0.2.7".parse().unwrap();
        assert_eq!(network(v4), v4);
    }

    #[test]
    fn the_places_of_one_48_are_shared_by_every_address_in_it() {
        let directory = tempfile::tempdir().unwrap();
        let links = Arc::new(Links::open(&directory.path().join("identity")).unwrap());
        let one = Limit::at(1);
        let all = Limit::at(100);
        let first = links.take_unlinked(v6("2001:db8:1:1::1"), all, one);
        assert!(first.is_some());
        assert!(
            links
                .take_unlinked(v6("2001:db8:1:2::1"), all, one)
                .is_none(),
            "another /64 of the same /48 has no place of its own"
        );
        assert!(
            links
                .take_unlinked(v6("2001:db8:2:1::1"), all, one)
                .is_some(),
            "another /48 does"
        );
        let socket = links.take_socket(v6("2001:db8:1:1::1"), one, all);
        assert!(socket.is_some());
        assert!(links.take_socket(v6("2001:db8:1:9::1"), one, all).is_none());
        drop(first);
        assert!(
            links
                .take_unlinked(v6("2001:db8:1:3::1"), all, one)
                .is_some(),
            "a place given back is free again"
        );
    }
}

#[cfg(test)]
mod key_file {
    use super::*;

    #[test]
    fn the_link_key_is_written_for_its_owner_alone_and_opens_again() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested").join("identity");
        let made = Links::open(&path).unwrap();
        assert!(
            ai6::private_file::is_owner_only(&path).unwrap(),
            "the link key is open to others"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let again = Links::open(&path).unwrap();
        assert_eq!(again.peer_id(), made.peer_id());
    }
}
