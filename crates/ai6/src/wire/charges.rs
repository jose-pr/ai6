//! What the gateway answers to a person's request on a charge.

use serde::{Deserialize, Serialize};

/// The part of a charge's view that acknowledging reads: which charge it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChargeScope {
    /// The charge's scope.
    pub scope: String,
}

/// What came of a wake or restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeState {
    /// The Station that runs it takes it at its next check-in.
    Requested,
    /// One already waits, and answers this one.
    Pending,
    /// A turn is under way, and no second one was asked for.
    Running,
}

/// What a person's "run now" or restart came to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WakeAnswer {
    /// The charge's scope.
    pub scope: String,
    /// How it came out.
    pub state: WakeState,
    /// The ID of the wake that waits, for `requested` and `pending`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<String>,
    /// When the turn under way began, as Unix seconds, for `running`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_since: Option<f64>,
    /// Whether a Station holds the charge now: with none, the wake waits for one to claim it.
    pub held: bool,
}

impl WakeState {
    /// The wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::Pending => "pending",
            Self::Running => "running",
        }
    }
}
