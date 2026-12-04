//! What the pool board shows beside an account and what a person sends about its login.

use serde::{Deserialize, Serialize};

/// The body of an add-Station request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddStation {
    /// The Station to seal the login to.
    pub station: String,
}

/// One Run using an account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardClaim {
    /// The Station running it.
    pub station_id: String,
    /// Its Mission.
    pub mission_id: String,
    /// Since when, as Unix seconds.
    pub since: f64,
}

/// A change to a login waiting for a Station that holds it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardLoginRequest {
    /// `add_station`, `remove_station` or `sign_out_and_forget`.
    pub action: String,
    /// The Station it is about, for the first two.
    pub station: Option<String>,
    /// Who asked.
    pub by: String,
    /// When, as Unix seconds.
    pub at: f64,
}
