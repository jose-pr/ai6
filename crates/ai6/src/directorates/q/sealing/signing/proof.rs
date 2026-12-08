//! A Station's proof of who it is to Universal Exports: one request's method, target and time,
//! signed with the key its root-signed Station certificate names.
//!
//! This is the certificate a Station already holds for its sealing and its answers to secret
//! requests ([`StationCertificate`]), used a second way: the gateway checks it against the roots
//! it pins and the revocations it has read ([`Trust`]), so one Station's key cannot speak for
//! another, and a certificate a root revokes stops working at once. Nothing here is a second
//! credential system. A proof says nothing of the body; it is meant for a TLS connection, which
//! keeps the body whole, and the gateway keeps each nonce for a while so a proof is used once.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use ring::rand::{SecureRandom as _, SystemRandom};
use serde::{Deserialize, Serialize};

use super::{SigningKey, StationCertificate, Trust, base64_text, from_base64, hex, put, unhex};

/// The request header that carries a proof.
pub const STATION_PROOF_HEADER: &str = "ai6-station-proof";
/// The longest a proof's header value may be, in bytes, before it is parsed.
pub const STATION_PROOF_MAX_BYTES: usize = 16 * 1024;

const PROOF_TAG: &[u8] = b"ai6-station-proof-v1";
/// How long a Station keeps the certificate it signs under before it asks for it again, seconds.
const CERTIFICATE_KEPT: f64 = 30.0;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    certificate: StationCertificate,
    at: f64,
    nonce: String,
    signature: String,
}

fn message(method: &str, target: &str, at: f64, nonce: &str) -> Vec<u8> {
    let mut out = PROOF_TAG.to_vec();
    put(&mut out, method.to_ascii_uppercase().as_bytes());
    put(&mut out, target.as_bytes());
    out.extend_from_slice(&at.to_bits().to_be_bytes());
    put(&mut out, nonce.as_bytes());
    out
}

/// How a Station proves itself to a gateway: its signing key and the certificate that vouches for
/// it, found afresh when the one it holds is about to be asked for again.
pub struct StationCredential {
    key: Arc<SigningKey>,
    certificate: Box<dyn Fn(f64) -> Result<StationCertificate, String> + Send + Sync>,
    kept: Mutex<Option<(f64, StationCertificate)>>,
}

impl fmt::Debug for StationCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StationCredential")
            .field("key", &self.key.public_key())
            .finish_non_exhaustive()
    }
}

impl StationCredential {
    /// `key`, certified by whatever `certificate` finds for `now` (Unix seconds); its error is the
    /// words to report when the Station has none that holds.
    pub fn new(
        key: Arc<SigningKey>,
        certificate: impl Fn(f64) -> Result<StationCertificate, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            key,
            certificate: Box::new(certificate),
            kept: Mutex::new(None),
        }
    }

    fn certificate(&self, now: f64) -> Result<StationCertificate, String> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, held)) = kept.as_ref()
            && now >= *at
            && now - *at < CERTIFICATE_KEPT
            && now < held.certificate.not_after
            && held
                .issuer
                .as_ref()
                .is_none_or(|issuer| now < issuer.not_after)
        {
            return Ok(held.clone());
        }
        let found = (self.certificate)(now)?;
        *kept = Some((now, found.clone()));
        Ok(found)
    }

    /// The value of [`STATION_PROOF_HEADER`] for a request to `target` (path and query) by
    /// `method` made at `now`.
    ///
    /// # Errors
    ///
    /// The words to report: this Station has no certificate that holds.
    pub fn header_value(&self, method: &str, target: &str, now: f64) -> Result<String, String> {
        let certificate = self.certificate(now)?;
        let mut random = [0u8; 16];
        SystemRandom::new()
            .fill(&mut random)
            .map_err(|_| "the operating system's random generator failed".to_owned())?;
        let nonce = hex(&random);
        let signature = hex(&self.key.sign(&message(method, target, now, &nonce)));
        let proof = Proof {
            certificate,
            at: now,
            nonce,
            signature,
        };
        let json = serde_json::to_vec(&proof).map_err(|error| error.to_string())?;
        Ok(base64_text(&json))
    }
}

/// What a proof that holds says.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedStation {
    /// The Station its certificate names.
    pub station: String,
    /// The serial of that certificate.
    pub serial: u64,
    /// The proof's nonce: the gateway keeps it, so the proof is not used twice.
    pub nonce: String,
    /// When the Station says it signed, Unix seconds.
    pub at: f64,
}

impl Trust {
    /// Whether this Trust pins at least one root. With none, no Station certificate is believed.
    pub fn pins_roots(&self) -> bool {
        !self.roots.is_empty()
    }

    /// The Station that signed `value` (a [`STATION_PROOF_HEADER`] value) for a request by
    /// `method` to `target` at `now`: its certificate is signed by a pinned root (or by M's key,
    /// certified by one), is current and not revoked, and the signature and time hold.
    ///
    /// Revocations are those this Trust has read; a caller that has a Registry reads them first
    /// ([`refresh_revocations`](Self::refresh_revocations)). A Trust that takes uncertified
    /// Stations still refuses a proof with none.
    ///
    /// # Errors
    ///
    /// Why the proof does not hold, in words that name no secret.
    pub fn verify_station_proof(
        &self,
        value: &str,
        method: &str,
        target: &str,
        now: f64,
    ) -> Result<VerifiedStation, String> {
        if value.len() > STATION_PROOF_MAX_BYTES {
            return Err("the proof is too long".to_owned());
        }
        if !self.pins_roots() {
            return Err(
                "this gateway pins no root, so it believes no Station certificate".to_owned(),
            );
        }
        let proof: Proof = from_base64(value)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .ok_or("the proof is not a proof")?;
        let station = proof
            .certificate
            .station()
            .ok_or("the certificate names no Station")?
            .to_owned();
        if proof.nonce.len() > 64 {
            return Err("the proof's nonce is too long".to_owned());
        }
        if !(proof.at.is_finite() && (now - proof.at).abs() <= self.skew) {
            return Err("the proof's time is outside the clock skew".to_owned());
        }
        let certified = self.certified_station(&station, &proof.certificate, false, now)?;
        let signature = unhex(&proof.signature).ok_or("the proof's signature is not hex")?;
        if !certified
            .answers
            .verify(&message(method, target, proof.at, &proof.nonce), &signature)
        {
            return Err("the proof's signature does not hold".to_owned());
        }
        Ok(VerifiedStation {
            station,
            serial: proof.certificate.certificate.serial,
            nonce: proof.nonce,
            at: proof.at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::q::sealing::{Certificate, SealingKey};

    #[test]
    fn rotation_reloads_a_cached_proof_at_expiry() {
        let root = SigningKey::generate();
        let key = Arc::new(SigningKey::generate());
        let sealing = SealingKey::generate().public_key().to_text();
        let issued = |serial, expiry| StationCertificate {
            certificate: Certificate::issue_station(
                &root,
                "alpha",
                &sealing,
                &key.public_key(),
                false,
                serial,
                (0.0, expiry),
            ),
            issuer: None,
        };
        let first = issued(1, 100.0);
        let next = issued(2, 300.0);
        let station = StationCredential::new(key, move |now| {
            Ok(if now < 100.0 {
                first.clone()
            } else {
                next.clone()
            })
        });
        let trust = Trust::builder(vec![root.public_key()])
            .clock_skew(0.0)
            .build();
        let serial = |now| {
            let proof = station.header_value("GET", "/credential", now).unwrap();
            trust
                .verify_station_proof(&proof, "GET", "/credential", now)
                .unwrap()
                .serial
        };
        assert_eq!(serial(99.0), 1);
        assert_eq!(serial(100.0), 2);
    }
}
