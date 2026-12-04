// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! How two Stations come to pin each other without an operator copying a fingerprint: the
//! pairing modes of the shared `coqui-peer-tls` crate (invitation, device flow, and a PIN when it
//! is turned on) on the listener a Station opens for other Stations.
//!
//! One port serves two ALPN protocols. [`STATION_ALPN`]
//! is strict: only a peer whose certificate this Station has accepted completes the handshake
//! (one that has not is recorded as waiting). The pairing ALPN admits a certificate nobody trusts
//! yet and carries only the pairing exchange; what it ends with is a certificate accepted in the
//! trust store, on both sides.
//!
//! Nothing here decides who may join. An invitation is a secret an operator made and handed over
//! by a channel of their own; the device flow and the PIN wait for the operator at the
//! [`PairingDesk`], through the Station's `/internal/pairing` routes.

use std::collections::BTreeSet;
use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use coqui_peer_tls::asynch::{
    accept_with, announce, dial, pair_dial, pair_respond, receive_announcement,
};
use coqui_peer_tls::pair::{
    Mode, PairRefusal, Pairing, PairingCode, PairingDesk, PairingError, PairingOptions,
    PendingDevice, Pin, PinRole, Shown,
};
use coqui_peer_tls::{
    Clock, Identity, PAIR_ALPN, PairConfig, PeerError, PeerId, PeerIdentity, Policy,
    ResponderTrust, RotationEvent, RotationOptions, TrustStore,
};
use rustls::ServerConfig;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};

use crate::directorates::registry::backend::RegistryBackend;
use crate::directorates::registry::store::AuditRecord;
use crate::station::identity::{self, InvitationOptions, STATION_ALPN};
use crate::station::limits::PeerLimits;
use crate::station::pairing_wire::{
    PairingDevice, PairingOptionsSummary, PairingPinSummary, PairingShownPin, PairingSlotSummary,
    PairingStatus,
};

/// What a Station says on a connection that completed `ai6-station/1`: the protocol name and a
/// newline. Nothing else is carried yet; the handshake is the point, both ends having pinned
/// each other.
pub const STATION_HELLO: &[u8] = b"ai6-station/1\n";

/// The scheme of an invitation link.
const LINK_SCHEME: &str = "ai6-join:";

/// What a joiner is given to come in: the inviter, and the secret of an invitation when there
/// is one, written `ai6-join:sha256:HEX/BASE32SECRET`, optionally followed by `@HOST:PORT`. With no
/// secret it asks the inviter's operator to approve it (the device flow). The address is a hint
/// for where to dial and never says who answers: the inviter's id does.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinLink {
    /// The Station that made the link; a joiner pins it before it sends anything.
    pub inviter: PeerId,
    /// The invitation's secret, or none for the device flow.
    pub secret: Option<[u8; 32]>,
    /// Where the inviter listens, as the maker of the link knows it.
    pub address: Option<String>,
}

impl fmt::Debug for JoinLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JoinLink")
            .field("inviter", &self.inviter)
            .field("secret", &self.secret.map(|_| "[REDACTED]"))
            .field("address", &self.address)
            .finish()
    }
}

impl fmt::Display for JoinLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{LINK_SCHEME}{}", self.inviter)?;
        if let Some(secret) = &self.secret {
            write!(formatter, "/{}", base32(secret))?;
        }
        if let Some(address) = &self.address {
            write!(formatter, "@{address}")?;
        }
        Ok(())
    }
}

impl JoinLink {
    /// The link `text` is.
    ///
    /// # Errors
    ///
    /// What is wrong with it, in words that never repeat the secret.
    pub fn parse(text: &str) -> Result<Self, String> {
        let body = text
            .trim()
            .strip_prefix(LINK_SCHEME)
            .ok_or_else(|| format!("a join link starts {LINK_SCHEME}"))?;
        let (body, address) = match body.split_once('@') {
            Some((body, address)) if !address.is_empty() => (body, Some(address.to_owned())),
            Some(_) => return Err("the link's address is empty".to_owned()),
            None => (body, None),
        };
        let (inviter, secret) = match body.split_once('/') {
            Some((inviter, secret)) => (inviter, Some(secret)),
            None => (body, None),
        };
        let inviter = inviter
            .parse::<PeerId>()
            .map_err(|_| "the link names no Station id".to_owned())?;
        let secret = secret
            .map(|text| {
                unbase32(text)
                    .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                    .ok_or_else(|| "the link's secret is not a secret".to_owned())
            })
            .transpose()?;
        Ok(Self {
            inviter,
            secret,
            address,
        })
    }
}

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// RFC 4648 base32 without padding.
fn base32(bytes: &[u8]) -> String {
    let mut out = String::new();
    let (mut bits, mut held) = (0u32, 0u32);
    for byte in bytes {
        bits = (bits << 8) | u32::from(*byte);
        held += 8;
        while held >= 5 {
            held -= 5;
            out.push(char::from(BASE32[((bits >> held) & 31) as usize]));
        }
    }
    if held > 0 {
        out.push(char::from(BASE32[((bits << (5 - held)) & 31) as usize]));
    }
    out
}

fn unbase32(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut bits, mut held) = (0u32, 0u32);
    for character in text.bytes() {
        let value = BASE32
            .iter()
            .position(|known| *known == character.to_ascii_uppercase())?;
        bits = (bits << 5) | u32::try_from(value).ok()?;
        held += 5;
        if held >= 8 {
            held -= 8;
            out.push(u8::try_from((bits >> held) & 0xff).ok()?);
        }
    }
    // The bits left over are padding and must be zero.
    (bits & ((1 << held) - 1) == 0).then_some(out)
}

/// Why a Station could not pair or reach a peer, in words that name no secret.
#[derive(Debug)]
pub struct PairFailure(String);

impl fmt::Display for PairFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for PairFailure {}

impl From<PeerError> for PairFailure {
    fn from(error: PeerError) -> Self {
        Self(match error.pair_refusal() {
            Some(refusal) => refusal_words(refusal).to_owned(),
            None => error.to_string(),
        })
    }
}

fn refusal_words(refusal: PairRefusal) -> &'static str {
    match refusal {
        PairRefusal::WrongCode => "refused: the secret, PIN or code is not the one it holds",
        PairRefusal::Expired => "refused: it expired",
        PairRefusal::Exhausted => "refused: the PIN has no tries left; ask for a new one",
        PairRefusal::Throttled => "refused: too many tries from here; wait and try again",
        PairRefusal::Denied => "refused: the operator denied it",
        PairRefusal::Disabled => "refused: that way of pairing is turned off on that Station",
        _ => "refused",
    }
}

fn io_failure(error: std::io::Error) -> PairFailure {
    PairFailure(error.to_string())
}

/// The pairing configuration both sides use under `policy`.
fn pair_config(policy: &Policy, timeout: Option<Duration>) -> PairConfig {
    let mut config = PairConfig::default();
    config.policy = policy.clone();
    config.timeout = timeout;
    config
}

/// How long a joiner waits for the whole exchange, the operator's approval included.
const JOIN_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// What a joiner learned from pairing: the Station it now pins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Joined {
    /// The Station accepted in the joiner's store.
    pub peer: PeerId,
    /// How it came in.
    pub mode: &'static str,
}

fn mode_word(mode: Mode) -> &'static str {
    match mode {
        Mode::Invitation => "invitation",
        Mode::Pin => "PIN",
        Mode::Device => "device flow",
        _ => "pairing",
    }
}

/// Joins the Station at `address` with `link`: by its invitation when the link holds a secret, by
/// the device flow when it holds none. The inviter's certificate must be the one the link names
/// (it is pinned before anything is sent), and it is accepted in `store` when the pairing ends.
/// `show` is told what to show the person at this end (the device flow's code) as soon as there
/// is one, before the wait for the operator at the other end.
///
/// # Errors
///
/// Why it was refused or could not be reached.
pub async fn join(
    identity: &Identity,
    store: &TrustStore,
    policy: &Policy,
    link: &JoinLink,
    address: &str,
    label: &str,
    show: impl FnOnce(&str),
) -> Result<Joined, PairFailure> {
    let pairing = match link.secret {
        Some(secret) => Pairing::invitation(link.inviter, secret),
        None => Pairing::device(label),
    };
    let responder = ResponderTrust::pinned(link.inviter);
    dial_pairing(identity, store, policy, address, pairing, &responder, show).await
}

/// Joins the Station at `address` with the PIN it shows (`ai6 peer pin` there). The PIN
/// authenticates the Station, so no certificate is named beforehand.
///
/// # Errors
///
/// Why it was refused or could not be reached.
pub async fn join_with_pin(
    identity: &Identity,
    store: &TrustStore,
    policy: &Policy,
    address: &str,
    pin: &str,
) -> Result<Joined, PairFailure> {
    let pin = Pin::parse(&PairingOptions::default().pin_alphabet, pin)
        .map_err(|_| PairFailure("that is not a PIN".to_owned()))?;
    dial_pairing(
        identity,
        store,
        policy,
        address,
        Pairing::pin(pin, PinRole::Typed),
        &ResponderTrust::Unverified,
        |_| {},
    )
    .await
}

async fn dial_pairing(
    identity: &Identity,
    store: &TrustStore,
    policy: &Policy,
    address: &str,
    pairing: Pairing,
    responder: &ResponderTrust,
    show: impl FnOnce(&str),
) -> Result<Joined, PairFailure> {
    let stream = TcpStream::connect(address).await.map_err(io_failure)?;
    let mode = mode_word(pairing.mode());
    let config = pair_config(policy, Some(JOIN_TIMEOUT));
    let dialed = pair_dial(stream, identity, pairing, responder, &config).await?;
    if let Some(shown) = dialed.shown() {
        match shown {
            Shown::UserCode { code, .. } => show(code.as_str()),
            Shown::Pin(code) => show(code.pin.as_str()),
            _ => {}
        }
    }
    let paired = dialed.finish(store).await?;
    Ok(Joined {
        peer: paired.peer.id(),
        mode,
    })
}

/// Connects to the Station at `address` over `ai6-station/1`, pinning `peer`, and returns what it
/// says. A peer that has not accepted this Station's certificate refuses the handshake.
///
/// # Errors
///
/// Why it could not be reached or refused the handshake.
pub async fn greet(
    identity: &Identity,
    peer: &PeerId,
    policy: &Policy,
    address: &str,
) -> Result<String, PairFailure> {
    let built = identity::client_config(identity, peer, policy)
        .map_err(|error| PairFailure(error.to_string()))?;
    let stream = TcpStream::connect(address).await.map_err(io_failure)?;
    let (mut tls, _) = dial(Arc::new(built.config), stream).await?;
    let said = read_hello(&mut tls, Duration::from_secs(10)).await?;
    // Nothing to hand over: closing our side tells the Station to stop waiting for us.
    let _ = tls.shutdown().await;
    let _ = tokio::time::timeout(
        Duration::from_secs(10),
        (&mut tls).take(4096).read_to_end(&mut Vec::new()),
    )
    .await;
    Ok(said)
}

async fn read_hello<S: tokio::io::AsyncRead + Unpin>(
    tls: &mut S,
    wait: Duration,
) -> Result<String, PairFailure> {
    let mut said = vec![0_u8; STATION_HELLO.len()];
    tokio::time::timeout(wait, tls.read_exact(&mut said))
        .await
        .map_err(|_| PairFailure("the Station said nothing".to_owned()))?
        .map_err(io_failure)?;
    if said != STATION_HELLO {
        return Err(PairFailure(
            "that is not an ai6-station/1 Station".to_owned(),
        ));
    }
    Ok(String::from_utf8_lossy(&said).trim().to_owned())
}

/// What a Station learned from a [`visit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visit {
    /// What the Station said: the protocol name.
    pub hello: String,
    /// The certificate the Station presented: the one named, or the one that replaced it.
    pub presented: PeerId,
    /// The successor certificate the Station announced over this connection, now pending in the
    /// store.
    pub announced: Option<PeerId>,
}

/// Connects to the Station at `address` over `ai6-station/1`, presenting `identity`, and accepts
/// it as the Station `wanted` or the certificate `store` promoted in its place. When
/// `successor` is given, it is announced over the connection (it must be the certificate the
/// peer will see next, and `identity` must be the one the peer has accepted); a successor the
/// Station announces is recorded in `store`.
///
/// # Errors
///
/// Why it could not be reached, refused the handshake, or is not the Station named.
pub async fn visit(
    identity: &Identity,
    store: &TrustStore,
    wanted: &PeerId,
    policy: &Policy,
    address: &str,
    successor: Option<&Identity>,
    wait: Duration,
) -> Result<Visit, PairFailure> {
    let built = identity::client_config_for_peers(identity, store, policy)
        .map_err(|error| PairFailure(error.to_string()))?;
    let stream = TcpStream::connect(address).await.map_err(io_failure)?;
    let (mut tls, peer) = tokio::time::timeout(wait, dial(Arc::new(built.config), stream))
        .await
        .map_err(|_| PairFailure("the Station did not finish the handshake".to_owned()))??;
    if !identity::is_or_succeeds(store, wanted, &peer.fingerprint) {
        return Err(PairFailure(
            "the Station answering is not the one named, nor its successor".to_owned(),
        ));
    }
    let hello = read_hello(&mut tls, wait).await?;
    if let Some(successor) = successor {
        announce(&mut tls, successor).await?;
    }
    let _ = tls.shutdown().await;
    let announced = match tokio::time::timeout(wait, receive_announcement(&mut tls, store, &peer))
        .await
    {
        Ok(Ok(next)) => Some(next),
        Ok(Err(PeerError::Io(error))) if error.kind() == std::io::ErrorKind::UnexpectedEof => None,
        Ok(Err(error)) => {
            eprintln!("ai6: the successor {address} announced was refused: {error}");
            None
        }
        Err(_) => None,
    };
    Ok(Visit {
        hello,
        presented: peer.fingerprint,
        announced,
    })
}

fn pairing_options(limits: &PeerLimits) -> Result<PairingOptions, String> {
    if limits.max_connections == 0 {
        return Err("station.peers.max_connections: at least 1".to_owned());
    }
    if limits.handshake_timeout.0.is_zero() {
        return Err("station.peers.handshake_timeout: seconds past 0".to_owned());
    }
    if limits.pin_ttl.get() == Some(Duration::ZERO) {
        return Err("station.peers.pin_ttl: seconds past 0, or \"none\"".to_owned());
    }
    if limits.device_ttl.get() == Some(Duration::ZERO) {
        return Err("station.peers.device_ttl: seconds past 0, or \"none\"".to_owned());
    }
    let mut options = PairingOptions::default();
    options.invitation = limits.invitation;
    options.device = limits.device;
    options.pin = limits.pin;
    options.pin_shown = limits.pin;
    options.pin_ttl = limits.pin_ttl.get();
    options.device_ttl = limits.device_ttl.get();
    options.pin_attempts = limits.pin_attempts;
    options
        .check()
        .map_err(|error| format!("station.peers: {error}"))?;
    Ok(options)
}

fn unix_secs(time: SystemTime) -> f64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64())
}

pub(crate) fn pairing_error(error: &PairingError) -> (u16, String) {
    match error {
        PairingError::Refused(PairRefusal::Throttled) => {
            (429, "too many wrong codes; wait and try again".to_owned())
        }
        PairingError::Refused(PairRefusal::Expired) => (410, "that code expired".to_owned()),
        PairingError::Refused(_) => (404, "no Station is waiting with that code".to_owned()),
        PairingError::Local(_) => (400, "that is not a code".to_owned()),
        _ => (500, "pairing failed".to_owned()),
    }
}

fn device_wire(station_id: &str, device: &PendingDevice) -> PairingDevice {
    PairingDevice {
        station_id: station_id.to_owned(),
        id: device.peer.to_string(),
        source: device.source.map(|source| source.to_string()),
        label: device.label.clone(),
        expires: unix_secs(device.expires),
    }
}

struct PeerState {
    desk: PairingDesk,
    limits: PeerLimits,
    options: PairingOptions,
}

/// A Station's listener for other Stations, and the desk its pairing waits at.
pub struct PeerService {
    dir: PathBuf,
    identity: RwLock<Identity>,
    store: RwLock<TrustStore>,
    clock: Clock,
    policy: Policy,
    listen: SocketAddr,
    bound_listen: RwLock<Option<SocketAddr>>,
    state: RwLock<PeerState>,
    generation: watch::Sender<u64>,
    restarts: AtomicU64,
    rotation: Mutex<RotationState>,
}

/// What this Station knows of its own rotation: the successor it made, and the peers that have it.
#[derive(Default)]
struct RotationState {
    next: Option<Identity>,
    /// The peers (by the certificate this Station accepted them under) known to have the
    /// successor: they promoted it, or were handed it over a connection they opened.
    ready: BTreeSet<PeerId>,
    /// What happened to this Station's own certificate, not yet in the audit trail.
    own: Vec<OwnRotation>,
    /// What replaced trust stores reported before they were replaced.
    peers: Vec<RotationEvent>,
}

/// A change of this Station's own certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnRotation {
    Made { new: PeerId },
    Switched { old: PeerId, new: PeerId },
}

/// Where a rotation stands after [`PeerService::rotate_once`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RotationStep {
    /// The certificate is not due and no successor is waiting.
    Idle,
    /// A successor exists; this many Stations that accepted this one do not have it yet.
    Waiting {
        /// How many peers are left to reach or to promote it.
        peers: usize,
    },
    /// Every peer had it, and this Station now presents the successor.
    Switched {
        /// The certificate this Station presents from now on.
        id: PeerId,
    },
}

fn rotation_options(limits: &PeerLimits) -> RotationOptions {
    let mut options = RotationOptions::default();
    options.retire_after = limits.retire_after.0;
    options.require_approval = limits.require_approval;
    options
}

impl fmt::Debug for PeerService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PeerService")
            .field("listen", &self.listen)
            .finish_non_exhaustive()
    }
}

impl PeerService {
    /// Opens the Station's identity and peers in `dir`, and the desk `limits` describe, or `None`
    /// when `listen` is `None`.
    ///
    /// # Errors
    ///
    /// The identity, the store or the limits cannot be used.
    pub fn open(
        dir: &Path,
        listen: Option<SocketAddr>,
        policy: &Policy,
        limits: &PeerLimits,
    ) -> Result<Option<Arc<Self>>, String> {
        Self::open_with_clock(dir, listen, policy, limits, Clock::system())
    }

    /// [`Self::open`] with the clock the trust store times a successor's retirement by.
    ///
    /// # Errors
    ///
    /// As [`Self::open`].
    pub fn open_with_clock(
        dir: &Path,
        listen: Option<SocketAddr>,
        policy: &Policy,
        limits: &PeerLimits,
        clock: Clock,
    ) -> Result<Option<Arc<Self>>, String> {
        let Some(listen) = listen else {
            return Ok(None);
        };
        let identity = identity::open_identity(dir).map_err(|error| error.to_string())?;
        let next = identity::pending_successor(dir).map_err(|error| error.to_string())?;
        let store =
            identity::open_peers_rotating(dir, policy, rotation_options(limits), clock.clone())
                .map_err(|error| error.to_string())?;
        let options = pairing_options(limits)?;
        let desk = PairingDesk::builder()
            .random(coqui_peer_tls::random())
            .options(options.clone())
            .build()
            .map_err(|error| format!("station.peers: {error}"))?;
        let (generation, _) = watch::channel(0_u64);
        Ok(Some(Arc::new(Self {
            dir: dir.to_owned(),
            identity: RwLock::new(identity),
            store: RwLock::new(store),
            clock,
            policy: policy.clone(),
            listen,
            bound_listen: RwLock::new(None),
            state: RwLock::new(PeerState {
                desk,
                limits: limits.clone(),
                options,
            }),
            generation,
            restarts: AtomicU64::new(0),
            rotation: Mutex::new(RotationState {
                next,
                ..RotationState::default()
            }),
        })))
    }

    /// The desk a person at this Station decides at.
    pub fn desk(&self) -> PairingDesk {
        self.state
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .desk
            .clone()
    }

    /// The pairing and listener limits in force.
    pub fn limits(&self) -> PeerLimits {
        self.state
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .limits
            .clone()
    }

    /// How many times the listener restarted for updated pairing settings.
    pub fn restarts(&self) -> u64 {
        self.restarts.load(Ordering::Acquire)
    }

    /// Applies `limits` live; returns whether the listener loop was asked to restart (`true` when
    /// any pairing option or `max_connections` changed, `false` when nothing changed or only
    /// `handshake_timeout` changed).
    ///
    /// # Errors
    ///
    /// `limits` are refused by validation or by the pairing library.
    pub fn apply(&self, limits: &PeerLimits) -> Result<bool, String> {
        let next_options = pairing_options(limits)?;
        let mut state = self.state.write().unwrap_or_else(PoisonError::into_inner);
        if &state.limits == limits {
            return Ok(false);
        }
        let options_changed = state.options != next_options;
        let connections_changed = state.limits.max_connections != limits.max_connections;
        let rotation_changed = rotation_options(&state.limits) != rotation_options(limits);
        if rotation_changed {
            // The store keeps its rotation options for its life: a new one over the same files
            // takes them, once what the old one reported is kept.
            let replaced = identity::open_peers_rotating(
                &self.dir,
                &self.policy,
                rotation_options(limits),
                self.clock.clone(),
            )
            .map_err(|error| format!("station.peers: {error}"))?;
            let mut held = self.store.write().unwrap_or_else(PoisonError::into_inner);
            let events = held.take_rotation_events();
            *held = replaced;
            drop(held);
            self.rotation
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .peers
                .extend(events);
        }
        if options_changed {
            let desk = PairingDesk::builder()
                .random(coqui_peer_tls::random())
                .options(next_options.clone())
                .build()
                .map_err(|error| format!("station.peers: {error}"))?;
            state.desk = desk;
            state.options = next_options;
        }
        state.limits = limits.clone();
        drop(state);
        let restart_listener = options_changed || connections_changed || rotation_changed;
        if restart_listener {
            self.generation
                .send_modify(|generation| *generation = generation.wrapping_add(1));
        }
        Ok(restart_listener)
    }

    /// Where it listens (the bound address once [`Self::serve_on`] is running).
    pub fn listen(&self) -> SocketAddr {
        self.bound_listen
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .unwrap_or(self.listen)
    }

    /// This Station's certificate id.
    pub fn id(&self) -> PeerId {
        self.identity().fingerprint()
    }

    /// The certificate this Station presents now.
    pub fn identity(&self) -> Identity {
        self.identity
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The peer trust store backing this listener.
    pub fn store(&self) -> TrustStore {
        self.store
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Non-secret pairing status for Universal Exports / operator inspection.
    pub fn status_wire(&self, station_id: &str, peers_weakened: Vec<String>) -> PairingStatus {
        let desk = self.desk();
        let options = desk.options();
        PairingStatus {
            station_id: station_id.to_owned(),
            listening: true,
            peer_id: Some(self.id().to_string()),
            listen: Some(self.listen().to_string()),
            options: PairingOptionsSummary {
                invitation: options.invitation,
                device: options.device,
                pin: options.pin,
                pin_attempts: options.pin_attempts,
            },
            pin: desk.shown_pin().map(|shown| PairingPinSummary {
                expires: unix_secs(shown.expires),
            }),
            slots: desk
                .slots()
                .into_iter()
                .map(|slot| PairingSlotSummary {
                    slot: slot.slot,
                    id: slot.peer.to_string(),
                    source: slot.source.map(|source| source.to_string()),
                    expires: unix_secs(slot.expires),
                })
                .collect(),
            peers_weakened,
        }
    }

    /// Mints an invitation secret and builds an `ai6-join:` link when invitations are allowed.
    ///
    /// # Errors
    ///
    /// An HTTP status and explanation when invitations are disabled, arguments are invalid or the
    /// store cannot persist the invitation.
    pub fn invite(
        &self,
        uses: u32,
        valid_for: Duration,
        label: &str,
        address: Option<&str>,
    ) -> Result<(String, JoinLink), (u16, String)> {
        if !self.desk().options().invitation {
            return Err((
                409,
                "pairing by invitation is off: set `peers.invitation = true` in the `station` record"
                    .to_owned(),
            ));
        }
        self.limits().check_invitation(uses, valid_for)?;
        let mut options = InvitationOptions::default();
        options.uses = uses;
        options.valid_for = valid_for;
        let invitation = self
            .store()
            .invite(&coqui_peer_tls::random(), options, label)
            .map_err(|error| (500, error.to_string()))?;
        let address = address
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                let listen = self.listen();
                (!listen.ip().is_unspecified()).then(|| listen.to_string())
            });
        let link = JoinLink {
            inviter: self.id(),
            secret: Some(invitation.secret),
            address,
        };
        Ok((invitation.id().to_string(), link))
    }

    /// Shows a fresh pairing PIN on this Station when PIN pairing is allowed.
    ///
    /// # Errors
    ///
    /// `(409, ...)` if PIN pairing is disabled, or `(500, ...)` if no PIN could be made.
    pub fn show_pin(&self, station_id: &str) -> Result<PairingShownPin, (u16, String)> {
        let desk = self.desk();
        let options = desk.options();
        if !options.pin {
            return Err((
                409,
                "pairing by PIN is off: set `peers.pin = true` in the `station` record".to_owned(),
            ));
        }
        let shown = desk
            .show_pin()
            .map_err(|_| (500, "no PIN could be made".to_owned()))?;
        Ok(PairingShownPin {
            station_id: station_id.to_owned(),
            pin: shown.pin.as_str().to_owned(),
            expires: unix_secs(shown.expires),
            pin_attempts: options.pin_attempts,
        })
    }

    /// Withdraws any active shown PIN.
    pub fn clear_pin(&self) {
        self.desk().clear_pin();
    }

    /// Submits a joiner-shown PIN and optional slot to the pairing desk.
    ///
    /// # Errors
    ///
    /// `(409, ...)` if PIN pairing is off, `(400, ...)` if the PIN is malformed, or the desk's
    /// refusal status.
    pub fn submit_code(&self, slot: Option<u8>, pin_text: &str) -> Result<(), (u16, String)> {
        let desk = self.desk();
        let options = desk.options();
        if !options.pin_shown {
            return Err((
                409,
                "pairing by PIN is off: set `peers.pin = true` in the `station` record".to_owned(),
            ));
        }
        let pin = Pin::parse(&options.pin_alphabet, pin_text.trim())
            .map_err(|_| (400, "that is not a valid PIN".to_owned()))?;
        desk.submit_code(&PairingCode { slot, pin })
            .map_err(|error| pairing_error(&error))
    }

    /// Looks up a waiting device-flow joiner by user `code`.
    ///
    /// # Errors
    ///
    /// The desk's HTTP status and error message when `code` is invalid, expired, throttled or
    /// missing.
    pub fn find_device(
        &self,
        station_id: &str,
        approver: &str,
        code: &str,
    ) -> Result<PairingDevice, (u16, String)> {
        self.desk()
            .find_device(approver, code)
            .map(|device| device_wire(station_id, &device))
            .map_err(|error| pairing_error(&error))
    }

    /// Approves or denies a waiting device-flow joiner by user `code`. When `approved` is true and
    /// `expected_peer_id` is given, refuses with `409` if the waiting joiner has a different peer
    /// id.
    ///
    /// # Errors
    ///
    /// The desk's HTTP status and error message when `code` cannot be found, does not match
    /// `expected_peer_id`, or cannot be settled.
    pub fn decide_device(
        &self,
        station_id: &str,
        approver: &str,
        code: &str,
        expected_peer_id: Option<&str>,
        approved: bool,
    ) -> Result<PairingDevice, (u16, String)> {
        let desk = self.desk();
        let device = desk
            .find_device(approver, code)
            .map_err(|error| pairing_error(&error))?;
        if approved && let Some(expected) = expected_peer_id {
            let expected = expected.trim();
            if expected.is_empty() {
                return Err((400, "expected_peer_id cannot be empty".to_owned()));
            }
            let matches = expected.parse::<PeerId>().map_or_else(
                |_| device.peer.to_string() == expected,
                |peer| device.peer == peer,
            );
            if !matches {
                return Err((
                    409,
                    format!(
                        "waiting peer {} does not match expected peer {expected}",
                        device.peer
                    ),
                ));
            }
        }
        let settled = if approved {
            desk.approve(&device)
        } else {
            desk.deny(&device)
        };
        settled
            .map(|()| device_wire(station_id, &device))
            .map_err(|error| pairing_error(&error))
    }

    /// Listens until `shutdown`.
    ///
    /// # Errors
    ///
    /// The address cannot be bound.
    pub async fn serve(
        self: Arc<Self>,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> std::io::Result<()> {
        let listener = TcpListener::bind(self.listen).await?;
        self.serve_on(listener, shutdown).await
    }

    /// Listens on `listener` until `shutdown`.
    ///
    /// # Errors
    ///
    /// The TLS configurations cannot be built.
    pub async fn serve_on(
        self: Arc<Self>,
        listener: TcpListener,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> std::io::Result<()> {
        if let Ok(local) = listener.local_addr() {
            *self
                .bound_listen
                .write()
                .unwrap_or_else(PoisonError::into_inner) = Some(local);
        }
        let mut generations = self.generation.subscribe();
        let mut restarting = false;
        tokio::pin!(shutdown);
        loop {
            let _ = *generations.borrow_and_update();
            // Built again at each restart: a switch to a successor certificate or a replaced
            // trust store reaches the next connection.
            let (identity, store) = (self.identity(), self.store());
            let station = Arc::new(
                identity::server_config(&identity, &identity::trust_peers(store), &self.policy)
                    .map_err(std::io::Error::other)?
                    .config,
            );
            let pairing = Arc::new(
                coqui_peer_tls::pair_server_config(
                    &identity,
                    &pair_config(&self.policy, Some(JOIN_TIMEOUT)),
                )
                .map_err(std::io::Error::other)?,
            );
            let (desk, connections) = {
                let state = self.state.read().unwrap_or_else(PoisonError::into_inner);
                (
                    state.desk.clone(),
                    usize::try_from(state.limits.max_connections.max(1)).unwrap_or(usize::MAX),
                )
            };
            let room = Arc::new(Semaphore::new(connections));
            if restarting {
                self.restarts.fetch_add(1, Ordering::Release);
                eprintln!(
                    "ai6: the peer listener (Station {}) restarted for updated pairing settings or a new certificate",
                    self.id()
                );
            }
            restarting = loop {
                let (stream, _) = tokio::select! {
                    () = &mut shutdown => return Ok(()),
                    changed = generations.changed() => {
                        if changed.is_ok() {
                            break true;
                        }
                        return Ok(());
                    }
                    accepted = listener.accept() => match accepted {
                        Ok(accepted) => accepted,
                        Err(error) => {
                            eprintln!("ai6: the peer listener could not accept: {error}");
                            tokio::time::sleep(Duration::from_millis(200)).await;
                            continue;
                        }
                    },
                };
                // A connection past the limit is closed unanswered, not queued.
                let Ok(permit) = room.clone().try_acquire_owned() else {
                    continue;
                };
                let (service, station, pairing, desk) =
                    (self.clone(), station.clone(), pairing.clone(), desk.clone());
                tokio::spawn(async move {
                    service.handle(stream, station, pairing, desk).await;
                    drop(permit);
                });
            };
        }
    }

    async fn handle(
        &self,
        stream: TcpStream,
        station: Arc<ServerConfig>,
        pairing: Arc<ServerConfig>,
        desk: PairingDesk,
    ) {
        let source = stream.peer_addr().ok();
        let handshake = self
            .state
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .limits
            .handshake_timeout
            .0;
        let accepted = tokio::time::timeout(
            handshake,
            accept_with(stream, |hello| {
                let wants_pairing = hello
                    .alpn()
                    .is_some_and(|mut offered| offered.any(|alpn| alpn == PAIR_ALPN));
                if wants_pairing { pairing } else { station }
            }),
        )
        .await;
        let Ok(Ok((mut tls, peer))) = accepted else {
            return;
        };
        match tls.get_ref().1.alpn_protocol() {
            Some(alpn) if alpn == PAIR_ALPN => {
                let config = pair_config(&self.policy, Some(JOIN_TIMEOUT));
                if let Err(error) =
                    pair_respond(tls, source, &self.identity(), &self.store(), &desk, &config).await
                {
                    // What the joiner did wrong is its own to see; the log has what happened.
                    eprintln!("ai6: a pairing from {source:?} did not complete: {error}");
                }
            }
            Some(alpn) if alpn == STATION_ALPN => {
                let _ = tls.write_all(STATION_HELLO).await;
                self.exchange_successors(&mut tls, &peer, handshake).await;
                let _ = tls.shutdown().await;
            }
            _ => {}
        }
    }

    /// After the hello: this Station hands its successor certificate to the peer that
    /// authenticated (when it has made one), and takes the one the peer hands over. The peer
    /// closes its side when it has nothing more, so neither waits long.
    async fn exchange_successors<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
        &self,
        tls: &mut S,
        peer: &PeerIdentity,
        wait: Duration,
    ) {
        let next = self.pending();
        if let Some(next) = &next
            && announce(tls, next).await.is_ok()
        {
            self.rotation
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .ready
                .insert(peer.fingerprint);
        }
        match tokio::time::timeout(wait, receive_announcement(tls, &self.store(), peer)).await {
            Ok(Ok(_)) | Err(_) => {}
            Ok(Err(PeerError::Io(error))) if error.kind() == std::io::ErrorKind::UnexpectedEof => {}
            // A successor refused is worth a line: the sender is accepted and announced
            // something this Station will not take (a retiring key, a taken successor).
            Ok(Err(error)) => eprintln!(
                "ai6: a successor certificate announced by {} was refused: {error}",
                peer.fingerprint
            ),
        }
    }

    fn pending(&self) -> Option<Identity> {
        self.rotation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .next
            .clone()
    }

    /// Makes this Station's successor certificate when the current one ends within
    /// `rotate_margin`, hands it to the peers that accepted this Station, and switches to it
    /// once each of them has it: a peer with an address known is dialed with the current
    /// certificate to announce, then with the successor to have it promoted; one without is
    /// handed the successor when it next connects. Call it every `rotate_check`.
    ///
    /// # Errors
    ///
    /// The successor cannot be made, read or switched to.
    pub async fn rotate_once(&self) -> Result<RotationStep, String> {
        self.rotate_publishing(&|_| Ok(())).await
    }

    /// [`Self::rotate_once`], calling `publish` with the successor just before this Station
    /// switches to it: it re-publishes what a pin on the old identity must find signed by the new
    /// one. The Station does not switch when it fails.
    ///
    /// # Errors
    ///
    /// As [`Self::rotate_once`], and what `publish` returns.
    pub async fn rotate_publishing(
        &self,
        publish: &(dyn Fn(&Identity) -> Result<(), String> + Send + Sync),
    ) -> Result<RotationStep, String> {
        let limits = self.limits();
        let current = self.identity();
        let mut next = self.pending();
        if next.is_none() {
            if !current.renew_before_at(limits.rotate_margin.0, self.clock.now()) {
                return Ok(RotationStep::Idle);
            }
            let made = identity::make_successor(&self.dir).map_err(|error| error.to_string())?;
            let mut state = self.rotation.lock().unwrap_or_else(PoisonError::into_inner);
            state.own.push(OwnRotation::Made {
                new: made.fingerprint(),
            });
            state.next = Some(made.clone());
            next = Some(made);
        }
        let Some(next) = next else {
            return Ok(RotationStep::Idle);
        };
        let store = self.store();
        let addresses = identity::PeerAddresses::at(&self.dir);
        let retiring: BTreeSet<PeerId> = store
            .retiring()
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        let wait = limits.handshake_timeout.0;
        let mut waiting = 0;
        let mut unaddressed = 0;
        for peer in store.accepted().map_err(|error| error.to_string())? {
            if retiring.contains(&peer) || self.is_ready(&peer) {
                continue;
            }
            let Some(address) = addresses.get(&peer) else {
                unaddressed += 1;
                continue;
            };
            // The peer takes the announcement from the certificate it has accepted ...
            let handed = visit(
                &current,
                &store,
                &peer,
                &self.policy,
                &address,
                Some(&next),
                wait,
            )
            .await;
            // ... and promotes the successor when a handshake proves the successor's key.
            let proved = match handed {
                Ok(_) => visit(&next, &store, &peer, &self.policy, &address, None, wait).await,
                Err(error) => Err(error),
            };
            match proved {
                Ok(seen) => {
                    if seen.presented != peer {
                        let _ = addresses.follow(&peer, &seen.presented);
                    }
                    self.rotation
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .ready
                        .insert(peer);
                }
                Err(_) => waiting += 1,
            }
        }
        // A peer with no known address that has not dialed holds the switch unless the operator
        // allowed going ahead (`switch_without_peers`, reported as a weakening).
        if !limits.switch_without_peers {
            waiting += unaddressed;
        }
        if waiting > 0 {
            return Ok(RotationStep::Waiting { peers: waiting });
        }
        // The identities vouch for each other, and what pins on the old one find is published
        // under the new, before this Station presents it.
        identity::record_succession(&self.dir, &current, &next)?;
        publish(&next)?;
        let switched =
            identity::switch_to_successor(&self.dir).map_err(|error| error.to_string())?;
        let id = switched.fingerprint();
        *self
            .identity
            .write()
            .unwrap_or_else(PoisonError::into_inner) = switched;
        {
            let mut state = self.rotation.lock().unwrap_or_else(PoisonError::into_inner);
            state.next = None;
            state.ready.clear();
            state.own.push(OwnRotation::Switched {
                old: current.fingerprint(),
                new: id,
            });
        }
        self.generation
            .send_modify(|generation| *generation = generation.wrapping_add(1));
        Ok(RotationStep::Switched { id })
    }

    fn is_ready(&self, peer: &PeerId) -> bool {
        self.rotation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ready
            .contains(peer)
    }

    /// What changed in this Station's certificates since the last call, as audit events for
    /// `station_id`: its own successor made and switched to, and its peers' successors announced
    /// and promoted (the trust store's rotation events).
    pub fn take_rotation_audit(&self, station_id: &str) -> Vec<AuditRecord> {
        let at = unix_secs(self.clock.now());
        let (own, mut peers) = {
            let mut state = self.rotation.lock().unwrap_or_else(PoisonError::into_inner);
            (
                std::mem::take(&mut state.own),
                std::mem::take(&mut state.peers),
            )
        };
        peers.extend(self.store().take_rotation_events());
        let record = |action: &str, target: String| AuditRecord {
            id: format!("station-peer-{}", uuid::Uuid::new_v4().simple()),
            actor: station_id.to_owned(),
            action: action.to_owned(),
            operation: String::new(),
            resource: Some(format!("station:{station_id}")),
            target,
            at,
        };
        let mut events = Vec::new();
        for event in own {
            events.push(match event {
                OwnRotation::Made { new } => {
                    record("station.identity.successor.made", new.to_string())
                }
                OwnRotation::Switched { old, new } => {
                    record("station.identity.switched", format!("{old} -> {new}"))
                }
            });
        }
        for event in peers {
            events.push(match event {
                RotationEvent::Announced { old, new } => record(
                    "station.peer.successor.announced",
                    format!("{old} -> {new}"),
                ),
                RotationEvent::Promoted { old, new, retires } => record(
                    "station.peer.successor.promoted",
                    format!(
                        "{old} -> {new}; the old one retires at {}",
                        unix_secs(retires)
                    ),
                ),
                _ => record("station.peer.successor.changed", String::new()),
            });
        }
        events
    }

    /// Looks at the certificate every `rotate_check` until `stopped`, and writes what changed to
    /// the audit trail of `registry`.
    pub async fn rotate_until(
        self: Arc<Self>,
        registry: Arc<dyn RegistryBackend>,
        station_id: String,
        stopped: impl Fn() -> bool + Send,
    ) {
        let mut waited = Duration::ZERO;
        while !stopped() {
            tokio::time::sleep(Duration::from_millis(200)).await;
            waited += Duration::from_millis(200);
            let check = self.limits().rotate_check.0;
            for event in self.take_rotation_audit(&station_id) {
                if let Err(error) = registry.record_audit(&event) {
                    eprintln!(
                        "ai6: audit record {} was not written: {error}",
                        event.action
                    );
                }
            }
            if waited < check {
                continue;
            }
            waited = Duration::ZERO;
            let publish = |next: &Identity| {
                identity::publish_sealing_key(&self.dir, &registry, &station_id, next)
            };
            match self.rotate_publishing(&publish).await {
                Ok(RotationStep::Waiting { peers }) => eprintln!(
                    "ai6: this Station's successor certificate has not reached {peers} peer(s) yet"
                ),
                Ok(_) => {}
                Err(error) => eprintln!("ai6: certificate rotation failed: {error}"),
            }
        }
    }
}

pub(crate) mod routes;

#[cfg(test)]
mod tests;
