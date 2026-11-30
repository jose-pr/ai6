// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Station certificates: what makes a published sealing key a Station's own.
//!
//! The Registry's published sealing keys are written by every Station, so a key under a name says
//! nothing of whose it is. A [`StationCertificate`] does: the root, or M's key certified for
//! [`Purpose::StationSealing`](super::Purpose::StationSealing), signs the Station's name, its sealing
//! key and the key it signs its answers with. It is kept in the Registry as
//! `secret-station/<id>` (`ai6 secret-trust certify-station --publish`) or left for the Station in
//! its sealing directory ([`CERTIFICATE_FILE`](super::CERTIFICATE_FILE)), which the Station then
//! publishes itself. A scope key is wrapped, a request sealed and M's key sealed only to the key a
//! certificate names.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use super::signing::{CertifiedStation, StationCredential, sign_answer};
use super::{
    Recipient, SealingPublicKey, SigningKey, StationCertificate, Trust, Vault, VaultError,
    base64_text, check_published, from_base64,
};
use crate::directorates::registry::backend::RegistryBackend;
use crate::directorates::registry::sealed::{SealedCopy, SealedExpect};

const STATION_PREFIX: &str = "secret-station/";
const COPY: &str = "cert";

/// The certificate the Registry holds for `station`, or `None`; one that is no certificate is
/// `None` too, since anyone can write it.
///
/// # Errors
///
/// The Registry's.
pub fn station_certificate(
    registry: &dyn RegistryBackend,
    station: &str,
) -> Result<Option<StationCertificate>, VaultError> {
    Ok(registry
        .sealed_value(&format!("{STATION_PREFIX}{station}"))?
        .and_then(|record| record.copies.get(COPY).cloned())
        .and_then(|copy| String::from_utf8(from_base64(&copy.sealed)?).ok())
        .and_then(|text| StationCertificate::from_json(&text)))
}

/// Keeps `certificate` in the Registry for the Station it names, replacing what is there.
///
/// # Errors
///
/// [`VaultError::Sealing`] for a certificate that names no Station; the Registry's.
pub fn publish_station_certificate(
    registry: &dyn RegistryBackend,
    certificate: &StationCertificate,
    writer: &str,
    now: f64,
) -> Result<(), VaultError> {
    let station = certificate.station().ok_or(VaultError::Sealing)?;
    let copies = BTreeMap::from([(
        COPY.to_owned(),
        SealedCopy {
            key: String::new(),
            sealed: base64_text(certificate.to_json().as_bytes()),
        },
    )]);
    registry.store_sealed(
        &format!("{STATION_PREFIX}{station}"),
        &copies,
        writer,
        SealedExpect::Any,
        now,
    )?;
    Ok(())
}

/// The sealing key `recipient` may be sealed to at `now`: the one its certificate names, also
/// checked against its pin when it has one. A `trust` that takes uncertified Stations takes the
/// published key, checked against the pin. `headquarters` asks for a Station M's key may be sealed
/// to.
///
/// # Errors
///
/// [`VaultError::Uncertified`] with why, [`VaultError::NoKey`], [`VaultError::Unverified`] for a
/// pin that does not hold; the Registry's.
pub(super) fn certified_key_of(
    registry: &dyn RegistryBackend,
    trust: &Trust,
    recipient: &Recipient,
    headquarters: bool,
    now: f64,
) -> Result<(SealingPublicKey, Option<StationCertificate>), VaultError> {
    let station = recipient.station();
    let uncertified = |why: &str| VaultError::Uncertified(station.to_owned(), why.to_owned());
    trust.refresh_revocations(registry, now)?;
    if trust.accepts_uncertified_stations() {
        return Ok((super::published_key_of(registry, recipient)?, None));
    }
    let held = station_certificate(registry, station)?
        .ok_or_else(|| uncertified("the Registry holds no certificate for it"))?;
    let CertifiedStation { sealing, .. } = trust
        .certified_station(station, &held, headquarters, now)
        .map_err(|why| uncertified(&why))?;
    if let Some(pin) = &recipient.fingerprint {
        let published = registry
            .sealing_key(station)?
            .ok_or_else(|| VaultError::NoKey(station.to_owned()))?;
        if published.public_key != sealing || check_published(&published, Some(pin)).is_err() {
            return Err(VaultError::Unverified(station.to_owned()));
        }
    }
    let public = SealingPublicKey::parse(&sealing).ok_or_else(|| uncertified("no key"))?;
    Ok((public, Some(held)))
}

/// The key a Station signs its answers with, and where an operator may leave its certificate.
pub struct StationIdentity {
    key: Arc<SigningKey>,
    local: Option<PathBuf>,
}

impl std::fmt::Debug for StationIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StationIdentity")
            .field("key", &self.key.public_key())
            .field("local", &self.local)
            .finish()
    }
}

impl StationIdentity {
    /// `key`, with the certificate file at `local` when there is one.
    pub fn new(key: Arc<SigningKey>, local: Option<PathBuf>) -> Self {
        Self { key, local }
    }

    /// The key it signs answers with.
    pub fn key(&self) -> &SigningKey {
        &self.key
    }
}

impl Vault {
    /// Lets this Station sign its answers to secret requests with `identity`'s key, under the
    /// certificate it finds for it.
    #[must_use]
    pub fn with_identity(mut self, identity: StationIdentity) -> Self {
        self.identity = Some(Arc::new(identity));
        self
    }

    /// Reports `weakenings`, what this Station's sealing trust gives up, with
    /// [`weakenings`](Self::weakenings).
    #[must_use]
    pub fn with_weakenings(mut self, weakenings: Vec<String>) -> Self {
        self.weakened = weakenings;
        self
    }

    /// What this Station's sealing trust gives up now: what it was opened with, and, where
    /// Stations must be certified, a certificate of its own that does not hold.
    pub fn weakenings(&self, now: f64) -> Vec<String> {
        let mut weakenings = self.weakened.clone();
        if !self.trust.accepts_uncertified_stations()
            && let Err(why) = self.own_certificate(now)
        {
            weakenings.push(format!(
                "this Station is not certified ({why}): no Station wraps a scope key or seals a \
                 harness login for it and no gateway seals a secret request to it"
            ));
        }
        weakenings
    }

    /// The sealing key `recipient` may be sealed to, as [`certified_key_of`] says; a Station
    /// certificate a Station accepts raises the floor of its subject's serials.
    pub(super) fn certified_key(
        &self,
        recipient: &Recipient,
        headquarters: bool,
        now: f64,
    ) -> Result<SealingPublicKey, VaultError> {
        let (public, held) = certified_key_of(
            self.registry.as_ref(),
            &self.trust,
            recipient,
            headquarters,
            now,
        )?;
        if let Some(held) = held {
            if let Some(issuer) = &held.issuer {
                self.accept_certificate(issuer)?;
            }
            self.accept_certificate(&held.certificate)?;
        }
        Ok(public)
    }

    /// This Station's certificate that holds now for its own keys, newest serial first: the one in
    /// its sealing directory or the Registry's; else why there is none.
    ///
    /// # Errors
    ///
    /// The words to report.
    pub fn own_certificate(&self, now: f64) -> Result<StationCertificate, String> {
        // A Registry that cannot be read leaves what this Station already knows of revocations.
        let _ = self.trust.refresh_revocations(self.registry.as_ref(), now);
        let identity = self
            .identity
            .as_ref()
            .ok_or("this Station holds no key to sign its answers with")?;
        let mut found = Vec::new();
        if let Some(path) = &identity.local {
            match std::fs::read_to_string(path) {
                Ok(text) => match StationCertificate::from_json(&text) {
                    Some(held) => found.push(held),
                    None => return Err(format!("{} holds no certificate", path.display())),
                },
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("{}: {error}", path.display())),
            }
        }
        if let Ok(Some(held)) = station_certificate(self.registry.as_ref(), &self.station) {
            found.push(held);
        }
        if found.is_empty() {
            return Err(
                "no certificate is in the Registry or this Station's sealing directory: run \
                 `ai6 secret-trust certify-station` for it"
                    .to_owned(),
            );
        }
        let mut why = String::new();
        let mut best: Option<StationCertificate> = None;
        for held in found {
            match self.check_station_certificate(identity, &held, now) {
                Ok(()) => {
                    if best
                        .as_ref()
                        .is_none_or(|kept| kept.certificate.serial < held.certificate.serial)
                    {
                        best = Some(held);
                    }
                }
                Err(refused) => why = refused,
            }
        }
        best.ok_or(why)
    }

    fn check_station_certificate(
        &self,
        identity: &StationIdentity,
        held: &StationCertificate,
        now: f64,
    ) -> Result<(), String> {
        let certified = self
            .trust
            .certified_station(&self.station, held, false, now)?;
        if certified.sealing != self.key.public_key().to_text()
            || certified.answers != identity.key.public_key()
        {
            return Err("its certificate names other keys than this Station's".to_owned());
        }
        Ok(())
    }

    /// Proves this Station's own keys with the supplied certificate, before activating it.
    ///
    /// # Errors
    ///
    /// Why the certificate or Station trust does not hold.
    pub fn candidate_station_credential(
        &self,
        held: StationCertificate,
        now: f64,
    ) -> Result<StationCredential, String> {
        if !self.trust.pins_roots() {
            return Err("this Station pins no signing root".to_owned());
        }
        let identity = self
            .identity
            .as_ref()
            .ok_or("this Station holds no key to sign its answers with")?;
        self.trust
            .refresh_revocations(self.registry.as_ref(), now)
            .map_err(|error| error.to_string())?;
        self.check_station_certificate(identity, &held, now)?;
        if held.certificate.not_before > now
            || held.certificate.not_after <= now
            || held
                .issuer
                .as_ref()
                .is_some_and(|issuer| issuer.not_after <= now)
        {
            return Err("the replacement certificate must already be valid".to_owned());
        }
        Ok(StationCredential::new(identity.key.clone(), move |_| {
            Ok(held.clone())
        }))
    }

    /// How this Station proves itself to a gateway (see [`StationCredential`]): its answers key
    /// and the certificate [`own_certificate`](Self::own_certificate) finds. `None` when this
    /// Station holds no such key or pins no root, since a certificate is then believed by no one
    /// and the Station is left to present its shared token as before.
    pub fn station_credential(self: &Arc<Self>) -> Option<StationCredential> {
        let identity = self.identity.as_ref()?;
        if !self.trust.pins_roots() {
            return None;
        }
        let vault = self.clone();
        Some(StationCredential::new(identity.key.clone(), move |now| {
            vault.own_certificate(now)
        }))
    }

    /// Puts this Station's certificate from its sealing directory in the Registry, when it holds
    /// and the Registry has another: what others seal to. Returns the certificate in force.
    ///
    /// # Errors
    ///
    /// Why this Station has no certificate, in words to report.
    pub fn publish_own_certificate(&self, now: f64) -> Result<StationCertificate, String> {
        let held = self.own_certificate(now)?;
        let published = station_certificate(self.registry.as_ref(), &self.station)
            .ok()
            .flatten();
        if published.as_ref() != Some(&held) {
            publish_station_certificate(self.registry.as_ref(), &held, &self.station, now)
                .map_err(|error| error.to_string())?;
        }
        Ok(held)
    }

    /// The copies that sign this Station's answer `label` with `body` to request `id`; none when it
    /// has no certificate, which leaves the answer unsigned.
    pub(super) fn answer_signature(
        &self,
        id: &str,
        label: &str,
        body: &[u8],
        now: f64,
    ) -> BTreeMap<String, SealedCopy> {
        match (&self.identity, self.own_certificate(now)) {
            (Some(identity), Ok(held)) => sign_answer(&identity.key, &held, id, label, body),
            _ => BTreeMap::new(),
        }
    }
}
