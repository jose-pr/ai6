// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Secret writes asked of the Stations: a gateway holds no sealing key, so it cannot encrypt a
//! value under a scope key. It seals the request to the Stations that hold the key and leaves it
//! in the Registry; a Station that holds the key opens it, makes the change with its own
//! [`Vault`], and answers in plain, with nothing of the value in the answer.
//!
//! A request is `secret-request/<id>` (one sealed copy for each Station asked), the Station that
//! takes it first claims `secret-claim/<id>`, and the answer is `secret-result/<id>`, read by
//! [`status`]. A request is signed by a key a root certified for requests (M's, or the gateway's),
//! and a Station refuses one that is unsigned, expired, altered or signed by another key before it
//! acts, unless it was told to accept them unsigned. A request is sealed only to the sealing key a
//! Station's certificate names, and it names the Registry state it was asked against (the value's
//! revision, or the scope key's ID): a Station refuses it once that state has moved on, and does not
//! act twice on one it acted on, so a request put back after it was served is not served again.
//! The answer is signed with the answering Station's certified key, and [`status`] reports none
//! that is not, or a grant or revoke M's signed record does not show, as done.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use super::envelope::{Scope, ScopeKeyInfo, key_basis, value_basis, verified_scope};
use super::signing::Verified;
use super::stations::certified_key_of;
use super::{Recipient, Signer, Trust, Vault, VaultError, base64_text, from_base64};
use crate::directorates::registry::backend::RegistryBackend;
use crate::directorates::registry::sealed::{
    SealedCopy, SealedExpect, SealedRecord, SealedWriteError,
};

const REQUEST_PREFIX: &str = "secret-request/";
const CLAIM_PREFIX: &str = "secret-claim/";
const RESULT_PREFIX: &str = "secret-result/";

/// What a person asks of the Stations about a secret. A value is in the request only until a
/// Station opens it.
#[derive(Serialize, Deserialize)]
#[serde(tag = "verb", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SecretRequest {
    /// Writes `value` as `name`, in `scope` (the scope it is in, else `global`). A scope with no
    /// key gets one, wrapped for `stations` (this Station when none), each pinned by `pins`.
    Put {
        /// The value's name.
        name: String,
        /// The scope, `global`, `operation:<id>` or `compartment:<id>`.
        scope: Option<String>,
        /// The value.
        value: String,
        /// The revision it replaces; any when none.
        expect: Option<u64>,
        /// The Operation a new value belongs to: with no `scope` and no value of the name, its
        /// scope is `operation:<id>`, and not `global`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operation: Option<String>,
        /// The Stations a new scope key is wrapped for.
        #[serde(default)]
        stations: Vec<String>,
        /// The fingerprint each Station's sealing key must be signed by, by Station.
        #[serde(default)]
        pins: BTreeMap<String, String>,
    },
    /// Writes a new value of one that exists, in its own scope, under the scope's key.
    Rotate {
        /// The value's name.
        name: String,
        /// The new value.
        value: String,
        /// The revision it replaces; any when none.
        expect: Option<u64>,
    },
    /// Replaces the scope's key and encrypts every value of the scope again.
    RotateKey {
        /// The scope.
        scope: String,
    },
    /// Wraps the scope's key for one more Station.
    Grant {
        /// The scope.
        scope: String,
        /// The Station.
        station: String,
        /// The fingerprint its sealing key must be signed by.
        pin: Option<String>,
    },
    /// Takes a Station out of the scope: its wrap goes and the key is replaced.
    Revoke {
        /// The scope.
        scope: String,
        /// The Station.
        station: String,
    },
    /// Removes a value of `scope`.
    Remove {
        /// The value's name.
        name: String,
        /// The scope it must be in.
        scope: String,
    },
}

impl SecretRequest {
    /// Whether doing this writes a scope key record, which only a Station holding M's key can.
    fn changes_key_record(&self, vault: &Vault) -> bool {
        match self {
            Self::Put { name, scope, .. } => {
                let scope = match scope {
                    Some(text) => Scope::parse(text).ok(),
                    None => vault
                        .value_info(name)
                        .ok()
                        .flatten()
                        .map(|held| held.scope)
                        .or_else(|| Some(Scope::global())),
                };
                scope.is_none_or(|scope| !matches!(vault.scope_key_info(&scope), Ok(Some(_))))
            }
            Self::Rotate { .. } | Self::Remove { .. } => false,
            Self::RotateKey { .. } | Self::Grant { .. } | Self::Revoke { .. } => true,
        }
    }
}

impl Drop for SecretRequest {
    fn drop(&mut self) {
        match self {
            Self::Put { value, .. } | Self::Rotate { value, .. } => value.zeroize(),
            _ => {}
        }
    }
}

impl fmt::Debug for SecretRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let verb = match self {
            Self::Put { .. } => "Put",
            Self::Rotate { .. } => "Rotate",
            Self::RotateKey { .. } => "RotateKey",
            Self::Grant { .. } => "Grant",
            Self::Revoke { .. } => "Revoke",
            Self::Remove { .. } => "Remove",
        };
        f.debug_struct("SecretRequest")
            .field("verb", &verb)
            .finish_non_exhaustive()
    }
}

/// What a Station did, in words with no value in them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretOutcome {
    /// The verb.
    pub verb: String,
    /// The value, for a verb about one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// The value's revision after a write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    /// The scope key's ID now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    /// The Station a grant or a revoke was about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station: Option<String>,
    /// The Stations the scope key is wrapped for now.
    #[serde(default)]
    pub stations: Vec<String>,
    /// What the person must still know.
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Where a request stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestStatus {
    /// No Station has answered yet.
    Pending,
    /// A Station did it.
    Done(SecretOutcome),
    /// A Station refused or failed, with its words.
    Failed(String),
    /// An answer is there that this side cannot trust, with why: no Station has answered for
    /// certain, and the request stays for one that does.
    Unverified(String),
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// The Registry state `request` acts on, as a request names it: the value's revision for a verb
/// about a value, the scope key's ID for one about a key.
fn basis(registry: &dyn RegistryBackend, request: &SecretRequest) -> Result<String, VaultError> {
    match request {
        SecretRequest::Put { name, .. }
        | SecretRequest::Rotate { name, .. }
        | SecretRequest::Remove { name, .. } => value_basis(registry, name),
        SecretRequest::RotateKey { scope }
        | SecretRequest::Grant { scope, .. }
        | SecretRequest::Revoke { scope, .. } => key_basis(registry, &Scope::parse(scope)?),
    }
}

/// Seals `request` to each of `stations`, each to the sealing key its certificate names under
/// `trust` (and checked against its pin), signs it with `signer` (valid for `lifetime` seconds from
/// `now`; unsigned when none) over the Registry state it is asked against, and leaves it in the
/// Registry as `id` for the first of them that takes it. The gateway holds no sealing key and needs
/// none.
///
/// # Errors
///
/// [`VaultError::Sealing`] for no Station or an `id` that is no name, [`VaultError::Uncertified`],
/// [`VaultError::NoKey`] or [`VaultError::Unverified`] for a Station, [`VaultError::Conflict`]
/// when `id` is taken.
pub fn ask(
    registry: &dyn RegistryBackend,
    trust: &Trust,
    id: &str,
    request: &SecretRequest,
    stations: &[Recipient],
    signer: Option<(&Signer, f64)>,
    now: f64,
) -> Result<(), VaultError> {
    if stations.is_empty() || !valid_id(id) {
        return Err(VaultError::Sealing);
    }
    trust.refresh_revocations(registry, now)?;
    let plain = Zeroizing::new(serde_json::to_vec(request).map_err(|_| VaultError::Sealing)?);
    let mut copies = BTreeMap::new();
    for recipient in stations {
        let (public, _) = certified_key_of(registry, trust, recipient, false, now)?;
        copies.insert(
            recipient.station().to_owned(),
            SealedCopy {
                key: public.to_text(),
                sealed: base64_text(&public.seal(&plain)?),
            },
        );
    }
    if let Some((signer, lifetime)) = signer {
        let names: Vec<String> = copies.keys().cloned().collect();
        let basis = basis(registry, request)?;
        copies.extend(signer.sign_request(id, (now, now + lifetime), &plain, &names, &basis));
    }
    registry.store_sealed(
        &format!("{REQUEST_PREFIX}{id}"),
        &copies,
        "gateway",
        SealedExpect::Absent,
        now,
    )?;
    Ok(())
}

/// Where request `id` stands, as far as `trust` verifies its answer at `now`: an answer no
/// certified Station signed, or a grant or revoke M's signed record of the scope does not show, is
/// [`RequestStatus::Unverified`].
///
/// # Errors
///
/// [`VaultError::NotFound`] for no such request; the Registry's.
pub fn status(
    registry: &dyn RegistryBackend,
    trust: &Trust,
    id: &str,
    now: f64,
) -> Result<RequestStatus, VaultError> {
    if !valid_id(id) {
        return Err(VaultError::NotFound);
    }
    trust.refresh_revocations(registry, now)?;
    if let Some(record) = registry.sealed_value(&format!("{RESULT_PREFIX}{id}"))? {
        return Ok(answer_status(registry, trust, id, &record, now));
    }
    registry
        .sealed_value(&format!("{REQUEST_PREFIX}{id}"))?
        .map(|_| RequestStatus::Pending)
        .ok_or(VaultError::NotFound)
}

/// What the answer `record` to request `id` says, once its signature, and for a grant or a
/// revoke the scope's signed record, bear it out.
fn answer_status(
    registry: &dyn RegistryBackend,
    trust: &Trust,
    id: &str,
    record: &SealedRecord,
    now: f64,
) -> RequestStatus {
    let answer = ["ok", "error"].into_iter().find_map(|label| {
        let copy = record.copies.get(label)?;
        Some((label, from_base64(&copy.sealed)?))
    });
    let Some((label, body)) = answer else {
        return RequestStatus::Unverified("the answer holds nothing".to_owned());
    };
    if !trust.accepts_unsigned()
        && let Err(why) = trust.verify_answer(id, &record.copies, label, &body, now)
    {
        return RequestStatus::Unverified(why);
    }
    if label == "error" {
        return RequestStatus::Failed(String::from_utf8_lossy(&body).into_owned());
    }
    let Ok(done) = serde_json::from_slice::<SecretOutcome>(&body) else {
        return RequestStatus::Unverified("the answer is not one a Station gives".to_owned());
    };
    // A grant or revoke is done only when M's record of the scope says so.
    let expected = match done.verb.as_str() {
        "grant" => Some(true),
        "revoke" => Some(false),
        _ => None,
    };
    if let Some(holds) = expected {
        let (Some(station), Some(scope)) = (&done.station, &done.scope) else {
            return RequestStatus::Unverified("the answer names no Station or scope".to_owned());
        };
        let Ok(scope) = Scope::parse(scope) else {
            return RequestStatus::Unverified("the answer names no scope".to_owned());
        };
        match verified_scope(registry, trust, &scope, now) {
            Ok(Some(info)) if info.stations.contains(station) == holds => {}
            Ok(_) => {
                return RequestStatus::Unverified(format!(
                    "M's record of scope {scope} does not show {station} {}",
                    if holds { "granted" } else { "revoked" }
                ));
            }
            Err(why) => return RequestStatus::Unverified(why),
        }
    }
    RequestStatus::Done(done)
}

fn plain_copy(label: &str, text: &[u8]) -> BTreeMap<String, SealedCopy> {
    BTreeMap::from([(
        label.to_owned(),
        SealedCopy {
            key: String::new(),
            sealed: base64_text(text),
        },
    )])
}

fn outcome(verb: &str, name: Option<&str>, info: &ScopeKeyInfo) -> SecretOutcome {
    SecretOutcome {
        verb: verb.to_owned(),
        name: name.map(str::to_owned),
        scope: Some(info.scope.to_string()),
        revision: None,
        key_id: Some(info.key_id.clone()),
        station: None,
        stations: info.stations.iter().cloned().collect(),
        notes: Vec::new(),
    }
}

impl Vault {
    /// Takes up each request addressed to this Station that no Station has answered for certain
    /// and this Station has not acted on, does it, and answers. Returns the IDs it answered. A
    /// request that fails is answered with the failure; one dated ahead of this Station's clock
    /// is left for later.
    ///
    /// # Errors
    ///
    /// The Registry's, when the requests cannot be listed, and the marks', when this Station cannot
    /// remember a request it is about to act on.
    pub fn serve_requests(&self, now: f64) -> Result<Vec<String>, VaultError> {
        self.trust
            .refresh_revocations(self.registry.as_ref(), now)?;
        let mut answered = Vec::new();
        for name in self.registry.sealed_revisions()?.into_keys() {
            let Some(id) = name.strip_prefix(REQUEST_PREFIX) else {
                continue;
            };
            let Some(record) = self.registry.sealed_value(&name)? else {
                continue;
            };
            let Some(copy) = record.copies.get(&self.station) else {
                continue;
            };
            // A request this Station acted on is not acted on again, whatever became of its answer.
            if self.marks.served(id) {
                continue;
            }
            let claim = format!("{CLAIM_PREFIX}{id}");
            let result = format!("{RESULT_PREFIX}{id}");
            // An answer anyone could have written does not close a request; a signed one does.
            if let Some(held) = self.registry.sealed_value(&result)?
                && !matches!(
                    answer_status(self.registry.as_ref(), &self.trust, id, &held, now),
                    RequestStatus::Unverified(_)
                )
            {
                continue;
            }
            let opened = match self.open_request(id, &record, copy, now) {
                Err(VaultError::NotYetValid(_)) => continue,
                opened => opened,
            };
            // A change to a scope key record needs M's key: leave it for a Station that holds it.
            if let Ok((request, _)) = &opened
                && !self.can_sign()
                && request.changes_key_record(self)
            {
                continue;
            }
            match self.registry.store_sealed(
                &claim,
                &plain_copy(&self.station, b""),
                &self.station,
                SealedExpect::Absent,
                now,
            ) {
                Ok(_) => {}
                Err(SealedWriteError::Conflict { .. }) => continue,
                Err(error) => return Err(error.into()),
            }
            let acted = match opened {
                Err(error) => Err(error),
                Ok((request, window)) => {
                    let until = window.as_ref().map_or_else(
                        || now + self.trust.request_lifetime_max() + self.trust.clock_skew(),
                        |verified| verified.expires,
                    );
                    let asked = window
                        .as_ref()
                        .and_then(|verified| verified.basis.as_deref());
                    match self.check_basis(id, &request, asked) {
                        Err(error) => Err(error),
                        // Remembered before it is done, so a crash midway cannot do it twice.
                        Ok(()) => match self.marks.serve(id, until, now) {
                            Err(error) => {
                                self.registry.remove_sealed(&claim)?;
                                return Err(error);
                            }
                            Ok(false) => Err(VaultError::Untrusted(
                                format!("{REQUEST_PREFIX}{id}"),
                                "this Station already acted on it".to_owned(),
                            )),
                            Ok(true) => self.run_request(&request, now),
                        },
                    }
                }
            };
            let answer = match acted {
                Ok(done) => (
                    "ok",
                    serde_json::to_vec(&done).map_err(|_| VaultError::Sealing)?,
                ),
                Err(error) => ("error", error.to_string().into_bytes()),
            };
            let mut copies = plain_copy(answer.0, &answer.1);
            copies.extend(self.answer_signature(id, answer.0, &answer.1, now));
            self.registry
                .store_sealed(&result, &copies, &self.station, SealedExpect::Any, now)?;
            self.registry.remove_sealed(&name)?;
            self.registry.remove_sealed(&claim)?;
            answered.push(id.to_owned());
        }
        Ok(answered)
    }

    /// Refuses request `id` when the Registry state it was asked against (`asked`) has moved on.
    fn check_basis(
        &self,
        id: &str,
        request: &SecretRequest,
        asked: Option<&str>,
    ) -> Result<(), VaultError> {
        let Some(asked) = asked else {
            return Ok(());
        };
        let held = basis(self.registry.as_ref(), request)?;
        if asked == held {
            return Ok(());
        }
        Err(VaultError::Untrusted(
            format!("{REQUEST_PREFIX}{id}"),
            format!("it was asked against {asked} and the Registry is at {held} now: ask again"),
        ))
    }

    /// Opens this Station's copy of request `id` and checks its signature before anything of it is
    /// read; what the signature says of its window and basis, when this Station checks it.
    fn open_request(
        &self,
        id: &str,
        record: &SealedRecord,
        copy: &SealedCopy,
        now: f64,
    ) -> Result<(SecretRequest, Option<Verified>), VaultError> {
        let sealed = from_base64(&copy.sealed).ok_or(VaultError::Unreadable)?;
        let plain = self.key.open(&sealed).ok_or(VaultError::Unreadable)?;
        let verified = if self.trust.accepts_unsigned() {
            None
        } else {
            let verified = self.trust.verify_request(
                &format!("{REQUEST_PREFIX}{id}"),
                id,
                &record.copies,
                &plain,
                now,
            )?;
            self.accept_certificate(&verified.certificate)?;
            Some(verified)
        };
        let request = serde_json::from_slice(&plain).map_err(|_| VaultError::Unreadable)?;
        Ok((request, verified))
    }

    fn run_request(&self, request: &SecretRequest, now: f64) -> Result<SecretOutcome, VaultError> {
        match request {
            SecretRequest::Put {
                name,
                scope,
                value,
                expect,
                operation,
                stations,
                pins,
            } => {
                let scope = match (scope, self.value_info(name)?, operation) {
                    (Some(text), ..) => Scope::parse(text)?,
                    (None, Some(held), _) => held.scope,
                    (None, None, Some(operation)) => Scope::operation(operation)?,
                    (None, None, None) => Scope::global(),
                };
                let info = match self.scope_key_info(&scope)? {
                    Some(info) => info,
                    None => {
                        let recipients: Vec<Recipient> = if stations.is_empty() {
                            vec![Recipient::named(self.station.clone())]
                        } else {
                            stations
                                .iter()
                                .map(|station| match pins.get(station) {
                                    Some(pin) => Recipient::named(station.clone()).pinned(pin),
                                    None => Recipient::named(station.clone()),
                                })
                                .collect()
                        };
                        self.put_scope_key(&scope, &recipients, now)?
                    }
                };
                let revision = self.write_value(
                    name,
                    &scope,
                    value,
                    expect.map_or(SealedExpect::Any, SealedExpect::Revision),
                    now,
                )?;
                let mut done = outcome("put", Some(name), &info);
                done.revision = Some(revision);
                Ok(done)
            }
            SecretRequest::Rotate {
                name,
                value,
                expect,
            } => {
                let held = self.value_info(name)?.ok_or(VaultError::NotFound)?;
                let info = self
                    .scope_key_info(&held.scope)?
                    .ok_or_else(|| VaultError::NoScopeKey(held.scope.to_string()))?;
                let revision = self.write_value(
                    name,
                    &held.scope,
                    value,
                    expect.map_or(SealedExpect::Any, SealedExpect::Revision),
                    now,
                )?;
                let mut done = outcome("rotate", Some(name), &info);
                done.revision = Some(revision);
                Ok(done)
            }
            SecretRequest::RotateKey { scope } => {
                let info = self.rotate_scope_key(&Scope::parse(scope)?, now)?;
                Ok(outcome("rotate-key", None, &info))
            }
            SecretRequest::Grant {
                scope,
                station,
                pin,
            } => {
                let mut recipient = Recipient::named(station.clone());
                if let Some(pin) = pin {
                    recipient = recipient.pinned(pin);
                }
                let info = self.grant_station(&Scope::parse(scope)?, &recipient, now)?;
                let mut done = outcome("grant", None, &info);
                done.station = Some(station.clone());
                Ok(done)
            }
            SecretRequest::Revoke { scope, station } => {
                let info = self.revoke_station(&Scope::parse(scope)?, station, now)?;
                let mut done = outcome("revoke", None, &info);
                done.station = Some(station.clone());
                done.notes = vec![format!(
                    "{station} keeps every value of the scope it could open before: replace \
                     the secrets themselves at their source"
                )];
                Ok(done)
            }
            SecretRequest::Remove { name, scope } => {
                let scope = Scope::parse(scope)?;
                let removed = self.remove_value_in(name, &scope)?;
                let info = self
                    .scope_key_info(&scope)?
                    .ok_or_else(|| VaultError::NoScopeKey(scope.to_string()))?;
                let mut done = outcome("remove", Some(name), &info);
                if !removed {
                    done.notes = vec![format!("there was no value {name:?}")];
                }
                Ok(done)
            }
        }
    }
}
