//! Personal API key requests and replies.

use serde::{Deserialize, Serialize};

use crate::ApiKeyRecord;

/// A request for a new personal key.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateKey {
    /// The name to show when listing keys.
    pub name: String,
    /// The actions and resources this key is allowed to act on.
    pub scopes: Vec<String>,
    /// Seconds the key lives. Absent takes the gateway's default. Zero never expires.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<f64>,
}

/// A new key and its secret, which is shown only at creation.
#[derive(Serialize, Deserialize)]
pub struct CreatedKey {
    /// The new key's record.
    pub key: KeyView,
    /// The bearer credential.
    pub secret: String,
}

/// One personal key as the gateway lists it.
#[derive(Serialize, Deserialize)]
pub struct KeyView {
    /// The key's ID.
    pub id: String,
    /// The name given at creation.
    pub name: String,
    /// The actions and resources this key is allowed to act on.
    pub scopes: Vec<String>,
    /// Creation time, in Unix seconds.
    pub created_at: f64,
    /// Expiry time, in Unix seconds, for a key that expires.
    pub expires_at: Option<f64>,
    /// Most recent use, in Unix seconds.
    pub last_used_at: Option<f64>,
    /// The ID of its owner.
    pub owner_id: String,
    /// The name of its owner.
    pub owner_name: String,
}

impl From<ApiKeyRecord> for KeyView {
    fn from(record: ApiKeyRecord) -> Self {
        Self {
            id: record.id,
            name: record.name,
            scopes: record.scopes,
            created_at: record.created_at,
            expires_at: record.expires_at,
            last_used_at: record.last_used_at,
            owner_id: record.owner,
            owner_name: record.owner_name,
        }
    }
}
