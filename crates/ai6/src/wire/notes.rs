//! The small bodies an operator's action sends: a reason, a note, a line to say. Universal
//! Exports reads them and `ai6ctl` writes them, each declared once.

use serde::{Deserialize, Serialize};

/// Why a Mission is settled or a quarantine lifted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reason {
    /// The reason, as the person typed it.
    pub reason: String,
}

/// What a request is sent back to the Agent to change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    /// What the Agent is to change before it asks again.
    pub note: String,
}

/// Why a queued or held Mission is withdrawn, for the record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WithdrawNote {
    /// The note; written as `null` when there is none.
    #[serde(default)]
    pub note: Option<String>,
}

/// What a person says to an Agent about a waiting request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Say {
    /// The message.
    pub text: String,
}
