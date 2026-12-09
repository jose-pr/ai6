//! The bodies of the secret-prompt routes of Universal Exports: how a device gets its certificate.
//! The certificate it answers with is a `DeviceChain` of `ai6::directorates::q::sealing`.

use serde::{Deserialize, Serialize};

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
