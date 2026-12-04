// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Wire contract for Station peer pairing across Universal Exports, a Station relay and `ai6ctl`.
//!
//! No crate feature guards these types so `universal-exports` can share them directly with `ai6`.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::wire::OpaqueJson;

/// One operator pairing request queued at Universal Exports for a Station to handle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingRequest {
    /// Gateway-issued request id paired with [`PairingAnswer::id`].
    pub id: String,
    /// Target Station id (`station_id`).
    pub station: String,
    /// Gateway person id requesting the action, used for per-operator throttling on the Station.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// Operation to run on the Station's peer pairing desk or store.
    pub action: PairingAction,
}

/// Which pairing operation the target Station should run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PairingAction {
    /// Read listener status, effective `[peers]` options, whether a PIN is active (without its
    /// secret value), active PIN slots, and `[peers]` weakenings.
    Status,
    /// Create a single-use or bounded invitation secret and `ai6-join:` link.
    Invite(PairingInviteRequest),
    /// Show a fresh pairing PIN on this Station.
    ShowPin,
    /// Withdraw any currently shown pairing PIN.
    ClearPin,
    /// Submit a PIN shown on a joining Station (`slot` optional if unambiguous).
    SubmitCode(PairingSubmitRequest),
    /// Inspect a waiting device-flow joiner by its user code without approving or denying it.
    Device {
        /// User code shown by the joining Station.
        code: String,
    },
    /// Approve a waiting device-flow joiner by its user code.
    Approve {
        /// User code shown by the joining Station.
        code: String,
        /// Peer id returned when inspecting `code`, bound to prevent approving another joiner.
        expected_peer_id: String,
    },
    /// Deny a waiting device-flow joiner by its user code.
    Deny {
        /// User code shown by the joining Station.
        code: String,
    },
}

/// Parameters to mint an invitation link on a Station.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingInviteRequest {
    /// Maximum uses before the invitation expires (`>= 1`, default `1`).
    pub uses: Option<u32>,
    /// Lifetime expression such as `30m`, `1h`, or `7d` (default `"1h"`).
    pub valid_for: Option<String>,
    /// Operator-chosen description kept with the invitation record.
    pub label: Option<String>,
    /// Optional address hint placed after `@` in the generated `ai6-join:` link.
    pub address: Option<String>,
}

/// A PIN read from a joining Station and submitted to a waiting slot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingSubmitRequest {
    /// Slot number displayed alongside the pending joiner, if any.
    pub slot: Option<u8>,
    /// PIN value typed by the operator.
    pub pin: String,
}

/// A Station's response to one [`PairingRequest`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairingAnswer {
    /// Request id copied from [`PairingRequest::id`].
    pub id: String,
    /// Answering Station's id.
    pub station_id: String,
    /// HTTP status code that Universal Exports should relay when present.
    pub status: u16,
    /// The reply body on 2xx responses, which the gateway relays as the Station wrote it.
    pub payload: Option<OpaqueJson>,
    /// Human-readable error message when `status` is not 2xx.
    pub error: Option<String>,
}

/// Effective `[peers]` pairing options reported by a Station.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingOptionsSummary {
    /// Whether invitation links are accepted.
    pub invitation: bool,
    /// Whether the device flow is accepted.
    pub device: bool,
    /// Whether PIN pairing is turned on.
    pub pin: bool,
    /// Maximum attempts per shown PIN.
    pub pin_attempts: u32,
}

/// Metadata about an active shown PIN without the PIN secret itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairingPinSummary {
    /// Unix epoch seconds when the current shown PIN expires.
    pub expires: f64,
}

/// One pending PIN slot shown by a joining Station.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairingSlotSummary {
    /// Slot index used when submitting the PIN.
    pub slot: u8,
    /// Peer fingerprint of the joining Station.
    pub id: String,
    /// Observed remote socket address, if available.
    pub source: Option<String>,
    /// Unix epoch seconds when the slot expires.
    pub expires: f64,
}

/// Non-secret pairing state reported to operators and read-only assistants.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairingStatus {
    /// Station that produced this status.
    pub station_id: String,
    /// Whether `[station.peers] listen` is configured and active on this Station.
    pub listening: bool,
    /// This Station's peer fingerprint (`sha256:...`), when its listener is open.
    pub peer_id: Option<String>,
    /// Socket address the peer listener binds, when open.
    pub listen: Option<String>,
    /// Effective `[peers]` pairing switches.
    pub options: PairingOptionsSummary,
    /// Expiry of the currently shown PIN, if one is active (never includes the secret PIN).
    pub pin: Option<PairingPinSummary>,
    /// Active joiner-shown PIN slots waiting for entry.
    pub slots: Vec<PairingSlotSummary>,
    /// Reported weakenings on `[peers]`.
    #[serde(default)]
    pub peers_weakened: Vec<String>,
}

/// Newly shown pairing PIN returned directly to the operator who requested it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairingShownPin {
    /// Station holding the PIN.
    pub station_id: String,
    /// The secret PIN to enter at the joining Station.
    pub pin: String,
    /// Unix epoch seconds when the PIN expires.
    pub expires: f64,
    /// Attempts permitted for this PIN.
    pub pin_attempts: u32,
}

/// Newly created invitation link returned directly to the operator who requested it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairingInvitation {
    /// Inviting Station's id.
    pub station_id: String,
    /// Opaque invitation identifier (safe to log; not the secret).
    pub id: String,
    /// Full `ai6-join:` invitation link holding the secret.
    pub link: String,
    /// Maximum uses configured for the invitation.
    pub uses: u32,
    /// Normalized lifetime string.
    pub valid_for: String,
    /// Unix epoch seconds when the invitation expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<f64>,
}

/// Details of one pending or decided device-flow joiner shown before/after approval.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairingDevice {
    /// Responding Station's id.
    pub station_id: String,
    /// Joiner's peer fingerprint (`sha256:...`).
    pub id: String,
    /// Remote socket address observed on the TLS connection, if available.
    pub source: Option<String>,
    /// Unverified label claimed by the joiner itself.
    pub label: String,
    /// Unix epoch seconds when the code expires.
    pub expires: f64,
}

/// A PIN shown at this Station's desk: what `POST /internal/pairing/pin` answers, and the `pin`
/// of [`DeskStatus`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeskPin {
    /// The PIN to enter at the joining Station.
    pub pin: String,
    /// Unix epoch seconds when it expires.
    pub expires: f64,
}

/// What `GET /internal/pairing` answers `ai6 peer`: the pairing state of this Station, with the
/// shown PIN itself, which only a person at this Station may read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeskStatus {
    /// This Station's peer fingerprint.
    pub id: String,
    /// The socket address its peer listener binds.
    pub listen: String,
    /// The `[peers]` pairing switches in effect.
    pub options: PairingOptionsSummary,
    /// The PIN shown now, if one is.
    pub pin: Option<DeskPin>,
    /// The joiner-shown PIN slots waiting for entry.
    pub slots: Vec<PairingSlotSummary>,
}

/// A device-flow joiner as `GET`, approve and deny under `/internal/pairing/devices/{code}`
/// answer `ai6 peer`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeskDevice {
    /// The joiner's peer fingerprint.
    pub id: String,
    /// The remote address observed on the TLS connection, if available.
    pub source: Option<String>,
    /// The label the joiner claims for itself.
    pub label: String,
    /// Unix epoch seconds when the code expires.
    pub expires: f64,
}

impl From<&PairingDevice> for DeskDevice {
    fn from(device: &PairingDevice) -> Self {
        Self {
            id: device.id.clone(),
            source: device.source.clone(),
            label: device.label.clone(),
            expires: device.expires,
        }
    }
}

/// How an `/internal/pairing` route refuses a call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeskRefusal {
    /// Why.
    pub error: String,
}

/// Parses a human duration such as `90`, `30m`, `1h`, or `7d` into a `Duration`.
///
/// # Errors
///
/// `text` is not a positive integer with an optional `s`, `m`, `h` or `d` unit, or overflows `u64`.
pub fn parse_pairing_duration(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    let (digits, unit) = text.split_at(
        text.find(|character: char| !character.is_ascii_digit())
            .unwrap_or(text.len()),
    );
    let count: u64 = digits
        .parse()
        .map_err(|_| format!("{text:?} is not a time: write 90, 30m, 24h or 7d"))?;
    let seconds = match unit {
        "" | "s" => 1,
        "m" => 60,
        "h" => 60 * 60,
        "d" => 24 * 60 * 60,
        _ => return Err(format!("{text:?} is not a time: write 90, 30m, 24h or 7d")),
    };
    let total = count
        .checked_mul(seconds)
        .ok_or_else(|| format!("{text:?} is too long"))?;
    if total == 0 {
        return Err(format!("{text:?} must be longer than zero"));
    }
    Ok(Duration::from_secs(total))
}
