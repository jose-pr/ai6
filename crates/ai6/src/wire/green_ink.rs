//! What a person sends to decide a green ink request or to grant a class of steps.

use serde::{Deserialize, Serialize};

use crate::ApprovalAnswers;

/// The body of `POST .../green-ink/{id}/approve`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApproveRequest {
    /// Seconds the approval lasts; one hour when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in_secs: Option<u64>,
    /// What to tell the Agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Which offered option to approve, when the request offers options.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<String>,
    /// Typed answers for the request's form, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<ApprovalAnswers>,
}

/// The body of `POST .../green-ink/{id}/reject`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RejectRequest {
    /// Why, for the Agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The body of `POST .../green-ink/{id}/revoke`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevokeRequest {
    /// Why, for the record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The body of `POST .../green-ink/{id}/rearm`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RearmRequest {
    /// Seconds it waits for a decision again; as long as it first waited when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in_secs: Option<u64>,
    /// Why, for the record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The body of `POST .../class-authorizations`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassRequest {
    /// The step classes it covers.
    pub kinds: Vec<String>,
    /// Which targets it covers, as a pattern.
    pub target_pattern: String,
    /// The Agents it covers.
    #[serde(default)]
    pub agents: Vec<String>,
    /// The roles it covers.
    #[serde(default)]
    pub roles: Vec<String>,
    /// For kind `proposal`: roles a proposed Mission may ask for besides its parent's own.
    #[serde(default)]
    pub proposed_roles: Vec<String>,
    /// The lowest clearance that may use it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearance_min: Option<String>,
    /// How many times it may be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_uses: Option<u32>,
    /// Seconds it lasts.
    pub expires_in_secs: u64,
}
