//! What the gateway answers a Station that asks which certificate it took the Station's proof
//! to be.

use serde::{Deserialize, Serialize};

/// The Station and certificate serial a verified proof names, from `GET /v1/station/credential`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialAnswer {
    /// The Station the certificate names.
    pub station_id: String,
    /// The certificate's serial number.
    pub serial: u64,
}
