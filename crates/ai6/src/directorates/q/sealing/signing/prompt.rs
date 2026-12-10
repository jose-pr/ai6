// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The chain that makes a secret prompt's key mean something: a P-256 prompt key a Station binds
//! its requests with, certified in the same Ed25519 chain as its sealing key.
//!
//! A person who is asked for a secret seals it to a key the Station signed for that one request.
//! That key is believed only if the Station's identity is: the root a person pinned certified it
//! ([`Certificate::prompt`](super::Certificate::prompt), purpose
//! [`Purpose::SecretPrompts`](super::Purpose::SecretPrompts)), directly or through M. A key a
//! pipe presents, or a Registry writer planted, proves nothing.

use std::io;
use std::path::Path;

use base64::Engine as _;
use ring::rand::SystemRandom;
use ring::signature::{
    ECDSA_P256_SHA256_FIXED, ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _,
    UnparsedPublicKey,
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use serde::{Deserialize, Serialize};

use super::super::Marks;
use super::{
    Certificate, Purpose, Signer, StationCertificate, Trust, VaultError, base64_text, from_base64,
    hex, put, sealing_file_error, unhex,
};

/// The file beside a Station's sealing key that holds its prompt key (a P-256 key, PKCS#8 in
/// base64).
pub const PROMPT_KEY_FILE: &str = "sealing.prompt";

/// What precedes a P-256 point in a SubjectPublicKeyInfo: the SEQUENCE headers, the `id-ecPublicKey`
/// and `prime256v1` identifiers, and the BIT STRING header, up to the 65-byte uncompressed point.
const SPKI_PREFIX: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];
const POINT_BYTES: usize = 65;
const SPKI_BYTES: usize = SPKI_PREFIX.len() + POINT_BYTES;

/// A P-256 public key as coqui-acp's `ecdsa-p256-sha256` binding names it: its
/// SubjectPublicKeyInfo, 91 bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct PromptPublicKey([u8; SPKI_BYTES]);

impl PromptPublicKey {
    /// The key whose SubjectPublicKeyInfo is `spki`, or `None` when that is not an uncompressed
    /// P-256 key.
    pub fn from_spki(spki: &[u8]) -> Option<Self> {
        let spki: [u8; SPKI_BYTES] = spki.try_into().ok()?;
        (spki[..SPKI_PREFIX.len()] == SPKI_PREFIX && spki[SPKI_PREFIX.len()] == 0x04)
            .then_some(Self(spki))
    }

    /// The key `text` spells in unpadded base64url, as a certificate carries it.
    pub fn from_base64url(text: &str) -> Option<Self> {
        let spki = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(text)
            .ok()?;
        Self::from_spki(&spki)
    }

    /// The key `text` spells as `ai6 secret-trust` writes it: `p256:` and unpadded base64url.
    pub fn parse(text: &str) -> Option<Self> {
        Self::from_base64url(text.strip_prefix("p256:")?)
    }

    /// The key in unpadded base64url.
    pub fn to_base64url(&self) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(self.0)
    }

    /// The key as `ai6 secret-trust` writes it: `p256:` and unpadded base64url.
    pub fn to_text(&self) -> String {
        format!("p256:{}", self.to_base64url())
    }

    /// The SubjectPublicKeyInfo.
    pub fn spki(&self) -> &[u8] {
        &self.0
    }

    /// The identity coqui-acp pins this key under: `sha256:` and the lowercase hexadecimal SHA-256
    /// of the SubjectPublicKeyInfo.
    pub fn identity(&self) -> String {
        format!("sha256:{}", hex(&Sha256::digest(self.0)))
    }

    /// Whether `signature` (64 bytes, `r` then `s`) is this key's over `message`.
    pub fn verify(&self, message: &[u8], signature: &[u8]) -> bool {
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &self.0[SPKI_PREFIX.len()..])
            .verify(message, signature)
            .is_ok()
    }
}

impl std::fmt::Debug for PromptPublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PromptPublicKey")
            .field(&self.to_text())
            .finish()
    }
}

/// A Station's private prompt key. `Debug` shows only the public half.
pub struct PromptKey {
    pair: EcdsaKeyPair,
    pkcs8: Zeroizing<Vec<u8>>,
    public: PromptPublicKey,
}

impl PromptKey {
    /// A new key.
    ///
    /// # Panics
    ///
    /// When the operating system's random generator fails.
    pub fn generate() -> Self {
        let document =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
                .expect("the operating system's random generator failed");
        Self::from_pkcs8(document.as_ref()).expect("a key ring made is one ring reads")
    }

    /// The key in PKCS#8 `der`.
    pub fn from_pkcs8(der: &[u8]) -> Option<Self> {
        let pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, der, &SystemRandom::new())
                .ok()?;
        let mut spki = SPKI_PREFIX.to_vec();
        spki.extend_from_slice(pair.public_key().as_ref());
        Some(Self {
            pair,
            pkcs8: Zeroizing::new(der.to_vec()),
            public: PromptPublicKey::from_spki(&spki)?,
        })
    }

    /// The key `text` spells: its PKCS#8 in base64.
    pub fn from_text(text: &str) -> Option<Self> {
        let der = Zeroizing::new(from_base64(text.trim())?);
        Self::from_pkcs8(&der)
    }

    /// The key as text, for a file.
    pub fn to_text(&self) -> Zeroizing<String> {
        Zeroizing::new(base64_text(&self.pkcs8))
    }

    /// The public half.
    pub fn public_key(&self) -> &PromptPublicKey {
        &self.public
    }

    /// `message` signed: 64 bytes, `r` then `s`, which is what coqui-acp's `Prover::signing` takes.
    ///
    /// # Errors
    ///
    /// [`VaultError::Signing`] when the operating system's random generator fails.
    pub fn sign(&self, message: &[u8]) -> Result<[u8; 64], VaultError> {
        let signature = self
            .pair
            .sign(&SystemRandom::new(), message)
            .map_err(|_| VaultError::Signing)?;
        signature
            .as_ref()
            .try_into()
            .map_err(|_| VaultError::Signing)
    }

    /// The existing key in `path`, tightened to its owner alone when it was not. On Unix, the key
    /// file must be named directly.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or holds no key; the message names the path, never the key.
    pub fn open_existing(path: &Path) -> io::Result<Self> {
        let text = super::super::read_key_file(path)
            .map_err(|error| sealing_file_error(path, "read", error))?;
        super::super::tighten_existing(path)?;
        let text = Zeroizing::new(text);
        Self::from_text(&text).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} holds no prompt key", path.display()),
            )
        })
    }

    /// The key in this file, made readable only by this user on first use. On Unix, the key file
    /// must be named directly.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or made, or holds no key; the message names the path.
    pub fn open_or_create(path: &Path) -> io::Result<Self> {
        match Self::open_existing(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let key = Self::generate();
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| sealing_file_error(parent, "create", error))?;
                }
                match super::super::write_new_private(path, key.to_text().as_bytes()) {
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

impl std::fmt::Debug for PromptKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PromptKey").field(&self.public).finish()
    }
}

/// A Station's prompt identity once its certificate chain has been checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptIdentity {
    /// The Station its certificate names.
    pub station: String,
    /// The serial of that certificate.
    pub serial: u64,
    /// The prompt key it certifies.
    pub key: PromptPublicKey,
    /// The identity coqui-acp pins that key under ([`PromptPublicKey::identity`]).
    pub id: String,
}

/// The Station `held` names, and the prompt key it certifies, when the chain holds at `now`: the
/// certificate is signed by a pinned root, or by M's key that one certified for station-sealing;
/// it is current (with `trust`'s skew), not revoked, carries [`Purpose::SecretAnswers`] and
/// [`Purpose::SecretPrompts`] and names a prompt key; and its serial is not below the newest
/// `marks` accepted of that Station's certificates. A caller with a Registry reads revocations
/// first ([`Trust::refresh_revocations`]).
///
/// `marks` advance to this certificate's serial only when every other check passed, so a
/// certificate that is refused retires nothing.
///
/// # Errors
///
/// Why the chain does not hold, in words that name no secret.
pub fn verify_prompt_station(
    trust: &Trust,
    marks: &Marks,
    held: &StationCertificate,
    now: f64,
) -> Result<PromptIdentity, String> {
    let station = held
        .station()
        .ok_or("its certificate names no Station")?
        .to_owned();
    let certified = trust.certified_station(&station, held, false, now)?;
    let key = certified
        .prompt
        .ok_or("its certificate names no prompt key")?;
    accept(marks, &held.certificate)?;
    // Only the issuer the check verified: the one a root-signed certificate carries is nobody's.
    if let Some(issuer) = &certified.issuer {
        accept(marks, issuer)?;
    }
    Ok(PromptIdentity {
        station,
        serial: held.certificate.serial,
        id: key.identity(),
        key,
    })
}

/// Remembers `certificate` as the newest of its subject, or says why it is not.
fn accept(marks: &Marks, certificate: &Certificate) -> Result<(), String> {
    marks
        .accept(
            &format!("certificate/{}", certificate.subject),
            0,
            certificate.serial,
            Some(&certificate.floor_id()),
        )
        .map_err(|_| {
            format!(
                "its certificate (serial {}) is older than one this host accepted of {}",
                certificate.serial, certificate.subject
            )
        })
}

const DEVICE_TAG: &[u8] = b"ai6-device-certificate-v1";
const PROOF_TAG: &[u8] = b"ai6-device-proof-v1";

/// The subject a person's device certificates are revoked under: `person:<id>`.
pub fn device_subject(person: &str) -> String {
    format!("person:{person}")
}

/// The subject a device key is revoked under, whatever the serial of its certificates:
/// `device:` and the key's identity (`sha256:HEX`). Revoke it with serial 0.
pub fn device_key_subject(identity: &str) -> String {
    format!("device:{identity}")
}

/// What a device signs to prove it holds its key when it asks the gateway for a certificate: after
/// the tag `ai6-device-proof-v1`, each length-prefixed, the gateway's `nonce`, the `person` it is
/// signing in as, the `ed25519:` key text of the gateway that will certify it and the device's own
/// SubjectPublicKeyInfo. A proof made for one gateway is no proof to another.
pub fn device_proof_message(
    nonce: &str,
    person: &str,
    gateway: &str,
    device: &PromptPublicKey,
) -> Vec<u8> {
    let mut out = PROOF_TAG.to_vec();
    put(&mut out, nonce.as_bytes());
    put(&mut out, person.as_bytes());
    put(&mut out, gateway.as_bytes());
    put(&mut out, device.spki());
    out
}

const ANSWER_TAG: &[u8] = b"ai6-prompt-answer-v1";

/// What a claimant's device signs to answer prompt `request_id` of Run `run_id`: after the tag
/// `ai6-prompt-answer-v1`, each length-prefixed, the Run, the request, the claim's `generation`
/// (8 bytes, big-endian) and the SHA-256 of the answer's JSON text exactly as it is sent. Nothing
/// but the digest of the answer is signed, so the signature carries nothing of it, and an answer
/// made under one claim is no answer under the next.
pub fn prompt_answer_message(
    run_id: &str,
    request_id: &str,
    generation: u64,
    answer: &str,
) -> Vec<u8> {
    let mut out = ANSWER_TAG.to_vec();
    put(&mut out, run_id.as_bytes());
    put(&mut out, request_id.as_bytes());
    put(&mut out, &generation.to_be_bytes());
    put(&mut out, &Sha256::digest(answer.as_bytes()));
    out
}

/// The gateway's statement that `device` is `person`'s, between two times.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceCertificate {
    /// The person's ID.
    pub person: String,
    /// The device's P-256 key: a SubjectPublicKeyInfo in unpadded base64url.
    pub device: String,
    /// Raised each time the gateway certifies the same device again; a host refuses a lower one
    /// than it accepted, and a root revokes one under `person:<id>` and its serial.
    pub serial: u64,
    /// The first moment it holds, Unix seconds.
    pub not_before: f64,
    /// The first moment it no longer holds, Unix seconds.
    pub not_after: f64,
    /// The gateway key that signed it, `ed25519:` and hex.
    pub issuer: String,
    /// The serial of the gateway key's certificate it was signed under: renewing that certificate
    /// does not extend what was signed under an older one.
    pub issuer_serial: u64,
    /// The gateway key's signature, hex.
    pub signature: String,
}

impl DeviceCertificate {
    pub(super) fn message(&self) -> Vec<u8> {
        let mut out = DEVICE_TAG.to_vec();
        put(&mut out, self.person.as_bytes());
        put(&mut out, self.device.as_bytes());
        out.extend_from_slice(&self.serial.to_be_bytes());
        out.extend_from_slice(&self.not_before.to_bits().to_be_bytes());
        out.extend_from_slice(&self.not_after.to_bits().to_be_bytes());
        put(&mut out, self.issuer.as_bytes());
        out.extend_from_slice(&self.issuer_serial.to_be_bytes());
        out
    }
}

/// A device certificate and the certificate of the key that signed it: a root's, for
/// [`Purpose::SecretFrontends`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceChain {
    /// The device certificate.
    pub certificate: DeviceCertificate,
    /// The gateway's certificate.
    pub issuer: Certificate,
}

impl DeviceChain {
    /// The chain as JSON text.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a device chain is JSON")
    }

    /// The chain `text` holds, or `None`.
    pub fn from_json(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }
}

/// A person's device once its certificate chain has been checked.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceIdentity {
    /// The person's ID.
    pub person: String,
    /// The serial of the device certificate.
    pub serial: u64,
    /// The device key.
    pub key: PromptPublicKey,
    /// The identity coqui-acp pins that key under ([`PromptPublicKey::identity`]).
    pub id: String,
    /// When the certificate stops holding, Unix seconds.
    pub not_after: f64,
}

impl Signer {
    /// `person`'s `device` certified between `window`, under this key's certificate.
    ///
    /// # Errors
    ///
    /// When this key's certificate does not allow [`Purpose::SecretFrontends`]; the words name the
    /// command that gives it.
    pub fn certify_device(
        &self,
        person: &str,
        device: &PromptPublicKey,
        serial: u64,
        (not_before, not_after): (f64, f64),
    ) -> Result<DeviceChain, String> {
        if !self
            .certificate
            .purposes
            .contains(&Purpose::SecretFrontends)
        {
            return Err(
                "this gateway's key is not certified to certify devices: run `ai6 secret-trust \
                 certify --purpose secret-frontends` for it"
                    .to_owned(),
            );
        }
        let mut certificate = DeviceCertificate {
            person: person.to_owned(),
            device: device.to_base64url(),
            serial,
            not_before,
            not_after,
            issuer: self.key.public_key().to_text(),
            issuer_serial: self.certificate.serial,
            signature: String::new(),
        };
        certificate.signature = hex(&self.key.sign(&certificate.message()));
        Ok(DeviceChain {
            certificate,
            issuer: self.certificate.clone(),
        })
    }
}

/// The device `chain` names, when the chain holds at `now`: the issuer's certificate is signed by a
/// pinned root for [`Purpose::SecretFrontends`], current and not revoked; the device certificate
/// is signed by that key, current (with `trust`'s skew) and not revoked under `person:<id>`;
/// and its serial is not below the newest `marks` accepted for that person's device. A caller
/// with a Registry reads revocations first ([`Trust::refresh_revocations`]).
///
/// `marks` advance only when every other check passed.
///
/// # Errors
///
/// Why the chain does not hold, in words that name no secret.
pub fn verify_device(
    trust: &Trust,
    marks: &Marks,
    chain: &DeviceChain,
    now: f64,
) -> Result<DeviceIdentity, String> {
    let held = &chain.certificate;
    let gateway = trust
        .certified(&chain.issuer, Purpose::SecretFrontends, now)
        .map_err(|why| format!("the device's issuer is refused: {why}"))?;
    if gateway.to_text() != held.issuer {
        return Err("the device certificate is not signed by the issuer it carries".to_owned());
    }
    let signature =
        unhex(&held.signature).ok_or("the device certificate's signature is not hex")?;
    if !gateway.verify(&held.message(), &signature) {
        return Err("the device certificate's signature does not hold".to_owned());
    }
    if held.person.is_empty() {
        return Err("the device certificate names no person".to_owned());
    }
    let subject = device_subject(&held.person);
    if trust.is_revoked(&subject, held.serial) {
        return Err("the device certificate is revoked".to_owned());
    }
    if !(held.not_before.is_finite()
        && held.not_after.is_finite()
        && held.not_before < held.not_after)
    {
        return Err("the device certificate's times are no time".to_owned());
    }
    if now + trust.clock_skew() < held.not_before {
        return Err("the device certificate is not valid yet".to_owned());
    }
    if now - trust.clock_skew() >= held.not_after {
        return Err("the device certificate has expired".to_owned());
    }
    // It was signed under the gateway certificate in the chain, and holds only while that does: a
    // renewed certificate of the same key extends nothing signed under an older one.
    if held.issuer_serial != chain.issuer.serial {
        return Err(
            "the device certificate was signed under another certificate of the gateway".to_owned(),
        );
    }
    if held.not_before < chain.issuer.not_before || held.not_after > chain.issuer.not_after {
        return Err(
            "the device certificate outlives the gateway certificate it was signed under"
                .to_owned(),
        );
    }
    if held.not_after - held.not_before > trust.device_lifetime_max() + trust.clock_skew() {
        return Err(format!(
            "the device certificate is valid for longer than this host takes ({} seconds)",
            trust.device_lifetime_max()
        ));
    }
    let key = PromptPublicKey::from_base64url(&held.device)
        .ok_or("the device certificate's key is no P-256 key")?;
    let id = key.identity();
    // Revoking the key stops every certificate of it, whatever the serial: a stolen device is not
    // stopped by revoking one certificate while the gateway signs another.
    if trust.is_revoked(&device_key_subject(&id), 0) {
        return Err("the device key is revoked".to_owned());
    }
    accept(marks, &chain.issuer)?;
    // A person has several devices: each one's certificates have a floor of their own.
    marks
        .accept(
            &format!("certificate/{subject}/{id}"),
            0,
            held.serial,
            Some(&held.device),
        )
        .map_err(|_| {
            format!(
                "the device certificate (serial {}) is older than one this host accepted",
                held.serial
            )
        })?;
    Ok(DeviceIdentity {
        person: held.person.clone(),
        serial: held.serial,
        key,
        id,
        not_after: held.not_after,
    })
}
