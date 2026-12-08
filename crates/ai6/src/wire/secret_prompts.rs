//! The bodies of the secret-prompt routes of Universal Exports: how a device gets its certificate.
//! The certificate it answers with is a `DeviceChain` of `ai6::directorates::q::sealing`.

use serde::{Deserialize, Serialize};

/// What `GET /v1/user/secret-prompts/device` answers: the nonce the device signs, once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceNonce {
    /// The nonce, hexadecimal. The gateway keeps one for a person and takes it back with the
    /// first request that follows, whatever that answers.
    pub nonce: String,
    /// Seconds from now until it stops being accepted.
    pub expires_in: f64,
}

/// What `POST /v1/user/secret-prompts/device` takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceRequest {
    /// The device's P-256 key: a SubjectPublicKeyInfo in unpadded base64url.
    pub device: String,
    /// The device's signature (64 bytes, `r` then `s`, unpadded base64url) over
    /// `ai6-device-proof-v1`, the nonce and the person, as
    /// `ai6::directorates::q::sealing::device_proof_message` writes them.
    pub proof: String,
}
