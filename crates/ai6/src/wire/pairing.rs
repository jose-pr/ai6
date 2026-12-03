//! The bodies an operator's pairing requests send to Universal Exports.

use serde::{Deserialize, Serialize};

/// Mint an invitation link on a Station.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InviteBody {
    /// The Station, when not named in the query.
    pub station_id: Option<String>,
    /// Uses before it expires.
    pub uses: Option<u32>,
    /// Lifetime, such as `30m` or `7d`.
    pub valid_for: Option<String>,
    /// What the operator calls it.
    pub label: Option<String>,
    /// The address hint placed in the link.
    pub address: Option<String>,
}

/// A PIN read from a joining Station, for a waiting slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitBody {
    /// The Station, when not named in the query.
    #[serde(default)]
    pub station_id: Option<String>,
    /// The slot the joining Station shows, when there is more than one.
    #[serde(default)]
    pub slot: Option<u8>,
    /// The PIN.
    pub pin: String,
}

/// A device-flow joiner, named by the code its Station shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceBody {
    /// The Station, when not named in the query.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub station_id: Option<String>,
    /// The user code.
    pub code: String,
}

/// Approval of a device-flow joiner, bound to the peer the operator inspected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApproveBody {
    /// The Station, when not named in the query.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub station_id: Option<String>,
    /// The user code.
    pub code: String,
    /// The peer ID inspected, so another joiner cannot be approved by this code.
    pub expected_peer_id: String,
}
