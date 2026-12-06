//! Station certificate identities and mutual TLS trust.
//!
//! A Station's identity, the peers it trusts and the TLS configurations that use them come
//! from `coqui-peer-tls` and `coqui-peer`; this module fixes where AI6 keeps them and the
//! protocol it speaks. A peer is named by its [`PeerId`], printed `sha256:<hex>` and read in
//! any spelling `coqui-peer` knows, grouped base32 included. Every setting that decides what a
//! handshake accepts is a [`Policy`]: callers pass [`Policy::modern`] (TLS 1.3, SHA-2 pins)
//! unless an operator chose otherwise.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use coqui_builder::builder::BuildError;

pub use coqui_peer::{Digest, WaitingEntry, WaitingLimits};
use coqui_peer_tls::{Alpn, ClientAuth, ClientBuilder, PeerError, ServerBuilder};
pub use coqui_peer_tls::{
    Built, CaPolicy, Clock, Identity, InvitationOptions, NonDefault, PeerId, PeerIdentity, Pins,
    Policy, RotationEvent, RotationOptions, Trust, TrustStore, TrustStoreExt, random,
};
use rustls::{ClientConfig, ServerConfig};
use serde::{Deserialize, Serialize};

use crate::directorates::registry::sealed::{SealingSuccession, StationSealingKey};

/// The ALPN protocol Stations speak to each other.
pub const STATION_ALPN: &[u8] = b"ai6-station/1";

fn station_alpn() -> Result<Alpn, PeerError> {
    Alpn::try_from(STATION_ALPN)
}

/// The identity file in a state directory: the certificate (and any intermediates) followed by
/// its private key.
pub const IDENTITY_FILE: &str = "identity.pem";

/// Why a Station identity, trust store or TLS configuration could not be made.
///
/// The messages never hold key material. A CA file that cannot be used
/// ([`PeerError::CaFile`]) is named by its path.
#[derive(Debug)]
#[non_exhaustive]
pub enum StationIdentityError {
    /// The identity or a TLS configuration was refused.
    Tls(PeerError),
    /// The trust store or a fingerprint was refused.
    Peers(coqui_peer::Error),
    /// A builder was not given an input it needs; the text names them.
    Incomplete(String),
}

impl fmt::Display for StationIdentityError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tls(error) => error.fmt(formatter),
            Self::Peers(error) => error.fmt(formatter),
            Self::Incomplete(inputs) => formatter.write_str(inputs),
        }
    }
}

impl std::error::Error for StationIdentityError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Tls(error) => Some(error),
            Self::Peers(error) => Some(error),
            Self::Incomplete(_) => None,
        }
    }
}

impl From<PeerError> for StationIdentityError {
    fn from(error: PeerError) -> Self {
        Self::Tls(error)
    }
}

impl From<coqui_peer::Error> for StationIdentityError {
    fn from(error: coqui_peer::Error) -> Self {
        Self::Peers(error)
    }
}

impl From<BuildError<PeerError>> for StationIdentityError {
    fn from(error: BuildError<PeerError>) -> Self {
        match error {
            BuildError::Failed(error) => Self::Tls(error),
            other => Self::Incomplete(other.to_string()),
        }
    }
}

impl From<BuildError<coqui_peer::Error>> for StationIdentityError {
    fn from(error: BuildError<coqui_peer::Error>) -> Self {
        match error {
            BuildError::Failed(error) => Self::Peers(error),
            other => Self::Incomplete(other.to_string()),
        }
    }
}

/// Opens this Station's identity in `state_dir`, creating a self-signed one on first use. A
/// file holding a chain (the leaf first, then its intermediates) is read whole.
///
/// # Errors
///
/// Returns an error when the file is unreadable, holds no key matching its first
/// certificate, or cannot be created.
pub fn open_identity(state_dir: &Path) -> Result<Identity, StationIdentityError> {
    Ok(open_or_create_private(&state_dir.join(IDENTITY_FILE))?)
}

/// Writes `identity`, with its key, to `path`, which must not exist, readable by its owner
/// alone: the library's own write leaves a file on Windows with its directory's access list.
fn write_new_private(identity: &Identity, path: &Path) -> Result<(), PeerError> {
    let pem = identity.to_pem()?;
    crate::private_file::create_new(path, pem.as_bytes()).map_err(PeerError::Io)
}

/// [`Identity::open_or_create`] with the file made by [`write_new_private`].
fn open_or_create_private(path: &Path) -> Result<Identity, PeerError> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(PeerError::Io)?;
    }
    crate::private_file::open_or_create(
        path,
        || Identity::read(path),
        || {
            let identity = Identity::generate()?;
            let pem = identity.to_pem()?;
            Ok((identity, pem))
        },
        PeerError::Io,
    )
}

/// Opens the peers this Station has accepted or is asked to accept, under
/// `<state_dir>/peers`, bounded by `policy.waiting` (per source address, in total, and how
/// often one peer from one address is written down again).
///
/// # Errors
///
/// Returns an error when the directories cannot be created.
pub fn open_peers(state_dir: &Path, policy: &Policy) -> Result<TrustStore, StationIdentityError> {
    Ok(TrustStore::builder()
        .state_dir(state_dir)
        .limits(policy.waiting)
        .build()?)
}

/// [`open_peers`] with the rotation options the store applies to a peer's announced successor, and
/// the clock that times them (`Clock::system()` outside tests).
///
/// # Errors
///
/// Returns an error when the directories cannot be created.
pub fn open_peers_rotating(
    state_dir: &Path,
    policy: &Policy,
    rotation: RotationOptions,
    clock: Clock,
) -> Result<TrustStore, StationIdentityError> {
    Ok(TrustStore::builder()
        .state_dir(state_dir)
        .limits(policy.waiting)
        .rotation(rotation)
        .clock(clock)
        .build()?)
}

/// Trust exactly the peers in `store`: a peer that is not accepted is refused, and recorded as
/// waiting (with the address it came from) once it has proved it holds its key.
pub fn trust_peers(store: TrustStore) -> Trust {
    Trust::Pinned(Pins::store(store))
}

/// The file beside [`IDENTITY_FILE`] that holds a successor certificate from the time it is made
/// until this Station switches to it.
pub const NEXT_IDENTITY_FILE: &str = "identity.next.pem";

/// The file a successor is staged in while it replaces [`IDENTITY_FILE`].
pub const SWITCH_IDENTITY_FILE: &str = "identity.switch.pem";

fn io_failure(error: std::io::Error) -> StationIdentityError {
    PeerError::Io(error).into()
}

/// The successor certificate this Station made and has not switched to yet, if any. A file that
/// holds the current certificate (a switch that stopped before it cleaned up) is removed.
///
/// # Errors
///
/// Returns an error when either file is unreadable.
pub fn pending_successor(state_dir: &Path) -> Result<Option<Identity>, StationIdentityError> {
    let path = state_dir.join(NEXT_IDENTITY_FILE);
    let Some(next) = Identity::read(&path)? else {
        return Ok(None);
    };
    if open_identity(state_dir)?.fingerprint() == next.fingerprint() {
        std::fs::remove_file(&path).map_err(io_failure)?;
        return Ok(None);
    }
    Ok(Some(next))
}

/// Makes the successor certificate (a fresh key) and keeps it beside the identity, or returns the
/// one already kept. Nothing switches to it: peers must have it first.
///
/// # Errors
///
/// Returns an error when the certificate cannot be made or written.
pub fn make_successor(state_dir: &Path) -> Result<Identity, StationIdentityError> {
    if let Some(next) = pending_successor(state_dir)? {
        return Ok(next);
    }
    let next = Identity::generate()?;
    write_new_private(&next, &state_dir.join(NEXT_IDENTITY_FILE))?;
    Ok(next)
}

/// Makes the successor the identity: the file replaces [`IDENTITY_FILE`] in one rename, so a
/// reader sees the old certificate or the new one, never neither.
///
/// # Errors
///
/// Returns an error when there is no successor or the files cannot be written.
pub fn switch_to_successor(state_dir: &Path) -> Result<Identity, StationIdentityError> {
    let Some(next) = pending_successor(state_dir)? else {
        return Err(StationIdentityError::Incomplete(
            "this Station has no successor certificate to switch to".to_owned(),
        ));
    };
    let staged = state_dir.join(SWITCH_IDENTITY_FILE);
    match std::fs::remove_file(&staged) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_failure(error)),
    }
    write_new_private(&next, &staged)?;
    std::fs::rename(&staged, state_dir.join(IDENTITY_FILE)).map_err(io_failure)?;
    std::fs::remove_file(state_dir.join(NEXT_IDENTITY_FILE)).map_err(io_failure)?;
    Ok(next)
}

/// The client side of a Station connection that follows a peer through its rotations: presents
/// `identity` and accepts the Stations in `store`, a successor its predecessor announced
/// included. Check what it presented with [`is_or_succeeds`].
///
/// # Errors
///
/// Returns an error when `policy` asks for something the TLS library cannot do.
pub fn client_config_for_peers(
    identity: &Identity,
    store: &TrustStore,
    policy: &Policy,
) -> Result<Built<ClientConfig>, StationIdentityError> {
    Ok(ClientBuilder::new()
        .server(trust_peers(store.clone()))
        .identity(identity)
        .alpn([station_alpn()?])
        .policy(policy.clone())
        .build()?)
}

/// Whether `presented` is `wanted`, or the certificate `store` promoted in place of it (through
/// any number of rotations).
pub fn is_or_succeeds(store: &TrustStore, wanted: &PeerId, presented: &PeerId) -> bool {
    let Ok(retired) = store.retiring() else {
        return wanted == presented;
    };
    let mut current = *wanted;
    // Each step follows one retired certificate to its successor; more steps than entries is a loop.
    for _ in 0..=retired.len() {
        if current == *presented {
            return true;
        }
        match retired.iter().find(|entry| entry.id == current) {
            Some(entry) => match entry.successor {
                Some(next) => current = next,
                None => return false,
            },
            None => return false,
        }
    }
    false
}

/// Where the Stations that accepted this one listen, as this Station learned it (a join, a ping,
/// a visit), so that it can dial them to hand over a successor certificate. It is a hint for
/// dialing and never says who answers: the peer's certificate does.
#[derive(Debug, Clone)]
pub struct PeerAddresses {
    path: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AddressBook {
    peers: BTreeMap<String, String>,
}

impl PeerAddresses {
    /// The book in `state_dir`, beside the trust store; created on the first
    /// [`remember`](Self::remember).
    #[must_use]
    pub fn at(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("peers").join("addresses.json"),
        }
    }

    fn read(&self) -> AddressBook {
        std::fs::read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Where `peer` listens, when this Station knows.
    #[must_use]
    pub fn get(&self, peer: &PeerId) -> Option<String> {
        self.read().peers.get(&peer.to_string()).cloned()
    }

    /// Keeps `address` for `peer`.
    ///
    /// # Errors
    ///
    /// The book cannot be written.
    pub fn remember(&self, peer: &PeerId, address: &str) -> std::io::Result<()> {
        let mut book = self.read();
        book.peers.insert(peer.to_string(), address.to_owned());
        self.write(&book)
    }

    /// Moves what is known of `old` to `new`: the peer rotated.
    ///
    /// # Errors
    ///
    /// The book cannot be written.
    pub fn follow(&self, old: &PeerId, new: &PeerId) -> std::io::Result<()> {
        let mut book = self.read();
        if let Some(address) = book.peers.remove(&old.to_string()) {
            book.peers.insert(new.to_string(), address);
            self.write(&book)?;
        }
        Ok(())
    }

    fn write(&self, book: &AddressBook) -> std::io::Result<()> {
        let text = serde_json::to_vec_pretty(book).map_err(std::io::Error::other)?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let staged = self.path.with_extension("json.new");
        std::fs::write(&staged, text)?;
        std::fs::rename(staged, &self.path)
    }
}

/// The client side of a Station connection: presents `identity` and accepts only the Station
/// whose certificate has the fingerprint `server`.
///
/// # Errors
///
/// Returns an error when `policy` asks for something the TLS library cannot do, or lists no
/// digest that `server` uses.
pub fn client_config(
    identity: &Identity,
    server: &PeerId,
    policy: &Policy,
) -> Result<Built<ClientConfig>, StationIdentityError> {
    let trust = Trust::Pinned(Pins::fixed([*server]));
    Ok(ClientBuilder::new()
        .server(trust)
        .identity(identity)
        .alpn([station_alpn()?])
        .policy(policy.clone())
        .build()?)
}

/// The server side of a Station connection: requires a client certificate that `trust`
/// accepts, and proof that the client holds its key.
///
/// # Errors
///
/// Returns an error when `policy` asks for something the TLS library cannot do, or `trust`
/// cannot be used by a server.
pub fn server_config(
    identity: &Identity,
    trust: &Trust,
    policy: &Policy,
) -> Result<Built<ServerConfig>, StationIdentityError> {
    Ok(ServerBuilder::new()
        .identity(identity)
        .client_auth(ClientAuth::Required(trust.clone()))
        .alpn([station_alpn()?])
        .policy(policy.clone())
        .build()?)
}

/// What a Station's identity signs about its sealing key. A TLS 1.3 handshake's signed text starts
/// with 64 spaces, so this cannot be replayed as one or taken from one.
fn sealing_key_message(station: &str, public_key: &str) -> Vec<u8> {
    format!("ai6 sealing key\n{station}\n{public_key}\n").into_bytes()
}

/// What an identity signs to vouch for the one that replaces it.
fn succession_message(old: &PeerId, new: &PeerId) -> Vec<u8> {
    format!("ai6 identity successor\n{old}\n{new}\n").into_bytes()
}

/// Signs `message` with `identity`'s key: the scheme (as TLS numbers it) and the signature.
fn sign_with(identity: &Identity, message: &[u8]) -> Result<(u16, Vec<u8>), String> {
    use rustls::SignatureScheme;

    let key = rustls::crypto::ring::sign::any_supported_type(&identity.private_key_der())
        .map_err(|_| "the identity's key cannot sign".to_owned())?;
    let signer = key
        .choose_scheme(&[
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::ED25519,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::RSA_PSS_SHA256,
        ])
        .ok_or("the identity's key signs no scheme this Station knows")?;
    let signature = signer
        .sign(message)
        .map_err(|_| "the identity's key did not sign".to_owned())?;
    Ok((u16::from(signer.scheme()), signature))
}

/// Whether `signature` over `message` holds for the certificate `certificate` (DER).
fn verifies(certificate: &[u8], scheme: u16, message: &[u8], signature: &[u8]) -> bool {
    let der = rustls_pki_types::CertificateDer::from(certificate);
    let Ok(end_entity) = webpki::EndEntityCert::try_from(&der) else {
        return false;
    };
    let provider = rustls::crypto::ring::default_provider();
    let scheme = rustls::SignatureScheme::from(scheme);
    let Some((_, algorithms)) = provider
        .signature_verification_algorithms
        .mapping
        .iter()
        .find(|(known, _)| *known == scheme)
    else {
        return false;
    };
    algorithms.iter().any(|algorithm| {
        end_entity
            .verify_signature(*algorithm, message, signature)
            .is_ok()
    })
}

fn certificate_id(certificate: &[u8]) -> Option<PeerId> {
    coqui_peer_tls::certificate_key(certificate)
        .ok()
        .map(|key| key.id())
}

/// The sealing key `public_key` of `station`, signed by `identity`. The identity signs and never
/// opens anything: the key it vouches for is a separate one. The record carries the succession
/// kept in `state_dir` ([`sealing_succession`]), so a pin on an earlier identity still holds.
///
/// # Errors
///
/// When the identity's key cannot sign.
pub fn sign_sealing_key(
    identity: &Identity,
    station: &str,
    public_key: &str,
    state_dir: &Path,
) -> Result<StationSealingKey, String> {
    use base64::Engine as _;

    let (scheme, signature) = sign_with(identity, &sealing_key_message(station, public_key))?;
    let text = base64::engine::general_purpose::STANDARD;
    let mut record = StationSealingKey::new(station, public_key).signed(
        text.encode(identity.certificate_der()),
        scheme,
        text.encode(signature),
    );
    record.succession = sealing_succession(state_dir);
    Ok(record)
}

/// The file beside [`IDENTITY_FILE`] that keeps each identity's vouching for the next.
pub const SUCCESSION_FILE: &str = "identity.succession.json";

/// The most links kept: a pin more rotations back than this is no longer followed.
const MAX_SUCCESSION: usize = 16;

/// The links, oldest first, from the identities this Station had to the one it has. Empty when
/// there are none or the file cannot be read.
#[must_use]
pub fn sealing_succession(state_dir: &Path) -> Vec<SealingSuccession> {
    std::fs::read(state_dir.join(SUCCESSION_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Has `old` vouch for `new` and keeps the link, before this Station switches to `new`, so the
/// sealing key published under `new` can be followed from a pin on `old`.
///
/// # Errors
///
/// The identity's key cannot sign, or the file cannot be written.
pub fn record_succession(state_dir: &Path, old: &Identity, new: &Identity) -> Result<(), String> {
    use base64::Engine as _;

    let mut links = sealing_succession(state_dir);
    let text = base64::engine::general_purpose::STANDARD;
    let vouching = text.encode(old.certificate_der());
    let message = succession_message(&old.fingerprint(), &new.fingerprint());
    if let Some(last) = links.last()
        && last.certificate == vouching
    {
        let kept = text.decode(&last.signature).is_ok_and(|signature| {
            verifies(old.certificate_der(), last.scheme, &message, &signature)
        });
        if kept {
            return Ok(());
        }
        // The link names a successor that was replaced since: this one takes its place.
        links.pop();
    }
    let (scheme, signature) = sign_with(old, &message)?;
    links.push(SealingSuccession::new(
        vouching,
        scheme,
        text.encode(signature),
    ));
    let excess = links.len().saturating_sub(MAX_SUCCESSION);
    links.drain(..excess);
    let bytes = serde_json::to_vec(&links).map_err(|error| error.to_string())?;
    let staged = state_dir.join("identity.succession.json.new");
    std::fs::write(&staged, bytes).map_err(|error| error.to_string())?;
    std::fs::rename(&staged, state_dir.join(SUCCESSION_FILE)).map_err(|error| error.to_string())
}

/// Publishes this Station's sealing key (the one in `state_dir`) signed by `identity`, with the
/// succession kept there. Nothing is published for a Station that has no sealing key.
///
/// # Errors
///
/// The key cannot be read, signed or written to the Registry.
pub fn publish_sealing_key(
    state_dir: &Path,
    registry: &std::sync::Arc<dyn crate::directorates::registry::backend::RegistryBackend>,
    station: &str,
    identity: &Identity,
) -> Result<(), String> {
    use crate::directorates::q::sealing::{SEALING_KEY_FILE, SealingKey};
    let key = match SealingKey::open_existing(&state_dir.join(SEALING_KEY_FILE)) {
        Ok(key) => key,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let record = sign_sealing_key(identity, station, &key.public_key().to_text(), state_dir)?;
    registry
        .publish_sealing_key(&record)
        .map_err(|error| error.to_string())
}

/// Whether the identity `signer` that signed `record` is the one `pin` names, or came from it
/// through the record's links: the first link is the pin's own identity vouching, and each next
/// one is vouched for by the one before, the last for `signer`.
fn follows_pin(record: &StationSealingKey, signer: &PeerId, pin: &PeerId) -> bool {
    use base64::Engine as _;
    let text = base64::engine::general_purpose::STANDARD;
    if signer == pin {
        return true;
    }
    let mut vouchers = Vec::new();
    for link in &record.succession {
        let Some(certificate) = text.decode(&link.certificate).ok() else {
            return false;
        };
        let Some(id) = certificate_id(&certificate) else {
            return false;
        };
        vouchers.push((id, certificate));
    }
    let Some(start) = vouchers.iter().position(|(id, _)| id == pin) else {
        return false;
    };
    for position in start..vouchers.len() {
        let (id, certificate) = &vouchers[position];
        let next = vouchers
            .get(position + 1)
            .map_or(*signer, |(next, _)| *next);
        let Some(signature) = text.decode(&record.succession[position].signature).ok() else {
            return false;
        };
        if !verifies(
            certificate,
            record.succession[position].scheme,
            &succession_message(id, &next),
            &signature,
        ) {
            return false;
        }
    }
    true
}

/// Whether a published key can be trusted: a signature it carries must hold for its certificate,
/// and `fingerprint`, when one is named, must be that certificate's, or that of an identity the
/// record's succession leads to from it (each link signed by the identity it replaces).
///
/// # Errors
///
/// `Err(())` when it does not hold; the caller names the Station.
#[allow(clippy::result_unit_err)]
pub fn check_sealing_key(record: &StationSealingKey, fingerprint: Option<&str>) -> Result<(), ()> {
    use base64::Engine as _;
    let text = base64::engine::general_purpose::STANDARD;
    let (Some(certificate), Some(scheme), Some(signature)) =
        (&record.certificate, record.scheme, &record.signature)
    else {
        return if fingerprint.is_some() {
            Err(())
        } else {
            Ok(())
        };
    };
    let certificate = text.decode(certificate).map_err(|_| ())?;
    let signature = text.decode(signature).map_err(|_| ())?;
    if let Some(fingerprint) = fingerprint {
        let wanted = fingerprint.parse::<PeerId>().map_err(|_| ())?;
        let signer = certificate_id(&certificate).ok_or(())?;
        if !follows_pin(record, &signer, &wanted) {
            return Err(());
        }
    }
    let message = sealing_key_message(&record.station, &record.public_key);
    if verifies(&certificate, scheme, &message, &signature) {
        Ok(())
    } else {
        Err(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::net::SocketAddr;
    use std::sync::Arc;

    use coqui_peer_tls::asynch::{accept, dial};
    use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;

    #[test]
    fn identity_is_created_once_and_keeps_its_fingerprint() {
        let directory = tempfile::tempdir().unwrap();
        let identity = open_identity(directory.path()).unwrap();
        let path = directory.path().join(IDENTITY_FILE);
        assert_eq!(
            Identity::read(&path).unwrap().unwrap().fingerprint(),
            identity.fingerprint()
        );
        assert_eq!(
            open_identity(directory.path()).unwrap().fingerprint(),
            identity.fingerprint()
        );
        assert!(!format!("{identity:?}").contains("PRIVATE KEY"));
        assert!(identity.fingerprint().to_string().starts_with("sha256:"));

        // The certificate block, then the PKCS#8 key block, with 64-character lines.
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("-----BEGIN CERTIFICATE-----\n"));
        assert!(text.contains("-----BEGIN PRIVATE KEY-----\n"));
        assert!(
            text.lines()
                .all(|line| line.len() <= 64 || line.starts_with("-----"))
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn a_fingerprint_reads_in_every_spelling() {
        let identity = Identity::generate().unwrap();
        let fingerprint = identity.fingerprint();
        let grouped = fingerprint.to_base32_grouped();
        assert_eq!(grouped.parse::<PeerId>().unwrap(), fingerprint);
        assert_eq!(
            grouped.replace('-', "").parse::<PeerId>().unwrap(),
            fingerprint
        );
        assert_eq!(fingerprint.hex().parse::<PeerId>().unwrap(), fingerprint);
        assert_eq!(
            fingerprint.to_string().parse::<PeerId>().unwrap(),
            fingerprint
        );
        assert!("not-a-station-id".parse::<PeerId>().is_err());
    }

    #[test]
    fn the_policy_bounds_the_waiting_list_per_source_address() {
        let directory = tempfile::tempdir().unwrap();
        let mut policy = Policy::modern();
        policy.waiting.per_source = 1;
        let peers = open_peers(directory.path(), &policy).unwrap();
        let source: SocketAddr = "192.0.2.7:4000".parse().unwrap();
        let first = Identity::generate().unwrap();
        let second = Identity::generate().unwrap();
        peers.record_waiting_certificate(first.certificate_der(), Some(source));
        peers.record_waiting_certificate(second.certificate_der(), Some(source));
        let waiting = peers.waiting().unwrap();
        assert_eq!(waiting.len(), 1, "one source holds one place");
        // A full source refuses the newcomer rather than evicting the peer already waiting.
        assert_eq!(waiting[0].id, first.fingerprint());
        assert_eq!(waiting[0].source, Some(source));
    }

    #[tokio::test]
    async fn mtls_refuses_an_unknown_peer_lists_it_with_its_address_and_accepts_it_after_the_operator()
     {
        let directory = tempfile::tempdir().unwrap();
        let policy = Policy::modern();
        let peers = open_peers(directory.path(), &policy).unwrap();
        let server_identity = Identity::generate().unwrap();
        let client_identity = Identity::generate().unwrap();
        let server = server_config(&server_identity, &trust_peers(peers.clone()), &policy).unwrap();
        // Modern differs from the default only in the versions it offers.
        assert_eq!(
            server
                .non_defaults()
                .iter()
                .map(|setting| setting.setting.as_str())
                .collect::<Vec<_>>(),
            ["tls_versions"]
        );
        let client =
            client_config(&client_identity, &server_identity.fingerprint(), &policy).unwrap();
        let refused = handshake(server.config, client.config).await;
        assert!(refused.is_err());
        let waiting = peers.waiting().unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].id, client_identity.fingerprint());
        assert!(
            waiting[0]
                .source
                .is_some_and(|source| source.ip().is_loopback())
        );

        peers.accept(&client_identity.fingerprint()).unwrap();
        let server = server_config(&server_identity, &trust_peers(peers), &policy).unwrap();
        let client =
            client_config(&client_identity, &server_identity.fingerprint(), &policy).unwrap();
        let (server_sees, client_sees, protocol) =
            handshake(server.config, client.config).await.unwrap();
        assert_eq!(server_sees, client_identity.fingerprint());
        assert_eq!(client_sees, server_identity.fingerprint());
        assert_eq!(protocol.as_deref(), Some(STATION_ALPN));
    }

    #[tokio::test]
    async fn a_client_refuses_a_server_that_is_not_the_pinned_station() {
        let policy = Policy::modern();
        let server_identity = Identity::generate().unwrap();
        let client_identity = Identity::generate().unwrap();
        let other = Identity::generate().unwrap();
        let server = server_config(&server_identity, &Trust::AnyWithKeyProof, &policy).unwrap();
        let client = client_config(&client_identity, &other.fingerprint(), &policy).unwrap();
        assert!(handshake(server.config, client.config).await.is_err());
    }

    #[tokio::test]
    async fn ca_signed_peer_connects_when_subject_and_san_match_listener_globs() {
        let directory = tempfile::tempdir().unwrap();
        let policy = Policy::modern();
        let (ca_pem, issuer) = ca();
        let ca_path = directory.path().join("ca.pem");
        fs::write(&ca_path, ca_pem).unwrap();
        let server_identity = signed_identity(&issuer, "AI6 Server");
        let client_identity = signed_identity(&issuer, "AI6 Client");
        let trust = |subject: &str| {
            Trust::Ca(CaPolicy {
                ca_file: ca_path.clone(),
                subject: vec![subject.to_owned()],
                san: vec!["localhost".to_owned()],
                ip_in_dns: true,
            })
        };
        let server = server_config(&server_identity, &trust("*AI6 Client*"), &policy).unwrap();
        let client =
            client_config(&client_identity, &server_identity.fingerprint(), &policy).unwrap();
        assert!(handshake(server.config, client.config).await.is_ok());

        let server = server_config(&server_identity, &trust("*Somebody Else*"), &policy).unwrap();
        let client =
            client_config(&client_identity, &server_identity.fingerprint(), &policy).unwrap();
        assert!(handshake(server.config, client.config).await.is_err());
    }

    #[test]
    fn a_sealing_key_is_vouched_for_by_its_station_s_identity_and_no_other() {
        let identity = Identity::generate().unwrap();
        let other = Identity::generate().unwrap();
        let own = identity.fingerprint().to_string();
        let directory = tempfile::tempdir().unwrap();
        let signed = sign_sealing_key(&identity, "station-a", "AAAA", directory.path()).unwrap();
        assert!(check_sealing_key(&signed, None).is_ok());
        assert!(check_sealing_key(&signed, Some(&own)).is_ok());
        assert!(check_sealing_key(&signed, Some(&other.fingerprint().to_string())).is_err());
        let mut swapped = signed.clone();
        swapped.public_key = "BBBB".to_owned();
        assert!(check_sealing_key(&swapped, None).is_err());
        let mut moved = signed.clone();
        moved.station = "station-b".to_owned();
        assert!(check_sealing_key(&moved, None).is_err());
        let unsigned = StationSealingKey::new("station-a", "AAAA");
        assert!(check_sealing_key(&unsigned, None).is_ok());
        assert!(check_sealing_key(&unsigned, Some(&own)).is_err());
    }

    #[test]
    fn a_sealing_key_follows_a_pin_through_the_identities_that_vouched_for_each_other_and_no_further()
     {
        let directory = tempfile::tempdir().unwrap();
        let (first, second, third) = (
            Identity::generate().unwrap(),
            Identity::generate().unwrap(),
            Identity::generate().unwrap(),
        );
        let pin = |identity: &Identity| identity.fingerprint().to_string();
        record_succession(directory.path(), &first, &second).unwrap();
        let signed = sign_sealing_key(&second, "a", "AAAA", directory.path()).unwrap();
        assert!(check_sealing_key(&signed, Some(&pin(&second))).is_ok());
        assert!(
            check_sealing_key(&signed, Some(&pin(&first))).is_ok(),
            "a pin on the identity that vouched for the signer holds"
        );
        // Two rotations: the first pin still leads to the third identity.
        record_succession(directory.path(), &second, &third).unwrap();
        let signed = sign_sealing_key(&third, "a", "AAAA", directory.path()).unwrap();
        assert!(check_sealing_key(&signed, Some(&pin(&first))).is_ok());
        assert!(check_sealing_key(&signed, Some(&pin(&second))).is_ok());
        // Recording the same step again changes nothing.
        record_succession(directory.path(), &second, &third).unwrap();
        assert_eq!(sealing_succession(directory.path()).len(), 2);

        // An identity nobody vouched for is refused, with or without the real links.
        let attacker = Identity::generate().unwrap();
        let bare =
            sign_sealing_key(&attacker, "a", "AAAA", tempfile::tempdir().unwrap().path()).unwrap();
        assert!(check_sealing_key(&bare, Some(&pin(&first))).is_err());
        let mut borrowed = bare.clone();
        borrowed.succession = signed.succession.clone();
        assert!(
            check_sealing_key(&borrowed, Some(&pin(&first))).is_err(),
            "the links lead to the third identity, not to the attacker"
        );
        // A link the attacker made in the first identity's name does not verify.
        let forged = tempfile::tempdir().unwrap();
        record_succession(forged.path(), &attacker, &attacker).unwrap();
        let mut forged_link = sealing_succession(forged.path());
        let real = sealing_succession(directory.path());
        forged_link[0].certificate = real[0].certificate.clone();
        let mut claim = bare;
        claim.succession = forged_link;
        assert!(check_sealing_key(&claim, Some(&pin(&first))).is_err());
        // Nothing vouched for the third identity beyond a stranger's pin.
        assert!(check_sealing_key(&signed, Some(&pin(&attacker))).is_err());
    }

    #[test]
    fn a_successor_replaced_before_the_switch_gets_its_own_link_and_the_old_pin_still_holds() {
        let directory = tempfile::tempdir().unwrap();
        let (old, first, second) = (
            Identity::generate().unwrap(),
            Identity::generate().unwrap(),
            Identity::generate().unwrap(),
        );
        let pin = old.fingerprint().to_string();
        record_succession(directory.path(), &old, &first).unwrap();
        // The switch to `first` did not happen and `second` replaced it.
        record_succession(directory.path(), &old, &second).unwrap();
        assert_eq!(sealing_succession(directory.path()).len(), 1);
        let signed = sign_sealing_key(&second, "a", "AAAA", directory.path()).unwrap();
        assert!(check_sealing_key(&signed, Some(&pin)).is_ok());
        // Recording the same step again keeps the one link.
        record_succession(directory.path(), &old, &second).unwrap();
        assert_eq!(sealing_succession(directory.path()).len(), 1);
    }

    #[test]
    fn a_looser_policy_is_reported() {
        let identity = Identity::generate().unwrap();
        let mut policy = Policy::modern();
        policy.check_validity = false;
        let built = server_config(&identity, &Trust::AnyWithKeyProof, &policy).unwrap();
        assert!(
            built
                .non_defaults()
                .iter()
                .any(|setting| setting.setting == "check_validity")
        );
        assert_eq!(
            built.non_defaults().len(),
            2,
            "the versions and the validity check"
        );
    }

    /// Runs one handshake over loopback. On success: the fingerprint each side saw of the
    /// other, and the protocol the server negotiated.
    async fn handshake(
        server: ServerConfig,
        client: ClientConfig,
    ) -> Result<(PeerId, PeerId, Option<Vec<u8>>), PeerError> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = Arc::new(server);
        let accepted = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            accept(server, stream).await.map(|(stream, peer)| {
                (
                    peer.fingerprint,
                    stream.get_ref().1.alpn_protocol().map(<[u8]>::to_vec),
                )
            })
        });
        let stream = TcpStream::connect(address).await.unwrap();
        let dialed = dial(Arc::new(client), stream).await;
        let accepted = accepted.await.unwrap();
        match (dialed, accepted) {
            (Ok((_, server_peer)), Ok((client_fingerprint, protocol))) => {
                Ok((client_fingerprint, server_peer.fingerprint, protocol))
            }
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    fn ca() -> (String, Issuer<'static, KeyPair>) {
        let key = KeyPair::generate().unwrap();
        let mut parameters = CertificateParams::new(Vec::<String>::new()).unwrap();
        parameters.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        parameters
            .distinguished_name
            .push(DnType::CommonName, "AI6 test CA");
        let certificate = parameters.self_signed(&key).unwrap();
        let pem = certificate.pem();
        (pem, Issuer::new(parameters, key))
    }

    fn signed_identity(issuer: &Issuer<'_, KeyPair>, common_name: &str) -> Identity {
        let key = KeyPair::generate().unwrap();
        let mut parameters = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
        parameters
            .distinguished_name
            .push(DnType::CommonName, common_name);
        let certificate = parameters.signed_by(&key, issuer).unwrap();
        Identity::from_pem(&format!("{}{}", certificate.pem(), key.serialize_pem())).unwrap()
    }
}
