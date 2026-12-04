//! The body of a refusal.

use serde::{Deserialize, Serialize};

/// What the gateway says when it refuses: the reason, when it gives one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    /// The reason.
    #[serde(default)]
    pub error: Option<String>,
}
