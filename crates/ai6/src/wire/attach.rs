//! Operator input to a Run attachment through Universal Exports.

use serde::{Deserialize, Serialize};

/// What to attach to when the operator names a Mission.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentMission {
    /// The Operation owning the Mission.
    pub operation: String,
    /// The Mission UID or handle.
    pub mission: String,
}

/// One message a client sends to a Run attachment.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AttachmentInput {
    /// Open an attachment and optionally replay after a sequence number.
    Hello {
        /// The operator's bearer credential.
        token: String,
        /// The charge scope when attaching to a charge.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        charge: Option<String>,
        /// The Mission when attaching to a Mission.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mission: Option<AttachmentMission>,
        /// Replay frames after this sequence, when given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<u64>,
    },
    /// Type a prompt into the Run.
    Prompt {
        /// The operator's prompt.
        text: String,
    },
    /// Answer a pending permission request.
    Answer {
        /// The pending request number.
        request: u64,
        /// The option the operator selected.
        option: String,
    },
    /// Interrupt the Run's current turn.
    Interrupt {},
    /// Leave the attachment.
    Detach {},
}

impl std::fmt::Debug for AttachmentInput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Hello { .. } => "Hello",
            Self::Prompt { .. } => "Prompt",
            Self::Answer { .. } => "Answer",
            Self::Interrupt {} => "Interrupt",
            Self::Detach {} => "Detach",
        })
    }
}
