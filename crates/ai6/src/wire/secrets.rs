//! The secret values and scope keys Universal Exports lists, and where a request about one
//! stands. No value is in any of them.

use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;
use std::fmt;

use zeroize::Zeroize;

/// One value as listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValueRow {
    /// Its name.
    pub name: String,
    /// The scope it is in.
    pub scope: String,
    /// Its revision.
    pub revision: u64,
    /// The scope key's ID.
    pub key_id: String,
}

/// One scope key as listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeRow {
    /// The scope.
    pub scope: String,
    /// The key record's revision.
    pub revision: u64,
    /// The key's ID.
    pub key_id: String,
    /// The Stations it is wrapped for.
    pub stations: Vec<String>,
    /// Whether a rotation is unfinished.
    pub rotating: bool,
    /// Why M's signature on the record does not verify; its Stations are then not listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

/// What `GET /v1/user/secrets` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretListing {
    /// The values.
    pub values: Vec<ValueRow>,
    /// The scope keys.
    pub scopes: Vec<ScopeRow>,
}

/// What a request for a secret verb answers: the request's ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretAccepted {
    /// The request's ID.
    pub id: String,
}

/// Where a request stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SecretState {
    /// No Station has answered it, or none certain.
    Pending,
    /// A Station did it.
    Done,
    /// A Station refused or failed.
    Failed,
    /// A state a newer gateway reports.
    #[serde(other)]
    Unknown,
}

/// What `GET /v1/user/secrets/requests/{id}` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretAnswer {
    /// Where it stands.
    pub state: SecretState,
    /// What a Station did, once `done`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<SecretOutcome>,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why an answer that is there is not trusted; the request is still `pending`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unverified: Option<String>,
}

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
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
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
