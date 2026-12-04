//! What the gateway answers about quarantines.

use serde::{Deserialize, Serialize};

use crate::Quarantine;

/// What a lift came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lifted {
    /// The Missions this Station-independent record held that return to their queues at the
    /// Stations' next pass.
    pub missions: usize,
}

/// A quarantine record with the Missions it holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeldQuarantine {
    /// The quarantine.
    #[serde(flatten)]
    pub record: Quarantine,
    /// The Missions of the Agent that are held, by Mission ID.
    pub missions: Vec<String>,
}
