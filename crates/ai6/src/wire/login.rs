//! Signing in to Universal Exports and a person's second factor.

use serde::{Deserialize, Serialize};

/// A step of a sign-in: the name and password, or a later step of one under way.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginRequest {
    /// The account name; a later step of a sign-in under way leaves it out.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The password, or the code of a later step.
    #[serde(default)]
    pub secret: String,
    /// The pending sign-in a next step belongs to, as `202` gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<String>,
    /// The method a next step is presented as: `totp`, `recovery_code`, `proxy` or `password`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// How long the token is to last, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_seconds: Option<u64>,
    /// `false` asks a browser's sign-in not to get a session cookie.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_cookie: Option<bool>,
}

/// What a `201` sign-in answers: the token and its times.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IssuedAccessToken {
    /// The token's record.
    pub token_id: String,
    /// The bearer credential.
    pub token: String,
    /// When it expires, as Unix seconds.
    pub expires_at: f64,
    /// Seconds it has left, so a client schedules by this rather than by its own clock.
    pub expires_in: f64,
    /// When renewing stops.
    pub ends_at: Option<f64>,
    /// When the sign-in goes idle without another renewal; `None` with no idle limit.
    pub idle_ends_at: Option<f64>,
}

/// What a `202` sign-in answers: the sign-in waits for another step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignInStep {
    /// The pending sign-in, to give with the next step.
    pub pending: String,
    /// The methods the next step may be presented as.
    #[serde(default)]
    pub methods: Vec<String>,
    /// Seconds the pending sign-in lasts.
    #[serde(default)]
    pub expires_in: f64,
}

/// What `GET /v1/user/factors` says of the signed-in person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactorState {
    /// Whether a one-time code provider is configured.
    pub configured: bool,
    /// Whether the person has a confirmed one-time code factor.
    pub enrolled: bool,
    /// Whether an enrolment waits for its first code.
    pub enrolling: bool,
    /// Whether the sign-in policy lets this sign-in set up a factor.
    pub may_enrol: bool,
}

/// What beginning an enrolment answers; shown once and kept nowhere as itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactorBegun {
    /// The `otpauth://` link, to show as a QR code.
    pub uri: String,
    /// The recovery codes.
    pub recovery_codes: Vec<String>,
}

/// A one-time code, for the app being confirmed or the sign-in under way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactorCode {
    /// The code.
    pub code: String,
    /// The pending sign-in it belongs to, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<String>,
}

/// What confirming a one-time code answers: the factor is now enrolled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactorConfirmed {
    /// Always `true`: a refused code answers an error instead.
    pub enrolled: bool,
}
