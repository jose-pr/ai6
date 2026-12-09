//! Values sealed to named Stations: the Station's sealing key, the [`Vault`] that seals and opens
//! what the Registry holds, and the `registry` secret provider over it.
//!
//! A value is sealed separately to each Station, in a sealed box (X25519, XSalsa20-Poly1305) only
//! that Station's key opens. What is sealed names who it is sealed to, with their public keys, so
//! a later write goes to those Stations and no others whatever the Registry's records say: writing
//! a Station into a record gives it nothing. A Station's key is its own, kept beside its identity:
//! the identity's key signs TLS handshakes, may come from a CA and may be replaced, and a signing
//! key is not used to decrypt.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::path::Path;
use std::sync::Arc;

mod envelope;
mod marks;
mod ownership;
pub mod prompts;
mod requests;
mod signing;
mod stations;

#[cfg(feature = "station-tls")]
pub(crate) use ownership::match_dir_owner;
use ownership::sealing_file_error;

pub use envelope::{
    OpenedValue, Scope, ScopeKeyInfo, ValueDigest, ValueInfo, list_scopes, list_values,
};
pub use marks::{MARKS_FILE, Marks};
pub use requests::{RequestStatus, SecretOutcome, SecretRequest, ask, status};
pub use signing::{
    CERTIFICATE_FILE, Certificate, DEFAULT_CLOCK_SKEW, DEFAULT_DEVICE_LIFETIME_MAX,
    DEFAULT_REQUEST_LIFETIME, DEFAULT_REQUEST_LIFETIME_MAX, DEFAULT_REVOCATION_REFRESH,
    DeviceCertificate, DeviceChain, DeviceIdentity, EPOCH_FILE, EpochStore,
    PREVIOUS_CERTIFICATE_FILE, PROMPT_KEY_FILE, PromptIdentity, PromptKey, PromptPublicKey,
    PublicKey, Purpose, REVOKED_FILE, Revocation, SIGNING_KEY_FILE, STATION_PROOF_HEADER,
    STATION_PROOF_MAX_BYTES, Signer, SignerBuilder, SigningKey, StationCertificate,
    StationCredential, TRUST_FILE, Trust, TrustBuilder, TrustFile, VerifiedStation,
    device_key_subject, device_proof_message, device_subject, prompt_answer_message,
    publish_revocation, station_subject, verify_device, verify_prompt_station,
};
pub use stations::{
    StationIdentity, clear_previous_station_certificate, previous_station_certificate,
    publish_station_certificate, publish_station_rotation, station_certificate,
    station_certificate_revision,
};

use base64::Engine as _;
use crypto_box::aead::OsRng;
use guatiao::library::ProviderError;
use guatiao::{Alloc, FromValue, Schema, Secret, Status, ToValue, Value};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

pub use super::secret_kind::REGISTRY_PROVIDER;
use super::secret_kind::{SecretAsk, SecretProvider, SecretRead, SecretStore, SecretStored};
use crate::directorates::registry::backend::RegistryBackend;
use crate::directorates::registry::sealed::{SealedCopy, SealedExpect, SealedWriteError};

/// The file beside a Station's identity that holds its sealing key.
pub const SEALING_KEY_FILE: &str = "sealing.key";

fn base64_text(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn from_base64(text: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(text).ok()
}

/// A Station's private sealing key. `Debug` shows only the public half.
pub struct SealingKey(crypto_box::SecretKey);

impl SealingKey {
    /// A new key.
    pub fn generate() -> Self {
        Self(crypto_box::SecretKey::generate(&mut OsRng))
    }

    fn from_text_for(path: &Path, text: &str) -> io::Result<Self> {
        let text = Zeroizing::new(text.to_owned());
        let bytes = Zeroizing::new(from_base64(text.trim()).ok_or_else(|| bad_key(path))?);
        let bytes: [u8; 32] = bytes.as_slice().try_into().map_err(|_| bad_key(path))?;
        Ok(Self(crypto_box::SecretKey::from_bytes(bytes)))
    }

    /// Opens an existing sealing key in `path` without creating one. On Unix, the key file
    /// must be named directly.
    ///
    /// # Errors
    ///
    /// When the file does not exist, cannot be read, or holds no key; the message names the path,
    /// never the key.
    pub fn open_existing(path: &Path) -> io::Result<Self> {
        let text = match read_key_file(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!(
                        "{} does not exist (this host has no sealing key yet)",
                        path.display()
                    ),
                ));
            }
            Err(error) => return Err(sealing_file_error(path, "read", error)),
        };
        tighten_existing(path)?;
        Self::from_text_for(path, &text)
    }

    /// The key in `path`, creating it readable only by this user on first use. On Unix, the key
    /// file must be named directly.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or made, or holds no key; the message names the path, never
    /// the key.
    pub fn open_or_create(path: &Path) -> io::Result<Self> {
        match read_key_file(path) {
            Ok(text) => {
                tighten_existing(path)?;
                Self::from_text_for(path, &text)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let key = Self::generate();
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| sealing_file_error(parent, "create", error))?;
                }
                let text = Zeroizing::new(base64_text(&key.0.to_bytes()) + "\n");
                match write_new_private(path, text.as_bytes()) {
                    Ok(()) => Ok(key),
                    // Another process made it first: its key is the one.
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        Self::open_or_create(path)
                    }
                    Err(error) => Err(sealing_file_error(path, "write", error)),
                }
            }
            Err(error) => Err(sealing_file_error(path, "read", error)),
        }
    }

    /// The public half.
    pub fn public_key(&self) -> SealingPublicKey {
        SealingPublicKey(self.0.public_key())
    }

    fn open(&self, sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        self.0.unseal(sealed).ok().map(Zeroizing::new)
    }
}

impl fmt::Debug for SealingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SealingKey")
            .field(&self.public_key())
            .finish()
    }
}

fn bad_key(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{} holds no sealing key", path.display()),
    )
}

/// Makes `path`, which must not exist, holding `bytes`, readable and writable by this user alone:
/// mode `0600` on Unix, and on Windows an access list of its own that grants this user full
/// control and nobody else anything. A key is never written to a file that others can open.
///
/// # Errors
///
/// [`io::ErrorKind::AlreadyExists`] when `path` exists; the system's otherwise.
pub fn create_private_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_new_private(path, bytes)
}

/// Writes `bytes` to `path` atomically, matching its parent directory's owner when running as
/// `root` on Unix so files created in a Station's sealing directory stay owned by the Station
/// user. On Unix, a symlink at `path` is replaced as a directory entry.
///
/// # Errors
///
/// When the file cannot be written or its ownership cannot be matched; the message names `path`
/// and the fix.
pub fn write_sealing_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    signing::replace_file(path, bytes).map_err(|error| sealing_file_error(path, "write", error))
}

#[cfg(unix)]
fn write_new_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    ownership::stage_file(path, bytes, 0o600)?
        .persist_noclobber(path)
        .map(|_| ())
        .map_err(|error| error.error)
}

#[cfg(windows)]
fn write_new_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    crate::private_file::create_new(path, bytes)
}

/// Where there are no owner-only files to make, the file is made as it is.
#[cfg(not(any(unix, windows)))]
fn write_new_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(unix)]
fn read_key_file(path: &Path) -> io::Result<String> {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let mut text = String::new();
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?
        .read_to_string(&mut text)?;
    Ok(text)
}

#[cfg(not(unix))]
fn read_key_file(path: &Path) -> io::Result<String> {
    std::fs::read_to_string(path)
}

/// Takes every access but this user's off a key file made before keys were kept that way. Unix
/// keeps the mode the file was made with.
#[cfg(windows)]
fn tighten_existing(path: &Path) -> io::Result<()> {
    crate::private_file::restrict(path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "{}: its access list cannot be restricted: {error}",
                path.display()
            ),
        )
    })
}

#[cfg(not(windows))]
fn tighten_existing(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// A Station's public sealing key.
#[derive(Clone, PartialEq, Eq)]
pub struct SealingPublicKey(crypto_box::PublicKey);

impl SealingPublicKey {
    /// The key as the Registry records it: base64.
    pub fn to_text(&self) -> String {
        base64_text(self.0.as_bytes())
    }

    /// The key `text` spells, or `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let bytes: [u8; 32] = from_base64(text)?.try_into().ok()?;
        Some(Self(crypto_box::PublicKey::from_bytes(bytes)))
    }

    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>, VaultError> {
        self.0
            .seal(&mut OsRng, plain)
            .map_err(|_| VaultError::Sealing)
    }
}

impl fmt::Debug for SealingPublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SealingPublicKey")
            .field(&self.to_text())
            .finish()
    }
}

/// Why a [`Vault`] could not do what it was asked. Never holds a value.
#[non_exhaustive]
#[derive(Debug)]
pub enum VaultError {
    /// There is no such value.
    NotFound,
    /// The value is not sealed to this Station.
    NotNamed,
    /// This Station's copy does not open with its key, or is not what a [`Vault`] seals.
    Unreadable,
    /// A Station has published no usable sealing key.
    NoKey(String),
    /// A Station's published key is not signed by the identity named for it.
    Unverified(String),
    /// Nothing could be sealed.
    Sealing,
    /// The value is at another revision than the one asked about.
    Conflict {
        /// What it is at; `None` when it does not exist.
        held: Option<u64>,
    },
    /// The Registry failed.
    Registry(io::Error),
    /// A file in the Station's sealing directory could not be read or written.
    SealingFile {
        /// The file that could not be accessed.
        path: std::path::PathBuf,
        /// What the system returned.
        error: io::Error,
    },
    /// The scope has no key yet.
    NoScopeKey(String),
    /// A scope that is not `global`, `operation:<id>` or `compartment:<id>`.
    BadScope(String),
    /// The last Station of a scope cannot be removed.
    LastStation,
    /// The value exists in another scope.
    WrongScope,
    /// A rotation of the scope's key has not reached the value yet; read again.
    Stale,
    /// The Registry holds a record older than one this Station already accepted.
    Rollback(String),
    /// A rotation of the scope's key is unfinished and this Station cannot finish it.
    Rotating(String),
    /// The reader may not read the scope the value is in, with the words it was told.
    Refused(String),
    /// A record or request carries no signature, and this Station accepts none unsigned.
    Unsigned(String),
    /// A record or request is signed, and the signature or the key behind it is not trusted.
    Untrusted(String, String),
    /// This Station holds no key it may sign scope-key records with.
    NoSigner,
    /// There is no epoch of M to sign in.
    NoTerm,
    /// A Station has no certificate that vouches for its sealing key, with why.
    Uncertified(String, String),
    /// A request is dated ahead of this Station's clock by more than the skew allowed: it may
    /// hold later.
    NotYetValid(String),
    /// The operating system's random generator failed, so nothing could be signed.
    Signing,
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("no such sealed value"),
            Self::NotNamed => f.write_str("the value is not sealed to this Station"),
            Self::Unreadable => f.write_str("this Station's sealed copy cannot be opened"),
            Self::NoKey(station) => write!(f, "Station {station:?} has no usable sealing key"),
            Self::Unverified(station) => write!(
                f,
                "Station {station:?}'s sealing key is not signed by the identity named for it"
            ),
            Self::Sealing => f.write_str("the value could not be sealed"),
            Self::Conflict { held: Some(held) } => {
                write!(f, "the sealed value is at revision {held} now")
            }
            Self::Conflict { held: None } => f.write_str("the sealed value does not exist"),
            Self::Registry(error) => write!(f, "the Registry failed: {error}"),
            Self::SealingFile { path, error } => {
                if error.to_string().contains("Station's sealing directory") {
                    write!(f, "cannot access {}: {error}", path.display())
                } else {
                    write!(
                        f,
                        "cannot access {}: {error}; ensure files in the Station's sealing \
                         directory belong to and are writable by the Station user (for example \
                         `chown` to the Station user)",
                        path.display()
                    )
                }
            }
            Self::NoScopeKey(scope) => write!(f, "scope {scope:?} has no key"),
            Self::BadScope(scope) => write!(
                f,
                "{scope:?} is not a scope: use global, operation:<id> or compartment:<id>"
            ),
            Self::LastStation => f.write_str("the last Station of a scope cannot be removed"),
            Self::WrongScope => f.write_str("the value exists in another scope"),
            Self::Stale => f.write_str("the scope's key is being rotated; read again"),
            Self::Rollback(label) => write!(
                f,
                "the Registry holds {label:?} older than this Station already accepted"
            ),
            Self::Rotating(scope) => write!(
                f,
                "a rotation of scope {scope:?} is unfinished and this Station cannot finish it"
            ),
            Self::Refused(why) => write!(f, "the value may not be read: {why}"),
            Self::Unsigned(label) => write!(
                f,
                "{label:?} is not signed, and this Station accepts nothing unsigned"
            ),
            Self::Untrusted(label, why) => write!(f, "{label:?} is refused: {why}"),
            Self::NoSigner => f.write_str(
                "this Station holds no key M signs scope-key records with, so it cannot change one",
            ),
            Self::NoTerm => f.write_str("M's key has not been taken up, so nothing is signed"),
            Self::Uncertified(station, why) => write!(
                f,
                "Station {station:?} is not certified: {why}; certify it with \
                 `ai6 secret-trust certify-station`"
            ),
            Self::NotYetValid(label) => write!(
                f,
                "{label:?} is dated ahead of this Station's clock; it is left to be taken later"
            ),
            Self::Signing => {
                f.write_str("the operating system's random generator failed: nothing was signed")
            }
        }
    }
}

impl std::error::Error for VaultError {}

impl From<io::Error> for VaultError {
    fn from(error: io::Error) -> Self {
        Self::Registry(error)
    }
}

impl From<SealedWriteError> for VaultError {
    fn from(error: SealedWriteError) -> Self {
        match error {
            SealedWriteError::Conflict { held } => Self::Conflict { held },
            SealedWriteError::Io(error) => Self::Registry(error),
        }
    }
}

/// What is sealed to each Station.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    /// Who it is sealed to: Station ID and public key. A later write seals to exactly these.
    recipients: BTreeMap<String, String>,
    value: String,
}

impl Drop for Envelope {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

/// A value this Station opened. `Debug` shows who holds it and its revision.
pub struct Opened {
    /// The value.
    pub value: Zeroizing<String>,
    /// The revision it was read at.
    pub revision: u64,
    /// The Stations it is sealed to.
    pub stations: BTreeSet<String>,
    recipients: BTreeMap<String, String>,
}

impl fmt::Debug for Opened {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Opened")
            .field("revision", &self.revision)
            .field("stations", &self.stations)
            .finish_non_exhaustive()
    }
}

/// A Station to seal to, and optionally the identity its key must be signed by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipient {
    station: String,
    fingerprint: Option<String>,
}

impl Recipient {
    /// The Station `station`, on the strength of the key it published.
    pub fn named(station: impl Into<String>) -> Self {
        Self {
            station: station.into(),
            fingerprint: None,
        }
    }

    /// Also requires its key to be signed by the identity with this fingerprint.
    #[must_use]
    pub fn pinned(mut self, fingerprint: impl Into<String>) -> Self {
        self.fingerprint = Some(fingerprint.into());
        self
    }

    /// The Station.
    pub fn station(&self) -> &str {
        &self.station
    }
}

/// One Station's access to what is sealed in the Registry.
pub struct Vault {
    registry: Arc<dyn RegistryBackend>,
    station: String,
    key: Arc<SealingKey>,
    marks: Arc<Marks>,
    trust: Arc<Trust>,
    signer: Option<Signer>,
    identity: Option<Arc<StationIdentity>>,
    weakened: Vec<String>,
    clock: Option<Arc<dyn Fn() -> f64 + Send + Sync>>,
}

impl fmt::Debug for Vault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Vault")
            .field("station", &self.station)
            .finish_non_exhaustive()
    }
}

impl Vault {
    /// `station`'s access, with its key.
    pub fn new(
        registry: Arc<dyn RegistryBackend>,
        station: impl Into<String>,
        key: Arc<SealingKey>,
    ) -> Self {
        Self {
            registry,
            station: station.into(),
            key,
            marks: Arc::new(Marks::in_memory()),
            trust: Arc::new(Trust::default()),
            signer: None,
            identity: None,
            weakened: Vec::new(),
            clock: None,
        }
    }

    fn trust_time(&self) -> f64 {
        self.clock
            .as_ref()
            .map_or_else(envelope::unix_now, |clock| clock())
    }

    /// What this Station trusts.
    pub fn trust(&self) -> &Trust {
        &self.trust
    }

    /// Whether this Station can change a scope-key record: it holds M's key, or accepts them
    /// unsigned.
    pub fn can_sign(&self) -> bool {
        self.signer.is_some() || self.trust.accepts_unsigned()
    }

    /// The Station.
    pub fn station(&self) -> &str {
        &self.station
    }

    /// The Registry it reads.
    pub fn registry(&self) -> &dyn RegistryBackend {
        self.registry.as_ref()
    }

    /// Opens `name` with this Station's key.
    ///
    /// # Errors
    ///
    /// [`VaultError::NotFound`], [`VaultError::NotNamed`], [`VaultError::Unreadable`], or the
    /// Registry's.
    pub fn open(&self, name: &str) -> Result<Opened, VaultError> {
        let record = self
            .registry
            .sealed_value(name)?
            .ok_or(VaultError::NotFound)?;
        let copy = record
            .copies
            .get(&self.station)
            .ok_or(VaultError::NotNamed)?;
        let sealed = from_base64(&copy.sealed).ok_or(VaultError::Unreadable)?;
        let plain = self.key.open(&sealed).ok_or(VaultError::Unreadable)?;
        let envelope: Envelope =
            serde_json::from_slice(&plain).map_err(|_| VaultError::Unreadable)?;
        Ok(Opened {
            value: Zeroizing::new(envelope.value.clone()),
            revision: record.revision,
            stations: envelope.recipients.keys().cloned().collect(),
            recipients: envelope.recipients.clone(),
        })
    }

    /// Seals `value` to `stations`, as `expect` allows; the caller need not be one of them. Each
    /// is sealed to the key its certificate names, as for a scope key, unless the trust takes
    /// [uncertified Stations](TrustBuilder::uncertified_stations).
    ///
    /// # Errors
    ///
    /// [`VaultError::Uncertified`], [`VaultError::NoKey`] or [`VaultError::Unverified`] for a
    /// Station, [`VaultError::Conflict`], or the Registry's.
    pub fn seal_to(
        &self,
        name: &str,
        value: &str,
        stations: &[Recipient],
        expect: SealedExpect,
        now: f64,
    ) -> Result<u64, VaultError> {
        if stations.is_empty() {
            return Err(VaultError::Sealing);
        }
        let mut recipients = BTreeMap::new();
        for recipient in stations {
            recipients.insert(
                recipient.station.clone(),
                self.certified_key(recipient, false, self.trust_time())?
                    .to_text(),
            );
        }
        self.write(name, value, &recipients, expect, now)
    }

    /// Replaces `name` with `value`, sealed to the Stations it names, when it is at `expect`.
    /// Only a Station it is sealed to can.
    ///
    /// # Errors
    ///
    /// [`VaultError::Conflict`] when it is at another revision; those of [`open`](Self::open).
    pub fn replace(
        &self,
        name: &str,
        value: &str,
        expect: u64,
        now: f64,
    ) -> Result<u64, VaultError> {
        let current = self.open(name)?;
        if current.revision != expect {
            return Err(VaultError::Conflict {
                held: Some(current.revision),
            });
        }
        self.write(
            name,
            value,
            &current.recipients,
            SealedExpect::Revision(expect),
            now,
        )
    }

    /// Seals `name` to one more Station, as of the revision this Station can open. Only a Station
    /// it is sealed to can.
    ///
    /// # Errors
    ///
    /// Those of [`seal_to`](Self::seal_to) and [`open`](Self::open).
    pub fn add_station(
        &self,
        name: &str,
        station: &Recipient,
        now: f64,
    ) -> Result<u64, VaultError> {
        let current = self.open(name)?;
        let mut recipients = current.recipients.clone();
        recipients.insert(
            station.station.clone(),
            self.certified_key(station, false, self.trust_time())?
                .to_text(),
        );
        self.write(
            name,
            &current.value,
            &recipients,
            SealedExpect::Revision(current.revision),
            now,
        )
    }

    /// Stops sealing `name` to `station` from the next revision on: what that Station already
    /// opened stays with it, and a login it held should be replaced. Only a Station it is sealed
    /// to can, and the last Station cannot be removed.
    ///
    /// # Errors
    ///
    /// Those of [`open`](Self::open), and [`VaultError::Sealing`] for the last Station.
    pub fn remove_station(&self, name: &str, station: &str, now: f64) -> Result<u64, VaultError> {
        let current = self.open(name)?;
        let mut recipients = current.recipients.clone();
        recipients.remove(station);
        if recipients.is_empty() {
            return Err(VaultError::Sealing);
        }
        self.write(
            name,
            &current.value,
            &recipients,
            SealedExpect::Revision(current.revision),
            now,
        )
    }

    fn write(
        &self,
        name: &str,
        value: &str,
        recipients: &BTreeMap<String, String>,
        expect: SealedExpect,
        now: f64,
    ) -> Result<u64, VaultError> {
        let envelope = Envelope {
            recipients: recipients.clone(),
            value: value.to_owned(),
        };
        let plain = Zeroizing::new(serde_json::to_vec(&envelope).map_err(|_| VaultError::Sealing)?);
        let mut copies = BTreeMap::new();
        for (station, key) in recipients {
            let public =
                SealingPublicKey::parse(key).ok_or_else(|| VaultError::NoKey(station.clone()))?;
            copies.insert(
                station.clone(),
                SealedCopy {
                    key: key.clone(),
                    sealed: base64_text(&public.seal(&plain)?),
                },
            );
        }
        Ok(self
            .registry
            .store_sealed(name, &copies, &self.station, expect, now)?)
    }
}
/// Builds a [`Vault`]: set what differs from the defaults, then [`build`](Self::build).
#[derive(Debug)]
#[must_use]
pub struct VaultBuilder(Vault);

impl Vault {
    /// A builder over what [`Vault::new`] makes.
    pub fn builder(
        registry: Arc<dyn RegistryBackend>,
        station: impl Into<String>,
        key: Arc<SealingKey>,
    ) -> VaultBuilder {
        VaultBuilder(Self::new(registry, station, key))
    }

    /// A builder over this value, to change what it holds.
    pub fn into_builder(self) -> VaultBuilder {
        VaultBuilder(self)
    }
}

impl VaultBuilder {
    /// The finished [`Vault`].
    #[must_use]
    pub fn build(self) -> Vault {
        self.0
    }

    /// Reads the time certificates are checked at from `clock` (Unix seconds) instead of the
    /// system's.
    pub fn clock(mut self, clock: impl Fn() -> f64 + Send + Sync + 'static) -> Self {
        self.0.clock = Some(Arc::new(clock));
        self
    }

    /// Trusts what `trust` says: by default strict with no root, which refuses every scope-key
    /// record.
    pub fn trust(mut self, trust: Trust) -> Self {
        self.0.trust = Arc::new(trust);
        self
    }

    /// Lets this Station sign scope-key records and secret requests as M, with `signer`.
    pub fn signer(mut self, signer: Signer) -> Self {
        self.0.signer = Some(signer);
        self
    }

    /// Keeps what this Station accepts of the Registry's secret records in `marks`, so a record
    /// older than one accepted is refused (see [`Marks`]).
    pub fn marks(mut self, marks: Arc<Marks>) -> Self {
        self.0.marks = marks;
        self
    }
}

/// The sealing key `recipient` published, checked against its pin when it has one; only a trust
/// that takes uncertified Stations seals to it.
fn published_key_of(
    registry: &dyn RegistryBackend,
    recipient: &Recipient,
) -> Result<SealingPublicKey, VaultError> {
    let station = &recipient.station;
    let record = registry
        .sealing_key(station)?
        .ok_or_else(|| VaultError::NoKey(station.clone()))?;
    check_published(&record, recipient.fingerprint.as_deref())
        .map_err(|()| VaultError::Unverified(station.clone()))?;
    SealingPublicKey::parse(&record.public_key).ok_or_else(|| VaultError::NoKey(station.clone()))
}

/// Whether a published key is what a seal may trust: signed by the identity `fingerprint` names
/// when one is named, and a signature it carries must hold either way.
#[cfg(feature = "station-tls")]
fn check_published(
    record: &crate::directorates::registry::sealed::StationSealingKey,
    fingerprint: Option<&str>,
) -> Result<(), ()> {
    crate::station::identity::check_sealing_key(record, fingerprint)
}

/// A build with no Station identity cannot check a signature, so it cannot honour a named one.
#[cfg(not(feature = "station-tls"))]
fn check_published(
    _record: &crate::directorates::registry::sealed::StationSealingKey,
    fingerprint: Option<&str>,
) -> Result<(), ()> {
    if fingerprint.is_some() {
        Err(())
    } else {
        Ok(())
    }
}

/// What one sealed secret names besides `key`.
#[derive(ToValue, FromValue, Schema, Default)]
#[map(crate = ::guatiao, deny_unknown_fields)]
pub struct RegistrySecretFields {
    /// The Stations a new value is sealed to. A value that exists keeps the Stations it names;
    /// another Station is added by one that holds it.
    #[schema(title = "Stations a new value is sealed to")]
    pub stations: Option<Vec<String>>,
    /// The scope whose key encrypts a new value: `global`, `operation:<id>` or
    /// `compartment:<id>`. A value that exists stays in its scope.
    #[schema(title = "Scope of a new value")]
    pub scope: Option<String>,
    /// The Operation a new value belongs to: with no `scope` named, its scope is that Operation's,
    /// `operation:<id>`, and not `global`.
    #[schema(title = "Operation a new value belongs to")]
    pub operation: Option<String>,
    /// The certificate fingerprint each Station's sealing key must be signed by, by Station, for a
    /// scope key made now. It is kept in the key record and checked at every rotation.
    #[schema(title = "Fingerprints Stations' sealing keys must be signed by")]
    pub pins: Option<std::collections::BTreeMap<String, String>>,
}

/// Decides whether the reader a provider was built for may read a value in a scope; the words
/// it refuses with go to the reader's error, so they name no value.
pub type ReadGuard = Arc<dyn Fn(&Scope) -> Result<(), String> + Send + Sync>;

/// `registry`: values sealed in the Registry to named Stations.
pub struct RegistrySecrets {
    vault: Arc<Vault>,
    guard: Option<ReadGuard>,
}

impl fmt::Debug for RegistrySecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegistrySecrets")
            .field("vault", &self.vault)
            .field("guarded", &self.guard.is_some())
            .finish()
    }
}

impl RegistrySecrets {
    /// The provider over `vault`, which reads `global` values and no others until it is given a
    /// guard.
    pub fn new(vault: Arc<Vault>) -> Self {
        Self { vault, guard: None }
    }

    /// Asks `guard` before a value is opened, in whatever scope it is.
    #[must_use]
    pub fn guard(mut self, guard: ReadGuard) -> Self {
        self.guard = Some(guard);
        self
    }

    /// Writes `value` as `key`. A value under a scope key stays there; one an earlier build
    /// sealed to each Station is replaced as it was; a new one goes under `fields.scope`
    /// (`global` when none), making that scope's key for `fields.stations` when it has none.
    fn store_value(
        &self,
        key: &str,
        value: &str,
        expect: Option<u64>,
        fields: &RegistrySecretFields,
        now: f64,
    ) -> Result<u64, VaultError> {
        let vault = &self.vault;
        if let Some(held) = vault.value_info(key)? {
            let expect = expect.map_or(
                SealedExpect::Revision(held.revision),
                SealedExpect::Revision,
            );
            return vault.write_value(key, &held.scope, value, expect, now);
        }
        if expect.is_some() {
            return Err(VaultError::Conflict { held: None });
        }
        let scope = match (&fields.scope, &fields.operation) {
            (Some(text), _) => Scope::parse(text)?,
            (None, Some(operation)) => Scope::operation(operation)?,
            (None, None) => Scope::global(),
        };
        if vault.scope_key_info(&scope)?.is_none() {
            let stations: Vec<Recipient> = fields
                .stations
                .clone()
                .unwrap_or_else(|| vec![vault.station.clone()])
                .into_iter()
                .map(
                    |station| match fields.pins.as_ref().and_then(|pins| pins.get(&station)) {
                        Some(pin) => Recipient::named(station).pinned(pin.clone()),
                        None => Recipient::named(station),
                    },
                )
                .collect();
            vault.put_scope_key(&scope, &stations, now)?;
        }
        vault.write_value(key, &scope, value, SealedExpect::Absent, now)
    }

    fn now() -> f64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |elapsed| elapsed.as_secs_f64())
    }
}

fn provider_error(error: &VaultError) -> ProviderError {
    let status = match error {
        VaultError::NotFound => Status::GUATIAO_ERR_NOT_FOUND,
        VaultError::Conflict { .. } | VaultError::Stale => Status::GUATIAO_ERR_BUSY,
        _ => Status::GUATIAO_ERR_BAD_VALUE,
    };
    ProviderError::new(status, &error.to_string())
}

fn bad_value(message: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, message)
}

impl SecretProvider for RegistrySecrets {
    fn read(&self, ask: &Value) -> Result<Value, ProviderError> {
        let ask = SecretAsk::from_value(ask).map_err(|error| bad_value(&error.to_string()))?;
        let fields = RegistrySecretFields::from_value(&Value::from(
            ask.fields
                .clone_in(Alloc::wiping())
                .map_err(|_| bad_value("the fields could not be read"))?,
        ))
        .map_err(|error| bad_value(&error.to_string()))?;
        // A secret reads from the scope it names, `global` when it names none: a value another
        // scope holds under the same name is not what was asked for. `any` takes whichever.
        let expected = match fields.scope.as_deref() {
            None => Some(Scope::global()),
            Some("any") => None,
            Some(text) => Some(Scope::parse(text).map_err(|error| provider_error(&error))?),
        };
        let guard = |scope: &Scope| match &self.guard {
            Some(guard) => guard(scope).map_err(VaultError::Refused),
            None if *scope == Scope::global() => Ok(()),
            None => Err(VaultError::Refused(format!(
                "no reader is named for scope {scope}"
            ))),
        };
        let opened = self
            .vault
            .read_value_guarded(&ask.key, expected.as_ref(), &guard)
            .map_err(|error| provider_error(&error))?;
        let (value, revision) = (
            Secret::new(opened.value.as_str().to_owned()),
            opened.revision,
        );
        SecretRead {
            value,
            revision: Some(revision.to_string()),
        }
        .to_value_in(Alloc::wiping())
        .map_err(|error| bad_value(&error.to_string()))
    }

    fn fields(&self) -> Result<Value, ProviderError> {
        RegistrySecretFields::schema()
            .map_err(|error| ProviderError::new(Status::GUATIAO_ERR_INTERNAL, &error.to_string()))
    }

    fn store(&self, request: &Value) -> Result<Value, ProviderError> {
        let request =
            SecretStore::from_value(request).map_err(|error| bad_value(&error.to_string()))?;
        let fields = RegistrySecretFields::from_value(&Value::from(
            request
                .fields
                .clone_in(Alloc::wiping())
                .map_err(|_| bad_value("the fields could not be read"))?,
        ))
        .map_err(|error| bad_value(&error.to_string()))?;
        let expect = request
            .expect
            .as_deref()
            .map(|revision| {
                revision
                    .parse::<u64>()
                    .map_err(|_| bad_value("the expected revision is not this provider's"))
            })
            .transpose()?;
        let now = Self::now();
        let value = request.value.expose();
        let revision = self
            .store_value(&request.key, value, expect, &fields, now)
            .map_err(|error| provider_error(&error))?;
        SecretStored {
            revision: Some(revision.to_string()),
        }
        .to_value_in(Alloc::wiping())
        .map_err(|error| bad_value(&error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::q::secret_kind::{SecretFields, SecretKeeper, SecretStoreError};
    use crate::directorates::registry::sealed::StationSealingKey;
    use crate::directorates::registry::store::FileRegistry;

    const NOW: f64 = 1_790_000_000.0;
    const PLANTED: &str = "planted-secret-0451";

    /// A Station with its key published in `registry`.
    fn station(registry: &Arc<dyn RegistryBackend>, name: &str) -> Vault {
        let key = Arc::new(SealingKey::generate());
        registry
            .publish_sealing_key(&StationSealingKey::new(name, key.public_key().to_text()))
            .unwrap();
        Vault::builder(registry.clone(), name, key)
            .trust(Trust::unsigned())
            .build()
    }

    fn registry(dir: &Path) -> Arc<dyn RegistryBackend> {
        Arc::new(FileRegistry::open(dir))
    }

    fn named(stations: &[&str]) -> Vec<Recipient> {
        stations
            .iter()
            .map(|name| Recipient::named(*name))
            .collect()
    }

    #[test]
    fn only_the_stations_named_can_open_a_value() {
        let dir = tempfile::tempdir().unwrap();
        let registry = registry(dir.path());
        let (a, b, c) = (
            station(&registry, "a"),
            station(&registry, "b"),
            station(&registry, "c"),
        );
        a.seal_to("v", PLANTED, &named(&["a", "b"]), SealedExpect::Absent, NOW)
            .unwrap();
        assert_eq!(a.open("v").unwrap().value.as_str(), PLANTED);
        assert_eq!(b.open("v").unwrap().value.as_str(), PLANTED);
        assert!(matches!(c.open("v"), Err(VaultError::NotNamed)));
        assert!(matches!(a.open("other"), Err(VaultError::NotFound)));
    }

    #[test]
    fn a_station_written_into_the_record_gets_nothing_at_the_next_write() {
        let dir = tempfile::tempdir().unwrap();
        let registry = registry(dir.path());
        let (a, thief) = (station(&registry, "a"), station(&registry, "thief"));
        a.seal_to("v", "one", &named(&["a"]), SealedExpect::Absent, NOW)
            .unwrap();
        let mut record = registry.sealed_value("v").unwrap().unwrap();
        record.copies.insert(
            "thief".to_owned(),
            SealedCopy {
                key: thief.key.public_key().to_text(),
                sealed: record.copies["a"].sealed.clone(),
            },
        );
        registry
            .store_sealed("v", &record.copies, "a", SealedExpect::Any, NOW)
            .unwrap();
        // Its copy of another Station's box does not open; the next write leaves it out.
        assert!(matches!(thief.open("v"), Err(VaultError::Unreadable)));
        let held = a.open("v").unwrap();
        assert_eq!(held.stations, BTreeSet::from(["a".to_owned()]));
        a.replace("v", "two", held.revision, NOW).unwrap();
        let record = registry.sealed_value("v").unwrap().unwrap();
        assert_eq!(record.copies.keys().collect::<Vec<_>>(), ["a"]);
    }

    #[test]
    fn a_key_replaced_in_the_registry_does_not_redirect_a_later_write() {
        let dir = tempfile::tempdir().unwrap();
        let registry = registry(dir.path());
        let (a, b) = (station(&registry, "a"), station(&registry, "b"));
        a.seal_to("v", "one", &named(&["a", "b"]), SealedExpect::Absent, NOW)
            .unwrap();
        let other = SealingKey::generate();
        registry
            .publish_sealing_key(&StationSealingKey::new("b", other.public_key().to_text()))
            .unwrap();
        a.replace("v", "two", 1, NOW).unwrap();
        assert_eq!(b.open("v").unwrap().value.as_str(), "two");
    }

    #[test]
    fn a_station_is_added_and_removed_only_by_one_that_holds_the_value() {
        let dir = tempfile::tempdir().unwrap();
        let registry = registry(dir.path());
        let (a, b, c) = (
            station(&registry, "a"),
            station(&registry, "b"),
            station(&registry, "c"),
        );
        a.seal_to("v", PLANTED, &named(&["a"]), SealedExpect::Absent, NOW)
            .unwrap();
        assert!(matches!(
            c.add_station("v", &Recipient::named("c"), NOW),
            Err(VaultError::NotNamed)
        ));
        a.add_station("v", &Recipient::named("b"), NOW).unwrap();
        assert_eq!(b.open("v").unwrap().value.as_str(), PLANTED);
        a.remove_station("v", "b", NOW).unwrap();
        assert!(matches!(b.open("v"), Err(VaultError::NotNamed)));
        assert!(matches!(
            a.remove_station("v", "a", NOW),
            Err(VaultError::Sealing)
        ));
        assert!(matches!(
            a.add_station("v", &Recipient::named("nobody"), NOW),
            Err(VaultError::NoKey(_))
        ));
    }

    #[test]
    fn the_key_file_is_made_once_and_read_back_and_a_bad_one_is_refused_by_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SEALING_KEY_FILE);
        let made = SealingKey::open_or_create(&path).unwrap();
        let again = SealingKey::open_or_create(&path).unwrap();
        assert_eq!(made.public_key(), again.public_key());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!format!("{made:?}").contains(text.trim()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::write(&path, "not a key\n").unwrap();
        let refused = SealingKey::open_or_create(&path).unwrap_err().to_string();
        assert!(refused.contains(SEALING_KEY_FILE), "{refused}");
        assert!(!refused.contains("not a key"), "{refused}");
    }

    #[test]
    fn the_provider_reads_a_revision_and_refuses_an_older_store_with_busy() {
        let dir = tempfile::tempdir().unwrap();
        let registry = registry(dir.path());
        let a = Arc::new(station(&registry, "a"));
        let b = station(&registry, "b");
        let keeper = SecretKeeper::new(Box::new(RegistrySecrets::new(a))).unwrap();
        assert_eq!(keeper.fields(), ["stations", "scope", "operation", "pins"]);
        let fields =
            SecretFields::from_serde(&serde_json::json!({"stations": ["a", "b"]})).unwrap();
        keeper.check_fields(&fields).unwrap();
        let stored = keeper.store("v", &fields, "one", None).unwrap();
        assert_eq!(stored.revision.as_deref(), Some("1"));
        let read = keeper.read("v", &SecretFields::default()).unwrap();
        assert_eq!(read.value.expose(), "one");
        assert_eq!(read.revision.as_deref(), Some("1"));
        assert_eq!(b.read_value("v").unwrap().value.as_str(), "one");
        keeper
            .store("v", &SecretFields::default(), "two", Some("1"))
            .unwrap();
        assert!(matches!(
            keeper.store("v", &SecretFields::default(), "old", Some("1")),
            Err(SecretStoreError::Conflict)
        ));
        assert_eq!(
            keeper
                .read("v", &SecretFields::default())
                .unwrap()
                .value
                .expose(),
            "two"
        );
    }

    #[test]
    fn a_value_is_opened_only_for_a_reader_its_scope_names_and_a_new_one_defaults_to_its_operation()
    {
        let dir = tempfile::tempdir().unwrap();
        let registry = registry(dir.path());
        let a = Arc::new(station(&registry, "a"));
        let writer = SecretKeeper::new(Box::new(RegistrySecrets::new(a.clone()))).unwrap();
        let fields = |text: serde_json::Value| SecretFields::from_serde(&text).unwrap();
        // No scope named, an Operation named: the value is the Operation's, not global.
        writer
            .store(
                "forge",
                &fields(serde_json::json!({"operation": "alpha"})),
                PLANTED,
                None,
            )
            .unwrap();
        assert_eq!(
            a.read_value("forge").unwrap().scope.as_str(),
            "operation:alpha"
        );
        writer
            .store("open", &SecretFields::default(), "for everyone", None)
            .unwrap();
        assert_eq!(a.read_value("open").unwrap().scope, Scope::global());
        let asking = fields(serde_json::json!({"scope": "operation:alpha"}));
        // With no guard only global values open, even when the secret names the scope.
        assert!(writer.read("forge", &asking).is_err());
        assert_eq!(
            writer
                .read("open", &SecretFields::default())
                .unwrap()
                .value
                .expose(),
            "for everyone"
        );
        // A guard is asked about the scope the value is really in, and says no or yes.
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = asked.clone();
        let reader_of = |allowed: &'static str| {
            let log = log.clone();
            SecretKeeper::new(Box::new(RegistrySecrets::new(a.clone()).guard(Arc::new(
                move |scope: &Scope| {
                    log.lock().unwrap().push(scope.to_string());
                    if scope.as_str() == allowed {
                        Ok(())
                    } else {
                        Err("not for this Run".to_owned())
                    }
                },
            ))))
            .unwrap()
        };
        // `any` takes whichever scope the value is in, so only the guard stands in the way.
        let any = fields(serde_json::json!({"scope": "any"}));
        assert!(reader_of("operation:other").read("forge", &any).is_err());
        assert_eq!(
            reader_of("operation:alpha")
                .read("forge", &any)
                .unwrap()
                .value
                .expose(),
            PLANTED
        );
        assert_eq!(
            *asked.lock().unwrap(),
            ["operation:alpha".to_owned(), "operation:alpha".to_owned()]
        );
    }

    #[test]
    fn the_provider_stores_under_a_scope_key_and_reads_only_the_scope_it_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let registry = registry(dir.path());
        let a = Arc::new(station(&registry, "a"));
        let b = station(&registry, "b");
        let keeper = SecretKeeper::new(Box::new(
            RegistrySecrets::new(a.clone()).guard(Arc::new(|_| Ok(()))),
        ))
        .unwrap();
        let fields = SecretFields::from_serde(
            &serde_json::json!({"stations": ["a", "b"], "scope": "operation:alpha"}),
        )
        .unwrap();
        keeper.store("forge", &fields, PLANTED, None).unwrap();
        assert_eq!(b.read_value("forge").unwrap().value.as_str(), PLANTED);
        let scoped =
            |text: &str| SecretFields::from_serde(&serde_json::json!({ "scope": text })).unwrap();
        let read = keeper.read("forge", &scoped("operation:alpha")).unwrap();
        assert_eq!(read.value.expose(), PLANTED);
        // A secret that names no scope means `global`: another scope's value is refused, unless
        // the operator says `any`.
        assert!(keeper.read("forge", &SecretFields::default()).is_err());
        assert!(keeper.read("forge", &scoped("operation:other")).is_err());
        assert_eq!(
            keeper.read("forge", &scoped("any")).unwrap().value.expose(),
            PLANTED
        );
        // A rewrite stays in the scope it was made in, whatever the fields say now.
        let other = SecretFields::from_serde(&serde_json::json!({"scope": "global"})).unwrap();
        keeper.store("forge", &other, "two", Some("1")).unwrap();
        assert_eq!(
            b.read_value("forge").unwrap().scope.as_str(),
            "operation:alpha"
        );
        assert!(matches!(
            keeper.store("forge", &SecretFields::default(), "x", Some("1")),
            Err(SecretStoreError::Conflict)
        ));
        let bad = SecretFields::from_serde(&serde_json::json!({"scope": "team:x"})).unwrap();
        assert!(keeper.store("fresh", &bad, "x", None).is_err());
    }

    #[test]
    fn a_planted_value_appears_in_no_record_debug_or_error() {
        let dir = tempfile::tempdir().unwrap();
        let registry = registry(dir.path());
        let (a, c) = (station(&registry, "a"), station(&registry, "c"));
        a.seal_to("v", PLANTED, &named(&["a"]), SealedExpect::Absent, NOW)
            .unwrap();
        let mut seen = String::new();
        for entry in walk(dir.path()) {
            seen.push_str(&String::from_utf8_lossy(&std::fs::read(entry).unwrap()));
        }
        let record = registry.sealed_value("v").unwrap().unwrap();
        seen.push_str(&format!("{record:?}"));
        seen.push_str(&serde_json::to_string(&record).unwrap());
        // What a copy holds is a sealed box, not an encoding of the value.
        let bytes = from_base64(&record.copies["a"].sealed).unwrap();
        assert!(serde_json::from_slice::<serde_json::Value>(&bytes).is_err());
        seen.push_str(&String::from_utf8_lossy(&bytes));
        let opened = a.open("v").unwrap();
        seen.push_str(&format!("{opened:?} {a:?}"));
        seen.push_str(&c.open("v").unwrap_err().to_string());
        assert_eq!(opened.value.as_str(), PLANTED, "it was there to be found");
        assert!(!seen.contains(PLANTED), "{seen}");
        assert!(!seen.contains(&base64_text(PLANTED.as_bytes())), "{seen}");
    }

    pub(crate) fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
        let mut files = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                files.extend(walk(&path));
            } else {
                files.push(path);
            }
        }
        files
    }
}
