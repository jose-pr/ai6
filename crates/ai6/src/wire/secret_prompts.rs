//! The bodies of the secret-prompt routes of Universal Exports: how a device gets its certificate,
//! and how a person claims a Run's prompts, reads them and answers.
//!
//! The certificate a device is answered with is a `DeviceChain` of
//! `ai6::directorates::q::sealing`. What the Agent and the person say to each other is coqui-acp's
//! and is carried as an [`AcpMessage`]: the gateway and the Registry hold it as the JSON text it was
//! sent as, never read, and never as more than the schema and the ciphertext of a value.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

/// Why a text is not a JSON document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotJson;

impl fmt::Display for NotJson {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a JSON document")
    }
}

impl std::error::Error for NotJson {}

/// A JSON document this crate carries and does not read, kept as the text it arrived as.
macro_rules! opaque_json {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Box<RawValue>);

        impl $name {
            /// The document `text` holds, kept exactly as written.
            ///
            /// # Errors
            ///
            /// [`NotJson`] when `text` is no JSON document.
            pub fn from_text(text: impl Into<String>) -> Result<Self, NotJson> {
                RawValue::from_string(text.into()).map(Self).map_err(|_| NotJson)
            }

            /// The document as the JSON text it was written as.
            #[must_use]
            pub fn as_str(&self) -> &str {
                self.0.get()
            }

            /// Its length in bytes.
            #[must_use]
            pub fn len(&self) -> usize {
                self.0.get().len()
            }

            /// Whether it is empty, which no JSON document is.
            #[must_use]
            pub fn is_empty(&self) -> bool {
                self.0.get().is_empty()
            }
        }

        impl PartialEq for $name {
            fn eq(&self, other: &Self) -> bool {
                self.as_str() == other.as_str()
            }
        }

        impl Eq for $name {}

        /// Names its size and nothing it holds.
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({} bytes)"), self.len())
            }
        }
    };
}

opaque_json! {
    /// A message of coqui-acp's secret protocol: a request for a secret, the opening of a show, a
    /// delivery, or the answer to one. Nothing here reads it; it holds a schema and sealed
    /// ciphertext, never a value.
    AcpMessage
}

opaque_json! {
    /// A `DeviceChain` as JSON, for a build that has no sealing (`ai6ctl` links `ai6` with no
    /// features). `ClaimRequest::new` and `ClaimRequest::chain` convert where there is.
    DeviceChainDocument
}

opaque_json! {
    /// A `StationCertificate` as JSON: what a frontend checks a prompt's key against its root with.
    StationCertificateDocument
}

/// What `GET /v1/user/secret-prompts/device` answers: a nonce the device signs, once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceNonce {
    /// The nonce, hexadecimal. A person may hold several. The Registry keeps each, so any
    /// gateway sharing it takes it back with the first request that names it, whatever that answers.
    pub nonce: String,
    /// Seconds from now until it stops being accepted.
    pub expires_in: f64,
}

/// What `POST /v1/user/secret-prompts/device` takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceRequest {
    /// The nonce `GET` gave, which this request uses up: the person may hold several at once.
    pub nonce: String,
    /// The device's P-256 key: a SubjectPublicKeyInfo in unpadded base64url.
    pub device: String,
    /// The device's signature (64 bytes, `r` then `s`, unpadded base64url) over
    /// `ai6-device-proof-v1`, the nonce, the person, the `ed25519:` key text of the gateway that
    /// will certify the device and the device's own SubjectPublicKeyInfo, as
    /// `ai6::directorates::q::sealing::device_proof_message` writes them.
    pub proof: String,
}

/// What a prompt asks of the person.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptKind {
    /// The Agent asks for a secret: the person answers with it, sealed to the Station. Needs
    /// `secret.provide`.
    Request,
    /// The Agent shows the person a secret: the device answers with the key the value is sealed to.
    /// Needs `secret.reveal`.
    ShowOpen,
    /// The sealed value, delivered to the device that answered the opening. Needs `secret.reveal`
    /// when it is read and when it is answered.
    ShowDeliver,
}

impl PromptKind {
    /// The kind as the wire spells it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::ShowOpen => "show_open",
            Self::ShowDeliver => "show_deliver",
        }
    }

    /// The action the person needs on the Run's Operation to answer a prompt of this kind.
    #[must_use]
    pub fn action(self) -> &'static str {
        match self {
            Self::Request => "secret.provide",
            Self::ShowOpen | Self::ShowDeliver => "secret.reveal",
        }
    }
}

/// Why a claim ended.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimEnd {
    /// Another person or device took the Run over.
    TakenOver,
    /// The claimant, or a person with `access.manage`, released it.
    Released,
    /// The device certificate ran out, was revoked or no longer named the claimant.
    Expired,
    /// The claimant no longer held the action they claimed with.
    RightsLost,
}

impl ClaimEnd {
    /// The reason as the wire spells it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TakenOver => "taken_over",
            Self::Released => "released",
            Self::Expired => "expired",
            Self::RightsLost => "rights_lost",
        }
    }
}

/// What a claimant may do for a Run's prompts: the actions they held on its Operation when they
/// claimed, and at each read since.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capability {
    /// Holds `secret.provide`: may answer a request for a secret.
    pub request: bool,
    /// Holds `secret.reveal`: may be shown one.
    pub show: bool,
}

impl Capability {
    /// Whether a prompt of `kind` may be answered with this.
    #[must_use]
    pub fn allows(self, kind: PromptKind) -> bool {
        match kind {
            PromptKind::Request => self.request,
            PromptKind::ShowOpen | PromptKind::ShowDeliver => self.show,
        }
    }

    /// Whether it allows nothing.
    #[must_use]
    pub fn is_empty(self) -> bool {
        !self.request && !self.show
    }
}

/// What `POST /v1/user/runs/{run_id}/secret-prompts/claim` takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimRequest {
    /// The certificate chain of the device that will answer, as `POST
    /// /v1/user/secret-prompts/device` gave it. The claim is made for the signed-in person only
    /// when it names them.
    pub chain: DeviceChainDocument,
}

/// What `POST /v1/user/runs/{run_id}/secret-prompts/{request_id}/answer` takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerRequest {
    /// The answer, a coqui-acp message, kept as written.
    pub answer: AcpMessage,
    /// The claimant device's signature (64 bytes, `r` then `s`, unpadded base64url) over what
    /// `ai6::directorates::q::sealing::prompt_answer_message` writes for the Run, the request, the
    /// generation of the prompt and this answer's text.
    pub signature: String,
}

/// Who holds a Run's prompts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimView {
    /// Raised at every change of claimant, release and expiry; a Station opens a session on it.
    pub generation: u64,
    /// The claimant's person ID.
    pub person: String,
    /// The claimant device's identity (`sha256:` and hex of its key).
    pub device: String,
    /// When the claim was made, Unix seconds.
    pub since: f64,
    /// When the claimant last read the prompts, Unix seconds.
    pub seen: f64,
    /// When the device's certificate stops holding, Unix seconds.
    pub not_after: f64,
    /// What the claimant may answer.
    pub capability: Capability,
    /// Whether the signed-in person is the claimant.
    pub yours: bool,
}

/// How the claim a person held ended, told to that person at their next read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EndedView {
    /// Why.
    pub reason: ClaimEnd,
    /// Who ended it, when someone did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// When, Unix seconds.
    pub at: f64,
}

/// What an Agent asked for with no one to answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WantedView {
    /// When the Station wrote it, Unix seconds.
    pub at: f64,
    /// What the Agent asked, as the Station sent it.
    pub message: AcpMessage,
}

/// A prompt waiting for an answer, as the claimant reads it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromptView {
    /// The request's ID, unique within the Run.
    pub request_id: String,
    /// What it asks.
    pub kind: PromptKind,
    /// The Station that asked.
    pub station: String,
    /// The Station's certificate chain, for the device to check against the root it pins.
    pub certificate: StationCertificateDocument,
    /// The claim's generation it was posted under, which the answer's signature binds.
    pub generation: u64,
    /// The message, as the Station sent it.
    pub message: AcpMessage,
    /// When the Station posted it, Unix seconds.
    pub posted: f64,
    /// When it is no longer asked, Unix seconds.
    pub until: f64,
}

/// What `GET /v1/user/runs/{run_id}/secret-prompts` answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromptsView {
    /// The Run.
    pub run_id: String,
    /// Its Operation.
    pub operation: String,
    /// The claim's generation: 0 until the first claim.
    pub generation: u64,
    /// The claimant, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<ClaimView>,
    /// What the Agent asked while no one held the Run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wanted: Option<WantedView>,
    /// The claim this person held that ended, until they claim again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<EndedView>,
    /// How many prompts of the Run's Station wait, whoever reads.
    pub pending: usize,
    /// The prompts, for the claimant only; none for anyone else.
    pub prompts: Vec<PromptView>,
}

/// A Run an Agent waits on a person for, as `GET /v1/user/secret-prompts` lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WantedRun {
    /// The Run.
    pub run_id: String,
    /// Its Operation.
    pub operation: String,
    /// When the Station wrote it, Unix seconds.
    pub at: f64,
}

#[cfg(feature = "daemon")]
mod chains {
    use super::{ClaimRequest, DeviceChainDocument, StationCertificateDocument};
    use crate::directorates::q::sealing::{DeviceChain, StationCertificate};

    impl DeviceChainDocument {
        /// `chain` as the document a claim carries.
        #[must_use]
        pub fn of(chain: &DeviceChain) -> Self {
            Self::from_text(chain.to_json()).expect("a device chain is JSON")
        }

        /// The chain the document holds, or `None`.
        #[must_use]
        pub fn chain(&self) -> Option<DeviceChain> {
            DeviceChain::from_json(self.as_str())
        }
    }

    impl StationCertificateDocument {
        /// `certificate` as the document a prompt carries.
        #[must_use]
        pub fn of(certificate: &StationCertificate) -> Self {
            Self::from_text(certificate.to_json()).expect("a certificate is JSON")
        }

        /// The certificate the document holds, or `None`.
        #[must_use]
        pub fn certificate(&self) -> Option<StationCertificate> {
            StationCertificate::from_json(self.as_str())
        }
    }

    impl ClaimRequest {
        /// A claim for `chain`.
        #[must_use]
        pub fn new(chain: &DeviceChain) -> Self {
            Self {
                chain: DeviceChainDocument::of(chain),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_kept_exactly_as_written_and_never_shown() {
        let text = r#"{ "b":1,   "a":"hunter2-stand-in" }"#;
        let message = AcpMessage::from_text(text).unwrap();
        assert_eq!(message.as_str(), text);
        assert_eq!(serde_json::to_string(&message).unwrap(), text);
        let back: AcpMessage = serde_json::from_str(text).unwrap();
        assert_eq!(back, message);
        assert!(!format!("{message:?}").contains("hunter2"));
        assert!(AcpMessage::from_text("{not json").is_err());
    }

    #[test]
    fn a_kind_names_the_action_that_answers_it() {
        assert_eq!(PromptKind::Request.action(), "secret.provide");
        assert_eq!(PromptKind::ShowOpen.action(), "secret.reveal");
        assert_eq!(PromptKind::ShowDeliver.action(), "secret.reveal");
        let provide = Capability {
            request: true,
            show: false,
        };
        assert!(provide.allows(PromptKind::Request));
        assert!(!provide.allows(PromptKind::ShowDeliver));
        assert!(Capability::default().is_empty());
        assert_eq!(
            serde_json::to_string(&PromptKind::ShowDeliver).unwrap(),
            "\"show_deliver\""
        );
    }
}
