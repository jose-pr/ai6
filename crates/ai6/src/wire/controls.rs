//! Operator control requests and their status as served by Universal Exports.

use serde::{Deserialize, Serialize};

/// One operator control and what became of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ControlStatus {
    /// Identity of this control, also the key of its status route.
    pub control_id: String,
    /// The Operation the requester was authorized for.
    pub operation_id: String,
    /// The Mission the control acts on.
    pub mission_id: String,
    /// The Run expected to be the Mission's current one, when known.
    pub run_id: Option<String>,
    /// `cancel`, `retry`, `resume` or `interrupt`.
    pub action: String,
    /// The Agent a retry is given to, when one was named.
    pub agent: Option<String>,
    /// The Station asked to act.
    pub station_id: String,
    /// `queued`, `delivered` (the Station took it), `applied`, `rejected` or `expired`.
    pub status: String,
    /// The Mission's state the Station reported afterwards.
    pub state: Option<String>,
    /// Why the Station rejected the control, in AI6's own words.
    pub reason: Option<String>,
    /// The person who asked.
    #[serde(default)]
    pub requested_by: String,
    /// When the control was asked for, as Unix seconds.
    #[serde(default)]
    pub requested_at: f64,
    /// When the control was applied, rejected or expired, as Unix seconds.
    pub finished_at: Option<f64>,
    /// When it expires if no Station has acted by then: `requested_at` plus `[controls] ttl`.
    #[serde(default)]
    pub expires_at: f64,
    /// When the Station asked to act last checked in, as Unix seconds; `None` for a settled
    /// control or a Station the Registry has no check-in for.
    pub station_seen: Option<f64>,
    /// How many controls queued before this one wait for the same Station; 0 once delivered.
    #[serde(default)]
    pub queued_ahead: usize,
}

impl ControlStatus {
    /// Whether the Station still has to act.
    pub fn is_open(&self) -> bool {
        matches!(self.status.as_str(), "queued" | "delivered")
    }
}

/// The body of `POST /v1/user/operations/{operation_id}/missions/{mission_id}/actions`.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlRequest {
    /// The operator action the Station is asked to take.
    pub action: String,
    /// The Agent offered a retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The person's message on resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The Run an interrupt expects to act on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The Station to ask, whether or not it holds the Mission's claim: for the entries of its
    /// own queue (`drop`, `reload`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station: Option<String>,
    /// A key with which to retry the same request.
    pub idempotency_key: String,
}

/// What `POST /v1/user/operations/{operation_id}/missions/{mission_id}/probe` answers: the
/// request for probes as recorded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeRequested {
    /// The Operation.
    pub operation_id: String,
    /// The Mission's UID.
    pub mission_id: String,
    /// The run whose deliverables will be probed.
    pub number: u32,
    /// AI6's Run ID of that run.
    pub run_id: String,
    /// When it was asked for, as Unix seconds.
    pub requested_at: f64,
}
