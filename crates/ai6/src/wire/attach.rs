//! Operator input to a Run attachment through Universal Exports.

use serde::{Deserialize, Serialize};

use crate::directorates::section_00::hub::{HubFrame, RunTarget};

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

/// One message the gateway sends a client of a Run attachment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AttachmentOutput {
    /// The hello was accepted: the connection's client ID and the Run attached to.
    Attached {
        /// The gateway's name for this connection.
        client: String,
        /// The Run.
        target: RunTarget,
    },
    /// The Station took a prompt of this connection.
    Accepted {
        /// The prompt's number among those of this connection.
        id: u64,
    },
    /// One thing the Run showed.
    Frame {
        /// The frame, in the Run's history.
        frame: HubFrame,
    },
    /// A request was refused, or the attachment is ending.
    Error {
        /// A short word for the reason.
        code: String,
        /// The reason, for a person.
        message: String,
        /// The prompt it refuses, when it refuses one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_gateway_sends_reads_back() {
        for text in [
            r#"{"type":"attached","client":"c1-ab","target":{"kind":"mission","operation":"G","mission":"m-1"}}"#,
            r#"{"type":"accepted","id":3}"#,
            r#"{"type":"error","code":"gone","message":"dropped"}"#,
            r#"{"type":"error","code":"refused","message":"no","id":4}"#,
            r#"{"type":"frame","frame":{"seq":2,"at":1.5,"kind":"closed","data":{"reason":"done"}}}"#,
        ] {
            let message: AttachmentOutput = serde_json::from_str(text).unwrap();
            assert_eq!(serde_json::to_string(&message).unwrap(), text);
        }
    }
}
