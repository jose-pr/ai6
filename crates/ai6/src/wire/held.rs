//! What a person sends to refuse a held brief.

use serde::{Deserialize, Serialize};

/// The body of `POST .../held-briefs/{key}/refuse`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefuseRequest {
    /// Why, for the record; never sent to the Source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
