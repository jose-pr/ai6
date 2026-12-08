// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Revoked certificates: a root's signed statement that one serial of a subject's certificate no
//! longer holds, kept in the Registry for every Station and gateway to read.
//!
//! The serial floor ([`Marks`](super::super::Marks)) retires a key when the root certifies the
//! subject's next one; a revocation retires a certificate with no successor, at once, before it
//! expires. Only a pinned root's signature makes one count, so a Registry writer cannot revoke
//! what the root did not, and cannot make one lie. What a Registry writer can do is withhold or
//! delete a record: a Station or gateway keeps what it has read in a file of its own
//! ([`REVOKED_FILE`]), and a certificate's short life stays the bound for one that never reached it.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use super::super::ownership::sealing_file_error;
use super::{PublicKey, SigningKey, Trust, TrustBuilder, hex, put, replace_file, unhex};
use crate::directorates::q::sealing::VaultError;
use crate::directorates::registry::backend::RegistryBackend;
use crate::directorates::registry::sealed::{SealedCopy, SealedExpect};

/// The file beside a Station's trust that keeps the revocations it has read.
pub const REVOKED_FILE: &str = "sealing.revoked";
/// How often a Station or gateway reads the Registry's revocations again by default, in seconds.
pub const DEFAULT_REVOCATION_REFRESH: f64 = 5.0;

const REVOCATION_TAG: &[u8] = b"ai6-revocation-v1";
const REVOKED_PREFIX: &str = "secret-revoked/";
const COPY: &str = "revocation";

/// A root's statement that certificate `serial` of `subject` no longer holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revocation {
    /// Whose certificate (`m`, `gateway`, `station:<id>`, `person:<id>` for a device certificate).
    pub subject: String,
    /// The serial that is revoked.
    pub serial: u64,
    /// When the root revoked it, Unix seconds.
    pub revoked_at: f64,
    /// The root that signed it.
    pub issuer: String,
    /// The root's signature, hex.
    pub signature: String,
}

impl Revocation {
    /// `root`'s revocation of `subject`'s certificate `serial`, made at `revoked_at`.
    pub fn issue(root: &SigningKey, subject: &str, serial: u64, revoked_at: f64) -> Self {
        let mut revocation = Self {
            subject: subject.to_owned(),
            serial,
            revoked_at,
            issuer: root.public_key().to_text(),
            signature: String::new(),
        };
        revocation.signature = hex(&root.sign(&revocation.message()));
        revocation
    }

    fn message(&self) -> Vec<u8> {
        let mut out = REVOCATION_TAG.to_vec();
        put(&mut out, self.subject.as_bytes());
        out.extend_from_slice(&self.serial.to_be_bytes());
        out.extend_from_slice(&self.revoked_at.to_bits().to_be_bytes());
        put(&mut out, self.issuer.as_bytes());
        out
    }

    /// The revocation as JSON text.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a revocation is JSON")
    }

    /// The revocation `text` holds, or `None`.
    pub fn from_json(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }

    /// The name the Registry keeps it under.
    fn name(&self) -> String {
        format!("{REVOKED_PREFIX}{}/{}", self.subject, self.serial)
    }
}

#[derive(Debug, Default)]
struct Known {
    held: BTreeMap<(String, u64), Revocation>,
    refreshed: Option<f64>,
    path: Option<PathBuf>,
}

/// The revocations a Trust has read and checked, shared by every copy of it.
#[derive(Debug, Clone, Default)]
pub(super) struct Revocations(Arc<Mutex<Known>>);

impl PartialEq for Revocations {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.lock().held.keys().eq(other.lock().held.keys())
    }
}

impl Revocations {
    fn lock(&self) -> std::sync::MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn contains(&self, subject: &str, serial: u64) -> bool {
        self.lock().held.contains_key(&(subject.to_owned(), serial))
    }
}

impl Trust {
    /// Whether this Trust passes over revocations (the operator's weakening).
    pub fn ignores_revocations(&self) -> bool {
        self.ignore_revocations
    }

    /// Whether certificate `serial` of `subject` is revoked, by a revocation this Trust has read.
    pub fn is_revoked(&self, subject: &str, serial: u64) -> bool {
        !self.ignore_revocations && self.revoked.contains(subject, serial)
    }

    /// Takes `revocation` when a pinned root signed it; false when none did.
    ///
    /// # Errors
    ///
    /// When the file named by [`revocations_kept`](TrustBuilder::revocations_kept) cannot be
    /// written.
    pub fn revoke(&self, revocation: &Revocation) -> io::Result<bool> {
        let Some(signature) = unhex(&revocation.signature) else {
            return Ok(false);
        };
        let vouched = self.roots.iter().any(|root: &PublicKey| {
            root.to_text() == revocation.issuer && root.verify(&revocation.message(), &signature)
        });
        if !vouched {
            return Ok(false);
        }
        let mut known = self.revoked.lock();
        let key = (revocation.subject.clone(), revocation.serial);
        if known.held.contains_key(&key) {
            return Ok(true);
        }
        known.held.insert(key, revocation.clone());
        Self::keep(&known)?;
        Ok(true)
    }

    fn keep(known: &Known) -> io::Result<()> {
        let Some(path) = &known.path else {
            return Ok(());
        };
        let all: Vec<&Revocation> = known.held.values().collect();
        let bytes = serde_json::to_vec_pretty(&all).map_err(io::Error::other)?;
        replace_file(path, &bytes).map_err(|error| sealing_file_error(path, "write", error))
    }

    /// Reads the Registry's revocations and takes the ones a pinned root signed, unless it did so
    /// within the refresh interval of `now`. Returns how many it did not know before.
    ///
    /// # Errors
    ///
    /// The Registry's; the file of kept revocations'.
    pub fn refresh_revocations(
        &self,
        registry: &dyn RegistryBackend,
        now: f64,
    ) -> Result<usize, VaultError> {
        if self.ignore_revocations || self.accepts_unsigned() {
            return Ok(0);
        }
        {
            let mut known = self.revoked.lock();
            if let Some(at) = known.refreshed
                && now >= at
                && now - at < self.revocation_refresh
            {
                return Ok(0);
            }
            known.refreshed = Some(now);
        }
        let mut learned = 0;
        for name in registry.sealed_revisions()?.into_keys() {
            if !name.starts_with(REVOKED_PREFIX) {
                continue;
            }
            let Some(record) = registry.sealed_value(&name)? else {
                continue;
            };
            let Some(revocation) = record
                .copies
                .get(COPY)
                .and_then(|copy| super::super::from_base64(&copy.sealed))
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .and_then(|text| Revocation::from_json(&text))
            else {
                continue;
            };
            // A record under another name than its own says nothing.
            if revocation.name() != name {
                continue;
            }
            let known_before = self
                .revoked
                .contains(&revocation.subject, revocation.serial);
            match self.revoke(&revocation) {
                Ok(true) if !known_before => learned += 1,
                Ok(_) => {}
                Err(error) => {
                    let path = self
                        .revoked
                        .lock()
                        .path
                        .clone()
                        .unwrap_or_else(|| PathBuf::from(REVOKED_FILE));
                    return Err(VaultError::SealingFile { path, error });
                }
            }
        }
        Ok(learned)
    }
}
impl TrustBuilder {
    /// Keeps what this Trust reads of revocations in `path`, and takes what is already there:
    /// each entry is checked against the roots again, so a file that was edited counts for what
    /// it still proves.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or holds no revocations; the message names the path.
    pub fn revocations_kept(self, path: &Path) -> io::Result<Self> {
        let loaded: Vec<Revocation> = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{} holds no revocations", path.display()),
                )
            })?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(sealing_file_error(path, "read", error)),
        };
        self.0.revoked.lock().path = Some(path.to_path_buf());
        for revocation in &loaded {
            self.0.revoke(revocation)?;
        }
        Ok(self)
    }
}

/// Keeps `revocation` in the Registry, where every Station and gateway reads it.
///
/// # Errors
///
/// The Registry's.
pub fn publish_revocation(
    registry: &dyn RegistryBackend,
    revocation: &Revocation,
    writer: &str,
    now: f64,
) -> Result<(), VaultError> {
    let copies = BTreeMap::from([(
        COPY.to_owned(),
        SealedCopy {
            key: String::new(),
            sealed: super::super::base64_text(revocation.to_json().as_bytes()),
        },
    )]);
    registry.store_sealed(&revocation.name(), &copies, writer, SealedExpect::Any, now)?;
    Ok(())
}
