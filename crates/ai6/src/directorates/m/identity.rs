//! Validated identities crossing the daemon and agent-handler boundary.

use core::borrow::Borrow;
use core::fmt;
use core::str::FromStr;
use serde::{Deserialize, Serialize};

use guatiao::value::convert::{FromValue, MapError, ToValue};
use guatiao::{Alloc, Schema, Value, ValueError};

/// The largest accepted Mission or Run identity, in UTF-8 bytes.
pub const MAX_ID_BYTES: usize = 256;

/// A Mission or Run identifier is empty, over limit, or contains a control character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct InvalidIdentity;

impl fmt::Display for InvalidIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("identity must be non-empty, bounded, and contain no control characters")
    }
}

impl core::error::Error for InvalidIdentity {}

/// AI6's identifier for one unit of work; a Mission may group several Runs.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Schema, serde::Serialize, serde::Deserialize,
)]
#[map(crate = ::guatiao, transparent)]
#[serde(try_from = "String", into = "String")]
pub struct MissionId(String);

/// A provider-issued identifier for one resumable agent operation.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Schema, serde::Serialize, serde::Deserialize,
)]
#[map(crate = ::guatiao, transparent)]
#[serde(try_from = "String", into = "String")]
pub struct RunId(String);

/// One step of a sign-in that passed, kept with the sign-in so that a later renewal is decided
/// again by the steps it was opened with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignInFactor {
    method: String,
    /// The provider that accepted it, by the ID the sign-in policy lists it under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    /// The person the step named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    person: Option<String>,
}

impl SignInFactor {
    /// A step presented as `method`, accepted by `provider`, naming `person`.
    pub fn try_new(
        method: impl Into<String>,
        provider: Option<String>,
        person: Option<String>,
    ) -> Result<Self, InvalidIdentity> {
        let method = method.into();
        let sound = |text: &str| {
            !text.is_empty() && text.len() <= MAX_ID_BYTES && !text.chars().any(char::is_control)
        };
        if !sound(&method)
            || provider.as_deref().is_some_and(|text| !sound(text))
            || person.as_deref().is_some_and(|text| !sound(text))
        {
            return Err(InvalidIdentity);
        }
        Ok(Self {
            method,
            provider,
            person,
        })
    }

    /// The method word the step was presented as.
    pub fn method(&self) -> &str {
        &self.method
    }

    /// The provider that accepted it, when it is known.
    pub fn provider(&self) -> Option<&str> {
        self.provider.as_deref()
    }

    /// The person it named.
    pub fn person(&self) -> Option<&str> {
        self.person.as_deref()
    }
}

/// What pairing a browser key changed on its sign-in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct BrowserKeyPairing {
    /// Whether the key is new to the sign-in; a key already paired changes nothing.
    pub added: bool,
    /// The oldest keys the sign-in dropped to make room, oldest first; empty when none went.
    pub evicted: Vec<String>,
}

/// Shared metadata for one host-issued device token; it never contains the bearer secret.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessTokenRecord {
    token_id: String,
    digest: String,
    person_id: String,
    issued_at: f64,
    expires_at: f64,
    revoked_at: Option<f64>,
    /// The token ID of the session cookie this token's sign-in holds; revoking either ends both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sign_in: Option<String>,
    /// This record is a sign-in's session cookie, whose secret is no bearer.
    #[serde(default, skip_serializing_if = "core::ops::Not::not")]
    session_cookie: bool,
    /// The steps the sign-in passed; empty for a token no sign-in made.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    factors: Vec<SignInFactor>,
    /// Noise peer IDs paired to this sign-in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    browser_keys: Vec<String>,
}

impl AccessTokenRecord {
    /// Validates and stores one access-token record in the Registry format.
    pub fn try_new(
        token_id: impl Into<String>,
        digest: impl Into<String>,
        person_id: impl Into<String>,
        issued_at: f64,
        expires_at: f64,
        revoked_at: Option<f64>,
    ) -> Result<Self, InvalidIdentity> {
        let token_id = token_id.into();
        let digest = digest.into();
        let person_id = person_id.into();
        let canonical_id = uuid::Uuid::parse_str(&token_id).map_err(|_| InvalidIdentity)?;
        if canonical_id.to_string() != token_id
            || digest.len() != 64
            || !digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || person_id.is_empty()
            || person_id.len() > MAX_ID_BYTES
            || person_id.chars().any(char::is_control)
            || !issued_at.is_finite()
            || !expires_at.is_finite()
            || expires_at <= issued_at
            || revoked_at.is_some_and(|time| !time.is_finite())
        {
            return Err(InvalidIdentity);
        }
        Ok(Self {
            token_id,
            digest,
            person_id,
            issued_at,
            expires_at,
            revoked_at,
            sign_in: None,
            session_cookie: false,
            factors: Vec::new(),
            browser_keys: Vec::new(),
        })
    }

    /// The steps the sign-in passed; empty when no sign-in made this token.
    pub fn factors(&self) -> &[SignInFactor] {
        &self.factors
    }

    /// Whether this sign-in has paired the browser's Noise key.
    pub fn has_browser_key(&self, peer: &str) -> bool {
        self.browser_keys.iter().any(|key| key == peer)
    }

    /// Pairs `peer`. A sign-in already holding `limit` keys drops its oldest one to make room,
    /// and the result names it.
    pub(crate) fn pair_browser_key(
        &mut self,
        peer: &str,
        limit: usize,
    ) -> std::io::Result<BrowserKeyPairing> {
        if !peer.starts_with("sha256:")
            || !peer
                .parse::<coqui_peer::PeerId>()
                .is_ok_and(|id| id.to_string() == peer)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid Noise peer ID",
            ));
        }
        let mut paired = BrowserKeyPairing::default();
        if !self.has_browser_key(peer) {
            if limit == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::StorageFull,
                    "sign-in may pair no browser keys",
                ));
            }
            if self.browser_keys.len() >= limit {
                let excess = self.browser_keys.len() + 1 - limit;
                paired.evicted = self.browser_keys.drain(..excess).collect();
            }
            self.browser_keys.push(peer.to_owned());
            paired.added = true;
        }
        Ok(paired)
    }

    /// The same record as a sign-in's session cookie. [`find_access_token`] never answers with
    /// one.
    ///
    /// [`find_access_token`]: crate::AccessTokenStore::find_access_token
    #[must_use]
    pub fn into_session_cookie(mut self) -> Self {
        self.session_cookie = true;
        self.sign_in = None;
        self
    }

    /// The same record as a bearer token of the sign-in holding the session cookie `sign_in`,
    /// a token ID: the token stops being accepted when that sign-in is revoked.
    pub fn in_sign_in(mut self, sign_in: impl Into<String>) -> Result<Self, InvalidIdentity> {
        let sign_in = sign_in.into();
        let canonical = uuid::Uuid::parse_str(&sign_in).map_err(|_| InvalidIdentity)?;
        if canonical.to_string() != sign_in || self.session_cookie {
            return Err(InvalidIdentity);
        }
        self.sign_in = Some(sign_in);
        Ok(self)
    }

    /// This record with other times, checked again; everything else it says is kept.
    pub(crate) fn retimed(
        &self,
        expires_at: f64,
        revoked_at: Option<f64>,
    ) -> Result<Self, InvalidIdentity> {
        if self.session_cookie && self.sign_in.is_some() {
            return Err(InvalidIdentity);
        }
        let record = Self::try_new(
            &self.token_id,
            &self.digest,
            &self.person_id,
            self.issued_at,
            expires_at,
            revoked_at,
        )?;
        let record = match &self.sign_in {
            Some(sign_in) => record.in_sign_in(sign_in)?,
            None => record,
        };
        let mut record = record;
        record.factors.clone_from(&self.factors);
        record.browser_keys.clone_from(&self.browser_keys);
        Ok(if self.session_cookie {
            record.into_session_cookie()
        } else {
            record
        })
    }

    /// The session cookie's token ID when this token belongs to such a sign-in.
    pub fn sign_in(&self) -> Option<&str> {
        self.sign_in.as_deref()
    }

    /// Whether this record is a sign-in's session cookie rather than a bearer token.
    pub fn is_session_cookie(&self) -> bool {
        self.session_cookie
    }

    /// Returns the public revocation identifier.
    pub fn token_id(&self) -> &str {
        &self.token_id
    }

    /// Returns the SHA-256 digest used by the shared Registry lookup index.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// Returns the authoritative Directory person identifier.
    pub fn person_id(&self) -> &str {
        &self.person_id
    }

    /// Returns the token issue time as Unix seconds.
    pub fn issued_at(&self) -> f64 {
        self.issued_at
    }

    /// Returns the token expiry as Unix seconds.
    pub fn expires_at(&self) -> f64 {
        self.expires_at
    }

    /// Returns the revocation time, if revoked.
    pub fn revoked_at(&self) -> Option<f64> {
        self.revoked_at
    }

    /// Whether this token is valid at one Unix timestamp.
    pub fn active_at(&self, now: f64) -> bool {
        now.is_finite()
            && self.revoked_at.is_none()
            && self.issued_at <= now
            && now < self.expires_at
    }
}
/// Builds a [`AccessTokenRecord`]: set what differs from the defaults, then [`build`](Self::build).
#[derive(Debug, Clone)]
#[must_use]
pub struct AccessTokenRecordBuilder(AccessTokenRecord);

impl AccessTokenRecord {
    /// A builder over what [`AccessTokenRecord::try_new`] makes.
    pub fn try_builder(
        token_id: impl Into<String>,
        digest: impl Into<String>,
        person_id: impl Into<String>,
        issued_at: f64,
        expires_at: f64,
        revoked_at: Option<f64>,
    ) -> Result<AccessTokenRecordBuilder, InvalidIdentity> {
        Self::try_new(
            token_id, digest, person_id, issued_at, expires_at, revoked_at,
        )
        .map(AccessTokenRecordBuilder)
    }

    /// A builder over this value, to change what it holds.
    pub fn into_builder(self) -> AccessTokenRecordBuilder {
        AccessTokenRecordBuilder(self)
    }
}

impl AccessTokenRecordBuilder {
    /// The finished [`AccessTokenRecord`].
    #[must_use]
    pub fn build(self) -> AccessTokenRecord {
        self.0
    }

    /// The same record as the result of a sign-in that passed `factors`.
    pub fn factors(mut self, factors: Vec<SignInFactor>) -> Self {
        self.0.factors = factors;
        self
    }
}

impl fmt::Debug for AccessTokenRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AccessTokenRecord")
            .field("token_id", &self.token_id)
            .field("digest", &"[REDACTED]")
            .field("person_id", &self.person_id)
            .field("issued_at", &self.issued_at)
            .field("expires_at", &self.expires_at)
            .field("revoked_at", &self.revoked_at)
            .field("sign_in", &self.sign_in)
            .field("session_cookie", &self.session_cookie)
            .field("factors", &self.factors.len())
            .finish()
    }
}

macro_rules! identity {
    ($type:ident) => {
        impl $type {
            /// Validates and stores an identifier.
            pub fn try_new(value: impl Into<String>) -> Result<Self, InvalidIdentity> {
                let value = value.into();
                if value.is_empty()
                    || value.len() > MAX_ID_BYTES
                    || value.chars().any(char::is_control)
                {
                    return Err(InvalidIdentity);
                }
                Ok(Self(value))
            }

            /// Returns the identifier text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $type {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl Borrow<str> for $type {
            fn borrow(&self) -> &str {
                self.as_str()
            }
        }

        impl fmt::Display for $type {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl FromStr for $type {
            type Err = InvalidIdentity;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::try_new(value)
            }
        }

        impl TryFrom<String> for $type {
            type Error = InvalidIdentity;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::try_new(value)
            }
        }

        impl From<$type> for String {
            fn from(value: $type) -> Self {
                value.0
            }
        }

        impl ToValue for $type {
            fn to_value_in(&self, alloc: Alloc) -> Result<Value, ValueError> {
                self.0.to_value_in(alloc)
            }
        }

        impl FromValue for $type {
            const KINDS: guatiao::value::convert::Kinds = String::KINDS;

            fn from_value(value: &Value) -> Result<Self, MapError> {
                let text = String::from_value(value)?;
                Self::try_new(text).map_err(|_| MapError::bad_value("a valid identity"))
            }
        }
    };
}

identity!(MissionId);
identity!(RunId);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identities_display_and_parse_without_changing_the_value() {
        let mission = MissionId::try_new("mission-42").unwrap();
        let run = RunId::try_new("provider-id-9").unwrap();

        assert_eq!(mission.to_string().parse::<MissionId>().unwrap(), mission);
        assert_eq!(run.to_string().parse::<RunId>().unwrap(), run);
        assert_eq!(mission.as_ref(), "mission-42");
        assert_eq!(run.as_ref(), "provider-id-9");
    }

    #[test]
    fn identity_constructors_reject_empty_unbounded_and_control_values() {
        assert!(MissionId::try_new("").is_err());
        assert!(RunId::try_new("x".repeat(MAX_ID_BYTES + 1)).is_err());
        assert!(MissionId::try_new("mission\n42").is_err());
    }

    #[test]
    fn access_token_records_validate_times_and_redact_the_digest() {
        let record = AccessTokenRecord::try_new(
            "e747dbba-9a28-4463-a1ab-e31ed79d8991",
            "a".repeat(64),
            "person-007",
            100.0,
            200.0,
            None,
        )
        .unwrap();
        assert!(record.active_at(150.0));
        assert!(!record.active_at(200.0));
        assert!(!format!("{record:?}").contains(&"a".repeat(64)));
        assert!(
            AccessTokenRecord::try_new(
                "e747dbba-9a28-4463-a1ab-e31ed79d8991",
                "A".repeat(64),
                "person-007",
                100.0,
                200.0,
                None,
            )
            .is_err()
        );
        assert!(
            AccessTokenRecord::try_new(
                "e747dbba-9a28-4463-a1ab-e31ed79d8991",
                "a".repeat(64),
                "person-007",
                200.0,
                100.0,
                None,
            )
            .is_err()
        );
    }
}
