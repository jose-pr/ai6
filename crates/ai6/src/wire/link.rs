//! The messages of the link a Station holds open to Universal Exports.
//!
//! One link per Station, proved by the key the Station enrolled. `diptel/1` carries what a Run
//! publishes, numbered as the HTTP routes number it, so a Station that falls back to HTTP, or
//! reconnects, replays the same events and the gateway tells a repeat by the same answers.
//! `a2a/1` carries what the gateway asks of the Station: each order is an A2A message to the
//! Station's agent and each answer is the task it ends in. Nothing on the link is built from an
//! untyped value.

use ai6_diptel::station::{ControlReport, LifecycleReport, RunRegistered};
use serde::{Deserialize, Serialize};

use super::RunRegistration;

/// The link stream token a Station opens to publish Runs.
pub const DIPTEL: &str = "diptel/1";

/// The route a Station enrols its link key on (`POST`, under `/v1/station/`, so it is proved as
/// every Station route is), relative to the gateway's origin.
pub const ENROLMENT_PATH: &str = "v1/station/link";

/// The route the link itself is a WebSocket on, relative to the gateway's origin. It carries its
/// own proof, so it is outside `/v1/station/`.
pub const LINK_PATH: &str = "v1/links/station";

/// The media type of the raw part that carries a guatiao frame in an order.
pub const FRAME_MEDIA_TYPE: &str = "application/vnd.ai6.guatiao";

/// What a Station says to enrol its link key: `peer` is the key's ID, `sha256:` and hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enrolment {
    /// The Station the key is for.
    pub station: String,
    /// The link key's peer ID.
    pub peer: String,
}

/// What the gateway answers an enrolment: whom to dial and whom to expect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    /// The gateway's link key, which the Station pins: the proof alone says who answers.
    pub peer: String,
    /// The path of the link, relative to the origin enrolled at.
    pub path: String,
    /// The longest message the link carries.
    pub max_message: usize,
}

/// The first sealed message of a link: which Station this is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    /// The Station. The gateway checks it against the key that proved the link.
    pub station: String,
    /// Whether this is the first link of this Station process: what the gateway handed it before
    /// and never heard about is handed to it again.
    pub fresh: bool,
}

/// The gateway's answer to a [`Hello`] it accepts; a gateway that refuses closes the link instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Welcome {
    /// The longest message the link carries.
    pub max_message: usize,
}

/// What a Station publishes on a `diptel/1` stream, one request at a time. A terminal event's
/// bytes follow the request header (see [`frame`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Publish {
    /// Registers a Run, as `POST /v1/station/runs` does.
    Register(Box<RunRegistration>),
    /// A lifecycle event, as `POST /v1/station/runs/{run_id}/lifecycle/{sequence}` does.
    Lifecycle {
        /// The Run.
        run_id: String,
        /// The event's sequence.
        sequence: u64,
        /// The state.
        report: LifecycleReport,
    },
    /// Terminal output, as `POST /v1/station/runs/{run_id}/terminal/{sequence}` does; the bytes
    /// are the payload.
    Terminal {
        /// The Run.
        run_id: String,
        /// The event's sequence.
        sequence: u64,
    },
}

/// The gateway's answer to one [`Publish`]. `status` is the status the HTTP route answers, so a
/// Station reads both paths one way: 201 or 202 took it, 404 the Run is unknown, 409 a sequence
/// at or past this one is held, 413 it is too large.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    /// The status the route would answer.
    pub status: u16,
    /// What a registration answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registered: Option<RunRegistered>,
}

/// What the gateway orders a Station on `a2a/1`. The message that carries an order has the
/// order as a data part and, for a guatiao frame, the frame as a raw part of
/// [`FRAME_MEDIA_TYPE`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "order", rename_all = "snake_case", deny_unknown_fields)]
pub enum Order {
    /// An operator's control for a Mission; the raw part is its control frame.
    Control,
    /// Terminal input for a Run; the raw part is its input frame.
    Input {
        /// The Operation that owns the Mission.
        operation_id: String,
        /// The Mission.
        mission_id: String,
        /// The Run.
        run_id: String,
    },
}

/// How a Station answers an [`Order`]: the data part of the status message of the task the order
/// became.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "done", rename_all = "snake_case", deny_unknown_fields)]
pub enum Done {
    /// What the Station did with a control.
    Control(ControlReport),
    /// An input the Station handed to its Run, or had no Run for.
    Input {
        /// Whether a terminal of the Station took it.
        taken: bool,
    },
}

/// Bytes a header length takes in a [`frame`].
const LENGTH: usize = 4;

/// One message of a `diptel/1` stream: `header` as JSON behind its length, then `payload`.
///
/// # Errors
///
/// The header cannot be written as JSON.
pub fn frame<T: Serialize>(header: &T, payload: &[u8]) -> Result<Vec<u8>, serde_json::Error> {
    let header = serde_json::to_vec(header)?;
    let mut message = Vec::with_capacity(LENGTH + header.len() + payload.len());
    message.extend_from_slice(
        &u32::try_from(header.len())
            .unwrap_or(u32::MAX)
            .to_be_bytes(),
    );
    message.extend_from_slice(&header);
    message.extend_from_slice(payload);
    Ok(message)
}

/// The header and payload of a message [`frame`] made; `None` when it is not one.
#[must_use]
pub fn unframe<'a, T: for<'de> Deserialize<'de>>(message: &'a [u8]) -> Option<(T, &'a [u8])> {
    let (length, rest) = message.split_first_chunk::<LENGTH>()?;
    let length = usize::try_from(u32::from_be_bytes(*length)).ok()?;
    let header = rest.get(..length)?;
    Some((serde_json::from_slice(header).ok()?, &rest[length..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_framed_message_gives_back_its_header_and_its_bytes() {
        let header = Publish::Terminal {
            run_id: "run-1".to_owned(),
            sequence: 7,
        };
        let message = frame(&header, b"\x00output\xff").unwrap();
        let (read, payload): (Publish, _) = unframe(&message).unwrap();
        assert_eq!(read, header);
        assert_eq!(payload, b"\x00output\xff");
    }

    #[test]
    fn a_message_that_is_not_a_frame_is_not_read() {
        assert!(unframe::<Publish>(b"").is_none());
        assert!(unframe::<Publish>(&[0, 0, 0, 9, b'{']).is_none());
        assert!(unframe::<Publish>(&[0, 0, 0, 2, b'{', b'}']).is_none());
    }

    #[test]
    fn an_order_and_its_answer_keep_their_spelling() {
        let order = Order::Input {
            operation_id: "G".to_owned(),
            mission_id: "m".to_owned(),
            run_id: "r".to_owned(),
        };
        assert_eq!(
            serde_json::to_string(&order).unwrap(),
            r#"{"order":"input","operation_id":"G","mission_id":"m","run_id":"r"}"#
        );
        assert_eq!(
            serde_json::to_string(&Done::Input { taken: true }).unwrap(),
            r#"{"done":"input","taken":true}"#
        );
    }
}
