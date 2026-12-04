//! What a person sends to hold an Agent's clearance down.

use serde::{Deserialize, Serialize};

/// The body of `PUT .../agents/{agent}/clearance`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LowerClearance {
    /// `desk`, `field` or `00`: the most the Agent may work at.
    pub clearance: String,
    /// Why, 1 to 512 characters.
    pub reason: String,
    /// Seconds it lasts; until removed when omitted.
    pub expires_in_secs: Option<u64>,
}
