// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Who may write the Registry's secret records: Ed25519 signatures that a Station checks against a
//! root it pinned.
//!
//! A root a person trusts signs a [`Certificate`] for M's key, and for a requester's key (the
//! gateway's). M signs every scope-key record; a requester signs every secret request. A Station
//! verifies the certificate against its pinned roots, then the signature, and refuses what is
//! unsigned, expired, signed by a key no root certified, or altered. A record's signature carries
//! M's epoch and the Registry revision, so a Station that remembers the newest pair (see
//! [`Marks`](super::Marks)) refuses a rollback.
//!
//! A Station's sealing key is trusted only through a [`StationCertificate`]: the root, or M's key
//! certified for [`Purpose::StationSealing`], vouches that the key is that Station's. A scope key is
//! wrapped, a request sealed and M's key sealed only to a key so certified; the certificate also
//! names the key the Station signs its answers to requests with.
//!
//! The pinned roots live in [`TrustFile`], a file in the Station's own directory: a Registry writer
//! cannot reach it, so it cannot weaken it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ring::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::envelope::{hex, put, unhex};
use super::ownership::sealing_file_error;
#[cfg(unix)]
use super::ownership::stage_file;
use super::{VaultError, base64_text, from_base64};
use crate::directorates::registry::sealed::SealedCopy;

mod prompt;
mod proof;
mod revocation;
pub use prompt::{
    DeviceCertificate, DeviceChain, DeviceIdentity, PROMPT_KEY_FILE, PromptIdentity, PromptKey,
    PromptPublicKey, device_key_subject, device_proof_message, device_subject,
    prompt_answer_message, verify_device, verify_prompt_station,
};
pub use proof::{
    STATION_PROOF_HEADER, STATION_PROOF_MAX_BYTES, StationCredential, VerifiedStation,
};
use revocation::Revocations;
pub use revocation::{DEFAULT_REVOCATION_REFRESH, REVOKED_FILE, Revocation, publish_revocation};

/// The file beside a Station's sealing key that holds its trust.
pub const TRUST_FILE: &str = "sealing.trust";
/// The file beside a Station's sealing key that holds the key it signs its answers with.
pub const SIGNING_KEY_FILE: &str = "sealing.sign";
/// The file beside a Station's sealing key where an operator may leave its [`StationCertificate`].
pub const CERTIFICATE_FILE: &str = "sealing.cert";
/// The file beside a Station's sealing key holding the certificate the last rotation replaced,
/// kept until its serial is revoked.
pub const PREVIOUS_CERTIFICATE_FILE: &str = "sealing.cert.prev";
/// The file beside a Station's sealing key that keeps M's epoch when M's key comes from a file.
pub const EPOCH_FILE: &str = "sealing.epoch";

const CERTIFICATE_TAG: &[u8] = b"ai6-certificate-v1";
const RECORD_TAG: &[u8] = b"ai6-scope-key-record-v1";
const REQUEST_TAG: &[u8] = b"ai6-secret-request-v1";
const ANSWER_TAG: &[u8] = b"ai6-secret-answer-v1";
const EPOCH_TAG: &[u8] = b"ai6-m-epoch-v1";
/// The copy label that carries a signature, and the one that carries the signer's certificate.
pub(super) const SIGNATURE: &str = "s:sig";
pub(super) const CERTIFICATE: &str = "s:cert";
/// The copy label of a request that names the Registry state it was asked against.
pub(super) const BASIS: &str = "s:basis";
/// How long a request is valid when its asker names no other, in seconds.
pub const DEFAULT_REQUEST_LIFETIME: f64 = 300.0;
/// The longest a request may be valid by default for a Station to act on it, in seconds.
pub const DEFAULT_REQUEST_LIFETIME_MAX: f64 = 600.0;
/// How far apart two clocks may be by default before a time a request or a certificate names is
/// refused, in seconds.
pub const DEFAULT_CLOCK_SKEW: f64 = 120.0;
/// The longest a device certificate may be valid by default for a host to take it, in seconds, on top
/// of the clock skew: what the gateway signs by default.
pub const DEFAULT_DEVICE_LIFETIME_MAX: f64 = 28_800.0;

/// A public Ed25519 key, written `ed25519:` and 64 hexadecimal digits.
#[derive(Clone, PartialEq, Eq)]
pub struct PublicKey([u8; 32]);

impl PublicKey {
    /// The key `text` spells, or `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let bytes = unhex(text.strip_prefix("ed25519:")?)?;
        Some(Self(bytes.try_into().ok()?))
    }

    /// The key as text.
    pub fn to_text(&self) -> String {
        format!("ed25519:{}", hex(&self.0))
    }

    fn verify(&self, message: &[u8], signature: &[u8]) -> bool {
        UnparsedPublicKey::new(&ED25519, &self.0)
            .verify(message, signature)
            .is_ok()
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PublicKey").field(&self.to_text()).finish()
    }
}

/// A private Ed25519 key. `Debug` shows only the public half.
pub struct SigningKey {
    pair: Ed25519KeyPair,
    pkcs8: Zeroizing<Vec<u8>>,
}

impl SigningKey {
    /// A new key.
    pub fn generate() -> Self {
        let document = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
            .expect("the operating system's random generator failed");
        Self::from_pkcs8(document.as_ref()).expect("a key ring made is one ring reads")
    }

    /// The key in PKCS#8 `der`.
    pub fn from_pkcs8(der: &[u8]) -> Option<Self> {
        Some(Self {
            pair: Ed25519KeyPair::from_pkcs8(der).ok()?,
            pkcs8: Zeroizing::new(der.to_vec()),
        })
    }

    /// The key `text` spells: its PKCS#8 in base64.
    pub fn from_text(text: &str) -> Option<Self> {
        let der = Zeroizing::new(from_base64(text.trim())?);
        Self::from_pkcs8(&der)
    }

    /// The key as text, for a file or a secret provider.
    pub fn to_text(&self) -> Zeroizing<String> {
        Zeroizing::new(base64_text(&self.pkcs8))
    }

    /// The public half.
    pub fn public_key(&self) -> PublicKey {
        PublicKey(
            self.pair
                .public_key()
                .as_ref()
                .try_into()
                .expect("an Ed25519 public key is 32 bytes"),
        )
    }

    fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.pair.sign(message).as_ref().to_vec()
    }

    /// A second handle on the same key.
    pub(super) fn duplicate(&self) -> Self {
        Self::from_pkcs8(&self.pkcs8).expect("a key ring read once it reads again")
    }

    /// Opens the existing signing key in this file. On Unix, the key file must be named
    /// directly.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or holds no key. The message names the path.
    pub fn open_existing(path: &Path) -> io::Result<Self> {
        let text =
            super::read_key_file(path).map_err(|error| sealing_file_error(path, "read", error))?;
        super::tighten_existing(path)?;
        let text = Zeroizing::new(text);
        Self::from_text(&text).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} holds no signing key", path.display()),
            )
        })
    }

    /// The key in this file, creating it readable only by this user on first use. On Unix, the
    /// key file must be named directly.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or made, or holds no key. The message names the path.
    pub fn open_or_create(path: &Path) -> io::Result<Self> {
        match Self::open_existing(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let key = Self::generate();
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| sealing_file_error(parent, "create", error))?;
                }
                match super::write_new_private(path, key.to_text().as_bytes()) {
                    Ok(()) => Ok(key),
                    // Another process made it first: its key is the one.
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        Self::open_or_create(path)
                    }
                    Err(error) => Err(sealing_file_error(path, "write", error)),
                }
            }
            result => result,
        }
    }
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SigningKey")
            .field(&self.public_key())
            .finish()
    }
}

/// What a certified key is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Purpose {
    /// Signs scope-key records: M's key.
    ScopeKeyRecords,
    /// Signs secret requests: M's key, and the gateway's.
    SecretRequests,
    /// Certifies Stations' sealing keys: M's key. A root certifies them without it.
    StationSealing,
    /// A Station's own key, which signs its answers to secret requests; its certificate names the
    /// Station's sealing key.
    SecretAnswers,
    /// Marks a Station's certificate as Headquarters-eligible: M's key may be sealed to it.
    Headquarters,
    /// A Station's certificate that names a prompt key ([`Certificate::prompt`]): the key it binds
    /// its secret prompts with.
    SecretPrompts,
    /// Certifies the device keys of the people who answer secret prompts: the gateway's key. Only
    /// a root certifies it.
    SecretFrontends,
}

impl Purpose {
    /// The purpose as `ai6 secret-trust` spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ScopeKeyRecords => "scope-key-records",
            Self::SecretRequests => "secret-requests",
            Self::StationSealing => "station-sealing",
            Self::SecretAnswers => "secret-answers",
            Self::Headquarters => "headquarters",
            Self::SecretPrompts => "secret-prompts",
            Self::SecretFrontends => "secret-frontends",
        }
    }

    /// The purpose `text` spells, or `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let text: serde::de::value::StrDeserializer<'_, serde::de::value::Error> =
            serde::de::IntoDeserializer::into_deserializer(text);
        Self::deserialize(text).ok()
    }
}

/// The subject a Station's certificate names.
pub fn station_subject(station: &str) -> String {
    format!("station:{station}")
}

/// A root's statement that `key` may sign for `purposes` between two times.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Certificate {
    /// Whose key it is, in words (`m`, `gateway`, `station:<id>`).
    pub subject: String,
    /// The certified key.
    pub key: String,
    /// What it may sign.
    pub purposes: BTreeSet<Purpose>,
    /// A Station's sealing key (base64), for a Station's certificate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealing: Option<String>,
    /// A Station's prompt key: a P-256 SubjectPublicKeyInfo in unpadded base64url, which it binds
    /// its secret prompts with. It is signed over only when present, so a certificate without it
    /// is the one earlier releases wrote; one that has it needs [`Purpose::SecretPrompts`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// Raised each time a root certifies a subject's next key; a Station refuses a lower one than
    /// it accepted, which retires the key the new one replaced before it expires.
    pub serial: u64,
    /// The first moment it holds, Unix seconds.
    pub not_before: f64,
    /// The first moment it no longer holds, Unix seconds.
    pub not_after: f64,
    /// The root that signed it.
    pub issuer: String,
    /// The root's signature, hex.
    pub signature: String,
}

impl Certificate {
    /// `key` certified by `root` for `purposes`.
    pub fn issue(
        root: &SigningKey,
        subject: &str,
        key: &PublicKey,
        purposes: BTreeSet<Purpose>,
        serial: u64,
        (not_before, not_after): (f64, f64),
    ) -> Self {
        let mut certificate = Self {
            subject: subject.to_owned(),
            key: key.to_text(),
            purposes,
            sealing: None,
            prompt: None,
            serial,
            not_before,
            not_after,
            issuer: root.public_key().to_text(),
            signature: String::new(),
        };
        certificate.signature = hex(&root.sign(&certificate.message()));
        certificate
    }

    /// Station `station`'s certificate, signed by `issuer` (a root, or M's key certified for
    /// [`Purpose::StationSealing`]): `sealing` is its sealing key (base64) and `key` the key it
    /// signs its answers with. `headquarters` makes it eligible to hold M's key.
    pub fn issue_station(
        issuer: &SigningKey,
        station: &str,
        sealing: &str,
        key: &PublicKey,
        headquarters: bool,
        serial: u64,
        window: (f64, f64),
    ) -> Self {
        Self::issued_station(
            issuer,
            (station, sealing, key, None),
            headquarters,
            serial,
            window,
        )
    }

    /// As [`issue_station`](Self::issue_station), also certifying `prompt` as the key the Station
    /// binds its secret prompts with: the certificate then carries [`Purpose::SecretPrompts`].
    /// Stations built before it refuse such a certificate, so upgrade every Station first.
    #[allow(clippy::too_many_arguments)]
    pub fn issue_prompt_station(
        issuer: &SigningKey,
        station: &str,
        sealing: &str,
        key: &PublicKey,
        prompt: &PromptPublicKey,
        headquarters: bool,
        serial: u64,
        window: (f64, f64),
    ) -> Self {
        Self::issued_station(
            issuer,
            (station, sealing, key, Some(prompt)),
            headquarters,
            serial,
            window,
        )
    }

    fn issued_station(
        issuer: &SigningKey,
        (station, sealing, key, prompt): (&str, &str, &PublicKey, Option<&PromptPublicKey>),
        headquarters: bool,
        serial: u64,
        (not_before, not_after): (f64, f64),
    ) -> Self {
        let mut purposes = BTreeSet::from([Purpose::SecretAnswers]);
        if headquarters {
            purposes.insert(Purpose::Headquarters);
        }
        if prompt.is_some() {
            purposes.insert(Purpose::SecretPrompts);
        }
        let mut certificate = Self {
            subject: station_subject(station),
            key: key.to_text(),
            purposes,
            sealing: Some(sealing.to_owned()),
            prompt: prompt.map(PromptPublicKey::to_base64url),
            serial,
            not_before,
            not_after,
            issuer: issuer.public_key().to_text(),
            signature: String::new(),
        };
        certificate.signature = hex(&issuer.sign(&certificate.message()));
        certificate
    }

    /// What a host remembers beside this certificate's serial: its key, and its prompt key when it
    /// names one, so a certificate of the same serial that names another prompt key is refused.
    pub(super) fn floor_id(&self) -> String {
        match &self.prompt {
            Some(prompt) => format!("{}|{prompt}", self.key),
            None => self.key.clone(),
        }
    }

    fn message(&self) -> Vec<u8> {
        let mut out = CERTIFICATE_TAG.to_vec();
        put(&mut out, self.subject.as_bytes());
        put(&mut out, self.key.as_bytes());
        out.extend_from_slice(&(self.purposes.len() as u64).to_be_bytes());
        for purpose in &self.purposes {
            put(&mut out, purpose.as_str().as_bytes());
        }
        match &self.sealing {
            Some(sealing) => {
                out.push(1);
                put(&mut out, sealing.as_bytes());
            }
            None => out.push(0),
        }
        out.extend_from_slice(&self.serial.to_be_bytes());
        out.extend_from_slice(&self.not_before.to_bits().to_be_bytes());
        out.extend_from_slice(&self.not_after.to_bits().to_be_bytes());
        put(&mut out, self.issuer.as_bytes());
        // Appended only when present, so a certificate without a prompt key is signed over the
        // bytes earlier releases signed.
        if let Some(prompt) = &self.prompt {
            out.push(1);
            put(&mut out, prompt.as_bytes());
        }
        out
    }

    /// The certificate as JSON text.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a certificate is JSON")
    }

    /// The certificate `text` holds, or `None`.
    pub fn from_json(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }
}

/// A Station's certificate, and the certificate of the key that issued it when that is not a root.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationCertificate {
    /// The Station's own certificate.
    pub certificate: Certificate,
    /// M's certificate, when M issued it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer: Option<Certificate>,
}

impl StationCertificate {
    /// The certificate as JSON text.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a certificate is JSON")
    }

    /// The certificate `text` holds, or `None`.
    pub fn from_json(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }

    /// The Station it names, or `None` for a certificate that names none.
    pub fn station(&self) -> Option<&str> {
        self.certificate.subject.strip_prefix("station:")
    }
}

/// What a verified Station certificate vouches for.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct CertifiedStation {
    /// Its sealing key, base64.
    pub sealing: String,
    /// The key it signs its answers with.
    pub answers: PublicKey,
    /// The key it binds its secret prompts with, when its certificate names one.
    pub prompt: Option<PromptPublicKey>,
    /// M's certificate when M issued it, which this check verified: the only issuer whose
    /// serial a host may remember. A certificate a root signed has none.
    pub issuer: Option<Certificate>,
}

/// The roots a Station trusts, and how far it accepts what no root vouches for.
#[derive(Debug, Clone, PartialEq)]
pub struct Trust {
    roots: Vec<PublicKey>,
    unsigned: bool,
    uncertified_stations: bool,
    skew: f64,
    request_lifetime_max: f64,
    device_lifetime_max: f64,
    ignore_revocations: bool,
    revocation_refresh: f64,
    revoked: Revocations,
}

impl Default for Trust {
    fn default() -> Self {
        Self::strict(Vec::new())
    }
}

impl Trust {
    /// Whether this Trust can verify a certificate at all: it pins a root, or takes unsigned
    /// records. One that cannot refuses everything, which is a configuration to say so about, not
    /// a reason to end what someone holds.
    pub fn can_verify(&self) -> bool {
        !self.roots.is_empty() || self.unsigned
    }

    /// Trusts what a certificate from one of `roots` vouches for, and nothing else. With no root
    /// it refuses every signed record.
    pub fn strict(roots: Vec<PublicKey>) -> Self {
        Self {
            roots,
            unsigned: false,
            uncertified_stations: false,
            skew: DEFAULT_CLOCK_SKEW,
            request_lifetime_max: DEFAULT_REQUEST_LIFETIME_MAX,
            device_lifetime_max: DEFAULT_DEVICE_LIFETIME_MAX,
            ignore_revocations: false,
            revocation_refresh: DEFAULT_REVOCATION_REFRESH,
            revoked: Revocations::default(),
        }
    }

    /// Accepts records and requests unsigned, signs none, and takes a Station's published sealing
    /// key with no certificate. The weakening the operator chooses.
    pub fn unsigned() -> Self {
        Self {
            unsigned: true,
            uncertified_stations: true,
            ..Self::strict(Vec::new())
        }
    }

    /// Whether this Station accepts what is unsigned.
    pub fn accepts_unsigned(&self) -> bool {
        self.unsigned
    }

    /// Whether this Station takes a sealing key no certificate vouches for.
    pub fn accepts_uncertified_stations(&self) -> bool {
        self.unsigned || self.uncertified_stations
    }

    /// The clock skew allowed, in seconds.
    pub fn clock_skew(&self) -> f64 {
        self.skew
    }

    /// The longest a request may be valid for this Station to act on it, in seconds.
    pub fn request_lifetime_max(&self) -> f64 {
        self.request_lifetime_max
    }

    /// The longest a device certificate may be valid for this host to take it, in seconds, not
    /// counting the clock skew allowed on top.
    pub fn device_lifetime_max(&self) -> f64 {
        self.device_lifetime_max
    }

    /// What a Station reports when it trusts less than it should.
    pub fn weakenings(&self) -> Vec<String> {
        let mut weakenings = Vec::new();
        if self.unsigned {
            weakenings.push(
                "scope-key records and secret requests are accepted unsigned: a Station that can \
                 write the Registry can forge or roll one back"
                    .to_owned(),
            );
        } else if self.roots.is_empty() {
            weakenings.push(
                "this Station pins no root, so it refuses every scope-key record and secret \
                 request: add one to sealing.trust"
                    .to_owned(),
            );
        }
        if self.ignore_revocations && !self.unsigned {
            weakenings.push(
                concat!(
                    "revoked certificates are not refused: a key a root revoked still signs ",
                    "and is still sealed to until its certificate expires"
                )
                .to_owned(),
            );
        }
        if self.device_lifetime_max > DEFAULT_DEVICE_LIFETIME_MAX {
            weakenings.push(format!(
                "device certificates are taken up to {} seconds long, longer than the default {}: a \
                 stolen device answers prompts for that long",
                self.device_lifetime_max, DEFAULT_DEVICE_LIFETIME_MAX
            ));
        }
        if self.accepts_uncertified_stations() {
            weakenings.push(
                "a Station's published sealing key is taken with no certificate: a Station that \
                 can write the Registry can publish its own key under another's name and be \
                 wrapped a scope key, sealed a harness login or sealed a secret request"
                    .to_owned(),
            );
        }
        weakenings
    }

    /// Whether `certificate` holds at `now`, with the skew allowed.
    fn current(&self, certificate: &Certificate, now: f64) -> Result<(), String> {
        if now + self.skew < certificate.not_before {
            return Err("its certificate is not valid yet".to_owned());
        }
        if now - self.skew >= certificate.not_after {
            return Err("its certificate has expired".to_owned());
        }
        Ok(())
    }

    /// The key `certificate` certifies for `purpose` at `now`, or why it does not. Only a pinned
    /// root issues such a certificate.
    pub(super) fn certified(
        &self,
        certificate: &Certificate,
        purpose: Purpose,
        now: f64,
    ) -> Result<PublicKey, String> {
        self.certified_with(certificate, purpose, now, true, true)
    }

    fn certified_with(
        &self,
        certificate: &Certificate,
        purpose: Purpose,
        now: f64,
        check_current: bool,
        check_revoked: bool,
    ) -> Result<PublicKey, String> {
        let signature =
            unhex(&certificate.signature).ok_or("the certificate's signature is not hex")?;
        let message = certificate.message();
        let vouched = self
            .roots
            .iter()
            .any(|root| root.to_text() == certificate.issuer && root.verify(&message, &signature));
        if !vouched {
            return Err("its certificate is not signed by a root this Station pins".to_owned());
        }
        if check_revoked && self.is_revoked(&certificate.subject, certificate.serial) {
            return Err("its certificate is revoked".to_owned());
        }
        if !certificate.purposes.contains(&purpose) {
            return Err(format!(
                "its certificate does not allow {}",
                purpose.as_str()
            ));
        }
        if check_current {
            self.current(certificate, now)?;
        }
        PublicKey::parse(&certificate.key).ok_or_else(|| "its certified key is no key".to_owned())
    }

    /// What `held` vouches for as Station `station`'s, at `now`: signed by a pinned root, or by a
    /// key a root certified for [`Purpose::StationSealing`]; `headquarters` asks for a Station M's
    /// key may be sealed to.
    pub(super) fn certified_station(
        &self,
        station: &str,
        held: &StationCertificate,
        headquarters: bool,
        now: f64,
    ) -> Result<CertifiedStation, String> {
        self.certified_station_with(station, held, headquarters, now, true, true)
    }

    pub(super) fn certified_station_with(
        &self,
        station: &str,
        held: &StationCertificate,
        headquarters: bool,
        now: f64,
        check_current: bool,
        check_revoked: bool,
    ) -> Result<CertifiedStation, String> {
        let certificate = &held.certificate;
        if certificate.subject != station_subject(station) {
            return Err(format!("its certificate is {:?}'s", certificate.subject));
        }
        let signature =
            unhex(&certificate.signature).ok_or("the certificate's signature is not hex")?;
        let message = certificate.message();
        let by_root = self
            .roots
            .iter()
            .find(|root| root.to_text() == certificate.issuer);
        let verified_issuer = match (by_root, &held.issuer) {
            (Some(root), None) => {
                if !root.verify(&message, &signature) {
                    return Err("its certificate's signature does not hold".to_owned());
                }
                None
            }
            // A root vouches for itself: an issuer certificate beside its signature is nobody's
            // statement, and a host must not remember a serial from it.
            (Some(_), Some(_)) => {
                return Err("its certificate is signed by a root and carries an issuer".to_owned());
            }
            (None, Some(issuer)) => {
                let key = self
                    .certified_with(
                        issuer,
                        Purpose::StationSealing,
                        now,
                        check_current,
                        check_revoked,
                    )
                    .map_err(|why| format!("its issuer is refused: {why}"))?;
                if key.to_text() != certificate.issuer || !key.verify(&message, &signature) {
                    return Err("its certificate is not signed by the issuer it names".to_owned());
                }
                // M certifies Stations and nothing more: a Station cannot be made a signer.
                let allowed = [
                    Purpose::SecretAnswers,
                    Purpose::Headquarters,
                    Purpose::SecretPrompts,
                ];
                if !certificate
                    .purposes
                    .iter()
                    .all(|purpose| allowed.contains(purpose))
                {
                    return Err("its certificate claims more than M may certify".to_owned());
                }
                Some(issuer.clone())
            }
            (None, None) => {
                return Err("its certificate is not signed by a root this Station pins".to_owned());
            }
        };
        if check_revoked && self.is_revoked(&certificate.subject, certificate.serial) {
            return Err("its certificate is revoked".to_owned());
        }
        if !certificate.purposes.contains(&Purpose::SecretAnswers) {
            return Err("its certificate is no Station's".to_owned());
        }
        if headquarters && !certificate.purposes.contains(&Purpose::Headquarters) {
            return Err("its certificate does not make it Headquarters-eligible".to_owned());
        }
        if check_current {
            self.current(certificate, now)?;
        }
        let sealing = certificate
            .sealing
            .clone()
            .filter(|text| super::SealingPublicKey::parse(text).is_some())
            .ok_or("its certificate names no sealing key")?;
        let answers = PublicKey::parse(&certificate.key).ok_or("its certified key is no key")?;
        // A prompt key is certified together with its purpose or not at all.
        let prompt = match (
            &certificate.prompt,
            certificate.purposes.contains(&Purpose::SecretPrompts),
        ) {
            (None, false) => None,
            (Some(text), true) => Some(
                PromptPublicKey::from_base64url(text)
                    .ok_or("its certificate's prompt key is no P-256 key")?,
            ),
            (Some(_), false) => {
                return Err("its certificate names a prompt key without secret-prompts".to_owned());
            }
            (None, true) => {
                return Err(
                    "its certificate allows secret-prompts and names no prompt key".to_owned(),
                );
            }
        };
        Ok(CertifiedStation {
            sealing,
            answers,
            prompt,
            issuer: verified_issuer,
        })
    }
}

/// A Station's trust as it is kept in [`TRUST_FILE`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustFile {
    /// The roots, `ed25519:` and hex.
    #[serde(default)]
    pub roots: Vec<String>,
    /// Accepts unsigned records and requests, and signs none.
    #[serde(default)]
    pub unsigned: bool,
    /// Takes a Station's published sealing key with no certificate.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub uncertified_stations: bool,
    /// How far apart two clocks may be, in seconds; [`DEFAULT_CLOCK_SKEW`] when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_skew: Option<f64>,
    /// The longest a request may be valid for this Station to act on it, in seconds;
    /// [`DEFAULT_REQUEST_LIFETIME_MAX`] when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_lifetime_max: Option<f64>,
    /// A file holding M's key (PKCS#8 base64) and, beside it as `<file>.cert`, its certificate:
    /// what a vault or HSM agent writes. Without it a Station opens M's key from the Registry,
    /// where it is sealed to the Headquarters-eligible Stations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer_file: Option<String>,
    /// Does not refuse a certificate a root revoked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_revocations: bool,
    /// How often the Registry's revocations are read again, in seconds;
    /// [`DEFAULT_REVOCATION_REFRESH`] when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revocation_refresh: Option<f64>,
    /// The longest a device certificate may be valid for this host to take it, in seconds, besides
    /// the clock skew; [`DEFAULT_DEVICE_LIFETIME_MAX`] when none. A larger value is reported as a
    /// weakening.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_lifetime_max: Option<f64>,
}

/// Writes `bytes` to `path` whole: to a file of its own beside it, matched to its directory's
/// owner when running as `root` on Unix, then renamed over it.
#[cfg(unix)]
pub(super) fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    stage_file(path, bytes, 0o666)?
        .persist(path)
        .map(|_| ())
        .map_err(|error| error.error)
}

#[cfg(not(unix))]
pub(super) fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    let temporary = PathBuf::from(name);
    let write = || -> io::Result<()> {
        use std::io::Write as _;
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()
    };
    if let Err(error) = write() {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

impl TrustFile {
    /// The file at `path`; the strict default with no root when it does not exist.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or holds no trust; the message names the path.
    pub fn open(path: &Path) -> io::Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{} holds no sealing trust", path.display()),
                )
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(sealing_file_error(path, "read", error)),
        }
    }

    /// Writes the file at `path`, replacing it.
    ///
    /// # Errors
    ///
    /// When it cannot be written.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        replace_file(path, &bytes).map_err(|error| sealing_file_error(path, "write", error))
    }

    /// The [`Trust`] it says.
    ///
    /// # Errors
    ///
    /// When a root is no key, the skew is below zero or the lifetime not above zero; the message
    /// names it.
    pub fn trust(&self) -> io::Result<Trust> {
        let invalid = |message: String| io::Error::new(io::ErrorKind::InvalidData, message);
        let skew = self.clock_skew.unwrap_or(DEFAULT_CLOCK_SKEW);
        if !(skew.is_finite() && skew >= 0.0) {
            return Err(invalid(format!(
                "clock_skew {skew} is not a number of seconds at or above zero"
            )));
        }
        let lifetime = self
            .request_lifetime_max
            .unwrap_or(DEFAULT_REQUEST_LIFETIME_MAX);
        if !(lifetime.is_finite() && lifetime > 0.0) {
            return Err(invalid(format!(
                "request_lifetime_max {lifetime} is not a number of seconds above zero"
            )));
        }
        let refresh = self
            .revocation_refresh
            .unwrap_or(DEFAULT_REVOCATION_REFRESH);
        if !(refresh.is_finite() && refresh >= 0.0) {
            return Err(invalid(format!(
                "revocation_refresh {refresh} is not a number of seconds at or above zero"
            )));
        }
        let device = self
            .device_lifetime_max
            .unwrap_or(DEFAULT_DEVICE_LIFETIME_MAX);
        if !(device.is_finite() && device > 0.0) {
            return Err(invalid(format!(
                "device_lifetime_max {device} is not a number of seconds above zero"
            )));
        }
        let trust = if self.unsigned {
            Trust::unsigned()
        } else {
            let roots = self
                .roots
                .iter()
                .map(|text| {
                    PublicKey::parse(text)
                        .ok_or_else(|| invalid(format!("root {text:?} is no ed25519 key")))
                })
                .collect::<io::Result<Vec<_>>>()?;
            let trust = Trust::strict(roots);
            if self.uncertified_stations {
                trust.into_builder().uncertified_stations().build()
            } else {
                trust
            }
        };
        let trust = trust
            .into_builder()
            .clock_skew(skew)
            .request_lifetime_max(lifetime)
            .revocation_refresh(refresh)
            .device_lifetime_max(device)
            .build();
        Ok(if self.ignore_revocations {
            trust.into_builder().revocations_ignored().build()
        } else {
            trust
        })
    }
}

/// A key with its certificate, and where the epoch it signs in comes from.
#[derive(Clone)]
pub struct Signer {
    key: Arc<SigningKey>,
    certificate: Certificate,
    term: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
}

impl fmt::Debug for Signer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signer")
            .field("subject", &self.certificate.subject)
            .field("key", &self.key.public_key())
            .finish_non_exhaustive()
    }
}

impl Signer {
    /// `key` with its `certificate`, at epoch 0 (a requester has none).
    pub fn new(key: Arc<SigningKey>, certificate: Certificate) -> Self {
        Self {
            key,
            certificate,
            term: Arc::new(|| Some(0)),
        }
    }

    /// The epoch to sign in now.
    pub(super) fn term(&self) -> Result<u64, VaultError> {
        (self.term)().ok_or(VaultError::NoTerm)
    }

    /// The certificate it signs with.
    pub fn certificate(&self) -> &Certificate {
        &self.certificate
    }

    /// The signature and certificate copies that make `copies` a signed record of `scope` at
    /// `revision` in `term`.
    pub(super) fn sign_record(
        &self,
        scope: &str,
        term: u64,
        revision: u64,
        copies: &BTreeMap<String, SealedCopy>,
    ) -> BTreeMap<String, SealedCopy> {
        let signature = self
            .key
            .sign(&record_message(scope, term, revision, copies));
        self.signature_copies(term.to_string(), &signature)
    }

    fn signature_copies(&self, note: String, signature: &[u8]) -> BTreeMap<String, SealedCopy> {
        signature_copies(note, signature, self.certificate.to_json())
    }

    /// The copies that sign a secret request `id` for `stations`, valid from `issued` to
    /// `expires`, asked against the Registry state `basis`.
    pub(super) fn sign_request(
        &self,
        id: &str,
        (issued, expires): (f64, f64),
        plain: &[u8],
        stations: &[String],
        basis: &str,
    ) -> BTreeMap<String, SealedCopy> {
        let signature = self.key.sign(&request_message(
            id,
            (issued, expires),
            plain,
            stations,
            basis,
        ));
        let mut copies = self.signature_copies(format!("{issued:?}/{expires:?}"), &signature);
        copies.insert(
            BASIS.to_owned(),
            SealedCopy {
                key: basis.to_owned(),
                sealed: String::new(),
            },
        );
        copies
    }

    /// M's epoch `epoch`, signed, as text to keep.
    pub(super) fn epoch_statement(&self, epoch: u64) -> String {
        let signature = self.key.sign(&epoch_message(epoch));
        let statement = EpochStatement {
            epoch,
            signature: hex(&signature),
        };
        serde_json::to_string(&statement).unwrap_or_default()
    }

    /// The epoch `text` states, when this signer's key signed it.
    pub(super) fn read_epoch(&self, text: &str) -> Option<u64> {
        let statement: EpochStatement = serde_json::from_str(text).ok()?;
        let signature = unhex(&statement.signature)?;
        self.key
            .public_key()
            .verify(&epoch_message(statement.epoch), &signature)
            .then_some(statement.epoch)
    }
}

/// An epoch and M's signature of it, as the epoch file keeps them.
#[derive(Serialize, Deserialize)]
struct EpochStatement {
    epoch: u64,
    signature: String,
}

fn signature_copies(
    note: String,
    signature: &[u8],
    certificate: String,
) -> BTreeMap<String, SealedCopy> {
    BTreeMap::from([
        (
            SIGNATURE.to_owned(),
            SealedCopy {
                key: note,
                sealed: base64_text(signature),
            },
        ),
        (
            CERTIFICATE.to_owned(),
            SealedCopy {
                key: String::new(),
                sealed: base64_text(certificate.as_bytes()),
            },
        ),
    ])
}

/// What a record or request is signed over: every copy but the signature's own, in label order.
fn copies_message(out: &mut Vec<u8>, copies: &BTreeMap<String, SealedCopy>) {
    let signed: Vec<_> = copies
        .iter()
        .filter(|(label, _)| !label.starts_with("s:"))
        .collect();
    out.extend_from_slice(&(signed.len() as u64).to_be_bytes());
    for (label, copy) in signed {
        put(out, label.as_bytes());
        put(out, copy.key.as_bytes());
        put(out, copy.sealed.as_bytes());
    }
}

fn record_message(
    scope: &str,
    term: u64,
    revision: u64,
    copies: &BTreeMap<String, SealedCopy>,
) -> Vec<u8> {
    let mut out = RECORD_TAG.to_vec();
    put(&mut out, scope.as_bytes());
    out.extend_from_slice(&term.to_be_bytes());
    out.extend_from_slice(&revision.to_be_bytes());
    copies_message(&mut out, copies);
    out
}

fn request_message(
    id: &str,
    (issued, expires): (f64, f64),
    plain: &[u8],
    stations: &[String],
    basis: &str,
) -> Vec<u8> {
    let mut out = REQUEST_TAG.to_vec();
    put(&mut out, id.as_bytes());
    out.extend_from_slice(&issued.to_bits().to_be_bytes());
    out.extend_from_slice(&expires.to_bits().to_be_bytes());
    out.extend_from_slice(&Sha256::digest(plain));
    let mut stations = stations.to_vec();
    stations.sort();
    out.extend_from_slice(&(stations.len() as u64).to_be_bytes());
    for station in &stations {
        put(&mut out, station.as_bytes());
    }
    put(&mut out, basis.as_bytes());
    out
}

fn answer_message(id: &str, label: &str, body: &[u8]) -> Vec<u8> {
    let mut out = ANSWER_TAG.to_vec();
    put(&mut out, id.as_bytes());
    put(&mut out, label.as_bytes());
    put(&mut out, body);
    out
}

fn epoch_message(epoch: u64) -> Vec<u8> {
    let mut out = EPOCH_TAG.to_vec();
    out.extend_from_slice(&epoch.to_be_bytes());
    out
}

/// The copies that sign a Station's answer `label` (`ok` or `error`) with `body` to request `id`.
pub(super) fn sign_answer(
    key: &SigningKey,
    certificate: &StationCertificate,
    id: &str,
    label: &str,
    body: &[u8],
) -> BTreeMap<String, SealedCopy> {
    let signature = key.sign(&answer_message(id, label, body));
    signature_copies(String::new(), &signature, certificate.to_json())
}

/// What a verified signature says of its signer.
pub(super) struct Verified {
    /// The epoch the record was signed in.
    pub term: u64,
    /// The signer's certificate.
    pub certificate: Certificate,
    /// When a request stops being valid, Unix seconds.
    pub expires: f64,
    /// The Registry state a request was asked against.
    pub basis: Option<String>,
}

/// The parts a signature carries, or `None` when there is none.
fn signature_parts<T: serde::de::DeserializeOwned>(
    copies: &BTreeMap<String, SealedCopy>,
) -> Option<(&str, Vec<u8>, T)> {
    let signature = copies.get(SIGNATURE)?;
    let certificate = copies.get(CERTIFICATE)?;
    let certificate = serde_json::from_slice(&from_base64(&certificate.sealed)?).ok()?;
    Some((&signature.key, from_base64(&signature.sealed)?, certificate))
}

impl Trust {
    /// Checks that `copies` are `scope`'s key record at `revision`, signed by M.
    pub(super) fn verify_record(
        &self,
        label: &str,
        scope: &str,
        revision: u64,
        copies: &BTreeMap<String, SealedCopy>,
        now: f64,
    ) -> Result<Verified, VaultError> {
        let untrusted = |why: &str| VaultError::Untrusted(label.to_owned(), why.to_owned());
        let (term, signature, certificate) = signature_parts::<Certificate>(copies)
            .ok_or_else(|| VaultError::Unsigned(label.to_owned()))?;
        let key = self
            .certified(&certificate, Purpose::ScopeKeyRecords, now)
            .map_err(|why| untrusted(&why))?;
        let term: u64 = term
            .parse()
            .map_err(|_| untrusted("its signature names no epoch"))?;
        if !key.verify(&record_message(scope, term, revision, copies), &signature) {
            return Err(untrusted(
                "its signature does not cover this scope, revision and content",
            ));
        }
        Ok(Verified {
            term,
            certificate,
            expires: f64::INFINITY,
            basis: None,
        })
    }

    /// Checks that a request `id` for `stations`, whose opened content is `plain`, is signed by a
    /// key certified for requests and valid at `now`, give or take the clock skew allowed.
    ///
    /// # Errors
    ///
    /// [`VaultError::NotYetValid`] for one dated ahead of this Station's clock by more than the
    /// skew, which may hold later; [`VaultError::Unsigned`] and [`VaultError::Untrusted`].
    pub(super) fn verify_request(
        &self,
        label: &str,
        id: &str,
        copies: &BTreeMap<String, SealedCopy>,
        plain: &[u8],
        now: f64,
    ) -> Result<Verified, VaultError> {
        let untrusted = |why: &str| VaultError::Untrusted(label.to_owned(), why.to_owned());
        let (window, signature, certificate) = signature_parts::<Certificate>(copies)
            .ok_or_else(|| VaultError::Unsigned(label.to_owned()))?;
        let key = self
            .certified(&certificate, Purpose::SecretRequests, now)
            .map_err(|why| untrusted(&why))?;
        let (issued, expires): (f64, f64) = window
            .split_once('/')
            .and_then(|(issued, expires)| Some((issued.parse().ok()?, expires.parse().ok()?)))
            .ok_or_else(|| untrusted("its signature names no lifetime"))?;
        let basis = copies.get(BASIS).map(|copy| copy.key.clone());
        let stations: Vec<String> = copies
            .keys()
            .filter(|label| !label.starts_with("s:"))
            .cloned()
            .collect();
        if !key.verify(
            &request_message(
                id,
                (issued, expires),
                plain,
                &stations,
                basis.as_deref().unwrap_or_default(),
            ),
            &signature,
        ) {
            return Err(untrusted(
                "its signature does not cover this request and the Stations asked",
            ));
        }
        let lifetime = expires - issued;
        if !(lifetime > 0.0 && lifetime <= self.request_lifetime_max) {
            return Err(untrusted(&format!(
                "it asks to stay valid {lifetime:.0} seconds, and this Station allows at most \
                 {:.0}",
                self.request_lifetime_max
            )));
        }
        if now + self.skew < issued {
            return Err(VaultError::NotYetValid(label.to_owned()));
        }
        if now - self.skew >= expires {
            return Err(untrusted("it has expired"));
        }
        Ok(Verified {
            term: 0,
            certificate,
            expires: expires + self.skew,
            basis,
        })
    }

    /// The Station that signed answer `label` with `body` to request `id`, when a Station
    /// certificate under a pinned root vouches for its key; else why not.
    pub(super) fn verify_answer(
        &self,
        id: &str,
        copies: &BTreeMap<String, SealedCopy>,
        label: &str,
        body: &[u8],
        now: f64,
    ) -> Result<String, String> {
        let (_, signature, held) =
            signature_parts::<StationCertificate>(copies).ok_or("no Station signed the answer")?;
        let station = held
            .station()
            .ok_or("the answer's certificate is no Station's")?
            .to_owned();
        let certified = self
            .certified_station(&station, &held, false, now)
            .map_err(|why| format!("the answer's signer {station} is refused: {why}"))?;
        if !certified
            .answers
            .verify(&answer_message(id, label, body), &signature)
        {
            return Err(format!(
                "{station}'s signature does not cover this answer to this request"
            ));
        }
        Ok(station)
    }
}
/// Builds a [`Trust`]: set what differs from the defaults, then [`build`](Self::build).
#[derive(Debug, Clone)]
#[must_use]
pub struct TrustBuilder(Trust);

impl Trust {
    /// A builder over [`Trust::strict`] of `roots`.
    pub fn builder(roots: Vec<PublicKey>) -> TrustBuilder {
        TrustBuilder(Self::strict(roots))
    }

    /// A builder over this value, to change what it holds.
    pub fn into_builder(self) -> TrustBuilder {
        TrustBuilder(self)
    }
}

impl TrustBuilder {
    /// The finished [`Trust`].
    #[must_use]
    pub fn build(self) -> Trust {
        self.0
    }

    /// Also takes a Station's published sealing key when no certificate vouches for it (a pin, when
    /// one is named, is still checked): the weakening a fleet without Station certificates needs.
    pub fn uncertified_stations(mut self) -> Self {
        self.0.uncertified_stations = true;
        self
    }

    /// Allows two clocks `seconds` apart when a request's or a certificate's times are checked.
    pub fn clock_skew(mut self, seconds: f64) -> Self {
        self.0.skew = seconds;
        self
    }

    /// Refuses a request that asks to stay valid longer than `seconds`.
    pub fn request_lifetime_max(mut self, seconds: f64) -> Self {
        self.0.request_lifetime_max = seconds;
        self
    }

    /// Does not refuse a certificate a root revoked: the weakening an operator chooses when no
    /// root revokes anything, or a Registry's revocations cannot be trusted to arrive.
    pub fn revocations_ignored(mut self) -> Self {
        self.0.ignore_revocations = true;
        self
    }

    /// Reads the Registry's revocations again only when `seconds` have passed since it last did;
    /// 0 reads them each time.
    pub fn revocation_refresh(mut self, seconds: f64) -> Self {
        self.0.revocation_refresh = seconds;
        self
    }

    /// Refuses a device certificate valid for longer than `seconds` (and the clock skew).
    pub fn device_lifetime_max(mut self, seconds: f64) -> Self {
        self.0.device_lifetime_max = seconds;
        self
    }
}

const M_KEY: &str = "secret-m-key";
const M_CERTIFICATE: &str = "secret-m-certificate";
const M_EPOCH: &str = "secret-m-epoch";
/// How many times taking up M's key retries an epoch another Station raised meanwhile.
const EPOCH_ATTEMPTS: usize = 8;

impl Signer {
    /// The key in `path` (PKCS#8, base64) with its certificate in `<path>.cert`: what a vault or
    /// HSM agent writes for a Station that holds M's key outside the Registry.
    ///
    /// # Errors
    ///
    /// When either file cannot be read or holds no key or certificate; the message names the file.
    pub fn from_file(path: &Path) -> io::Result<Self> {
        let bad = |what: &Path| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} holds no signing key or certificate", what.display()),
            )
        };
        let text = Zeroizing::new(std::fs::read_to_string(path)?);
        let key = SigningKey::from_text(&text).ok_or_else(|| bad(path))?;
        let mut certificate_path = path.as_os_str().to_owned();
        certificate_path.push(".cert");
        let certificate_path = PathBuf::from(certificate_path);
        let certificate = Certificate::from_json(&std::fs::read_to_string(&certificate_path)?)
            .ok_or_else(|| bad(&certificate_path))?;
        Ok(Self::new(Arc::new(key), certificate))
    }
}
/// Builds a [`Signer`]: set what differs from the defaults, then [`build`](Self::build).
#[derive(Debug, Clone)]
#[must_use]
pub struct SignerBuilder(Signer);

impl Signer {
    /// A builder over what [`Signer::new`] makes.
    pub fn builder(key: Arc<SigningKey>, certificate: Certificate) -> SignerBuilder {
        SignerBuilder(Self::new(key, certificate))
    }

    /// A builder over this value, to change what it holds.
    pub fn into_builder(self) -> SignerBuilder {
        SignerBuilder(self)
    }
}

impl SignerBuilder {
    /// The finished [`Signer`].
    #[must_use]
    pub fn build(self) -> Signer {
        self.0
    }

    /// Takes the epoch from `term` at each signing; `None` there signs nothing. A Station that
    /// takes up M's key with [`Vault::take_up_m_key`](super::Vault::take_up_m_key) gets M's own.
    pub fn term(mut self, term: impl Fn() -> Option<u64> + Send + Sync + 'static) -> Self {
        self.0.term = Arc::new(term);
        self
    }
}

/// Where M's epoch is kept beside M's key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EpochStore {
    /// In the Registry, sealed to the Stations M's key is sealed to: the fallback.
    Registry,
    /// In a file of the Station that holds M's key from a file ([`EPOCH_FILE`]).
    File(PathBuf),
}

impl super::Vault {
    /// Seals M's key to the Headquarters-eligible Stations `eligible` in the Registry, with its
    /// certificate and M's epoch beside it. This is the fallback when no vault or HSM holds the
    /// key: every Station named can sign, so any of them leaking it is the weakening, and removing
    /// one means sealing it again to the rest under a key the root certifies next. Each Station
    /// is sealed to only on the strength of a certificate that makes it Headquarters-eligible.
    ///
    /// # Errors
    ///
    /// [`VaultError::Uncertified`] for a Station no certificate makes eligible, and those of
    /// [`seal_to`](Self::seal_to).
    pub fn seal_m_key(
        &self,
        key: &SigningKey,
        certificate: &Certificate,
        eligible: &[super::Recipient],
        now: f64,
    ) -> Result<(), VaultError> {
        use crate::directorates::registry::sealed::SealedExpect;
        if eligible.is_empty() {
            return Err(VaultError::Sealing);
        }
        let mut recipients = BTreeMap::new();
        for recipient in eligible {
            let public = self.certified_key(recipient, true, now)?;
            recipients.insert(recipient.station.clone(), public.to_text());
        }
        let expect = |name: &str| -> Result<SealedExpect, VaultError> {
            Ok(match self.registry.sealed_value(name)? {
                Some(held) => SealedExpect::Revision(held.revision),
                None => SealedExpect::Absent,
            })
        };
        let signer = Signer::new(Arc::new(key.duplicate()), certificate.clone());
        // The epoch goes on from the newest this host can read or has accepted.
        let held_epoch = self
            .open(M_EPOCH)
            .ok()
            .and_then(|opened| signer.read_epoch(&opened.value))
            .unwrap_or(0);
        let epoch = held_epoch.max(self.marks.max_term());
        self.write(M_KEY, &key.to_text(), &recipients, expect(M_KEY)?, now)?;
        self.write(
            M_EPOCH,
            &signer.epoch_statement(epoch),
            &recipients,
            expect(M_EPOCH)?,
            now,
        )?;
        let copies = BTreeMap::from([(
            "cert".to_owned(),
            SealedCopy {
                key: String::new(),
                sealed: base64_text(certificate.to_json().as_bytes()),
            },
        )]);
        self.registry.store_sealed(
            M_CERTIFICATE,
            &copies,
            &self.station,
            SealedExpect::Any,
            now,
        )?;
        Ok(())
    }

    /// M's signer, when this Station is one of those M's key is sealed to; `None` when it is not or
    /// none is sealed. It signs nothing until it is taken up with
    /// [`take_up_m_key`](Self::take_up_m_key).
    ///
    /// # Errors
    ///
    /// [`VaultError::Unreadable`] for a key or certificate that is no key or certificate, or a
    /// certificate for another key; the Registry's.
    pub fn open_m_signer(&self) -> Result<Option<Signer>, VaultError> {
        let opened = match self.open(M_KEY) {
            Ok(opened) => opened,
            Err(VaultError::NotFound | VaultError::NotNamed) => return Ok(None),
            Err(error) => return Err(error),
        };
        let key = SigningKey::from_text(&opened.value).ok_or(VaultError::Unreadable)?;
        let certificate = self
            .registry
            .sealed_value(M_CERTIFICATE)?
            .and_then(|record| record.copies.get("cert").cloned())
            .and_then(|copy| String::from_utf8(from_base64(&copy.sealed)?).ok())
            .and_then(|text| Certificate::from_json(&text))
            .filter(|certificate| certificate.key == key.public_key().to_text())
            .ok_or(VaultError::Unreadable)?;
        Ok(Some(
            Signer::builder(Arc::new(key), certificate)
                .term(|| None)
                .build(),
        ))
    }

    /// Takes up M's key with `signer`: M's epoch, kept signed in `store`, rises above every epoch
    /// kept there or accepted by this Station, and the signer returned signs in it, or in a higher
    /// one this Station accepts later; give it to [`signer`](super::VaultBuilder::signer). Only M's key
    /// signs an epoch, so a Registry writer can neither raise it nor lower it below what Stations
    /// accepted.
    ///
    /// # Errors
    ///
    /// When the epoch cannot be kept: the Registry's or the file's; [`VaultError::Conflict`]
    /// when other Stations kept raising it.
    pub fn take_up_m_key(
        &self,
        signer: Signer,
        store: &EpochStore,
        now: f64,
    ) -> Result<Signer, VaultError> {
        use crate::directorates::registry::sealed::SealedExpect;
        let epoch = match store {
            EpochStore::File(path) => {
                let held = match std::fs::read_to_string(path) {
                    Ok(text) => signer.read_epoch(&text).unwrap_or(0),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
                    Err(error) => {
                        return Err(VaultError::SealingFile {
                            path: path.clone(),
                            error,
                        });
                    }
                };
                let epoch = held.max(self.marks.max_term()) + 1;
                replace_file(path, signer.epoch_statement(epoch).as_bytes()).map_err(|error| {
                    VaultError::SealingFile {
                        path: path.clone(),
                        error,
                    }
                })?;
                epoch
            }
            EpochStore::Registry => {
                let mut raised = None;
                for _ in 0..EPOCH_ATTEMPTS {
                    let recipients = self.open(M_KEY)?.recipients;
                    let (held, expect) = match self.open(M_EPOCH) {
                        Ok(opened) => (
                            signer.read_epoch(&opened.value).unwrap_or(0),
                            SealedExpect::Revision(opened.revision),
                        ),
                        Err(VaultError::NotFound) => (0, SealedExpect::Absent),
                        Err(VaultError::NotNamed | VaultError::Unreadable) => {
                            match self.registry.sealed_value(M_EPOCH)? {
                                Some(record) => (0, SealedExpect::Revision(record.revision)),
                                None => (0, SealedExpect::Absent),
                            }
                        }
                        Err(error) => return Err(error),
                    };
                    let epoch = held.max(self.marks.max_term()) + 1;
                    match self.write(
                        M_EPOCH,
                        &signer.epoch_statement(epoch),
                        &recipients,
                        expect,
                        now,
                    ) {
                        Ok(_) => {
                            raised = Some(epoch);
                            break;
                        }
                        Err(VaultError::Conflict { .. }) => {}
                        Err(error) => return Err(error),
                    }
                }
                raised.ok_or(VaultError::Conflict { held: None })?
            }
        };
        let marks = self.marks.clone();
        Ok(signer
            .into_builder()
            .term(move || Some(epoch.max(marks.max_term())))
            .build())
    }
}

#[cfg(test)]
mod tests;
