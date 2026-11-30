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

use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use coqui_peer_tls::asynch::{accept_with, dial, pair_dial, pair_respond};
use coqui_peer_tls::pair::{
    Mode, PairRefusal, Pairing, PairingDesk, PairingOptions, Pin, PinRole, Shown,
};
use coqui_peer_tls::{
    Identity, PAIR_ALPN, PairConfig, PeerError, PeerId, Policy, ResponderTrust, TrustStore,
};
use rustls::ServerConfig;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

use crate::bootstrap::PeerSettings;
use crate::station::identity::{self, STATION_ALPN};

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
    let mut said = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(10),
        (&mut tls).take(256).read_to_end(&mut said),
    )
    .await
    .map_err(|_| PairFailure("the Station said nothing".to_owned()))?
    .map_err(io_failure)?;
    Ok(String::from_utf8_lossy(&said).trim().to_owned())
}

/// A Station's listener for other Stations, and the desk its pairing waits at.
pub struct PeerService {
    identity: Identity,
    store: TrustStore,
    desk: PairingDesk,
    policy: Policy,
    listen: SocketAddr,
    handshake: Duration,
    connections: usize,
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
    /// Opens the Station's identity and peers in `dir`, and the desk `settings` describe, or
    /// `None` when `settings` name no address to listen on.
    ///
    /// # Errors
    ///
    /// The identity, the store or the settings cannot be used.
    pub fn open(
        dir: &Path,
        policy: &Policy,
        settings: &PeerSettings,
    ) -> Result<Option<Arc<Self>>, String> {
        let Some(listen) = settings.listen else {
            return Ok(None);
        };
        let identity = identity::open_identity(dir).map_err(|error| error.to_string())?;
        let store = identity::open_peers(dir, policy).map_err(|error| error.to_string())?;
        let options = settings.options()?;
        let desk = PairingDesk::builder()
            .random(coqui_peer_tls::random())
            .options(options)
            .build()
            .map_err(|error| format!("[station.peers]: {error}"))?;
        Ok(Some(Arc::new(Self {
            identity,
            store,
            desk,
            policy: policy.clone(),
            listen,
            handshake: settings.handshake_timeout(),
            connections: settings.max_connections(),
        })))
    }

    /// The desk a person at this Station decides at.
    pub fn desk(&self) -> &PairingDesk {
        &self.desk
    }

    /// Where it listens.
    pub fn listen(&self) -> SocketAddr {
        self.listen
    }

    /// This Station's certificate id.
    pub fn id(&self) -> PeerId {
        self.identity.fingerprint()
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
        let station = Arc::new(
            identity::server_config(
                &self.identity,
                &identity::trust_peers(self.store.clone()),
                &self.policy,
            )
            .map_err(std::io::Error::other)?
            .config,
        );
        let pairing = Arc::new(
            coqui_peer_tls::pair_server_config(
                &self.identity,
                &pair_config(&self.policy, Some(JOIN_TIMEOUT)),
            )
            .map_err(std::io::Error::other)?,
        );
        let room = Arc::new(Semaphore::new(self.connections));
        tokio::pin!(shutdown);
        loop {
            let (stream, _) = tokio::select! {
                () = &mut shutdown => return Ok(()),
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
            let (service, station, pairing) = (self.clone(), station.clone(), pairing.clone());
            tokio::spawn(async move {
                service.handle(stream, station, pairing).await;
                drop(permit);
            });
        }
    }

    async fn handle(
        &self,
        stream: TcpStream,
        station: Arc<ServerConfig>,
        pairing: Arc<ServerConfig>,
    ) {
        let source = stream.peer_addr().ok();
        let accepted = tokio::time::timeout(
            self.handshake,
            accept_with(stream, |hello| {
                let wants_pairing = hello
                    .alpn()
                    .is_some_and(|mut offered| offered.any(|alpn| alpn == PAIR_ALPN));
                if wants_pairing { pairing } else { station }
            }),
        )
        .await;
        let Ok(Ok((mut tls, _))) = accepted else {
            return;
        };
        match tls.get_ref().1.alpn_protocol() {
            Some(alpn) if alpn == PAIR_ALPN => {
                let config = pair_config(&self.policy, Some(JOIN_TIMEOUT));
                if let Err(error) = pair_respond(
                    tls,
                    source,
                    &self.identity,
                    &self.store,
                    &self.desk,
                    &config,
                )
                .await
                {
                    // What the joiner did wrong is its own to see; the log has what happened.
                    eprintln!("ai6: a pairing from {source:?} did not complete: {error}");
                }
            }
            Some(alpn) if alpn == STATION_ALPN => {
                let _ = tls.write_all(STATION_HELLO).await;
                let _ = tls.shutdown().await;
            }
            _ => {}
        }
    }
}

pub(crate) mod routes;

#[cfg(test)]
mod tests;
