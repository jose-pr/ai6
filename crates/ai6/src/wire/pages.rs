//! What a person sends about a page of theirs and the parts of the gateway's answers a client
//! reads.

use serde::{Deserialize, Serialize};

/// The body of `POST /v1/user/pages/{id}/open`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct OpenRequest {
    /// The network the page may reach: `none` or `own`.
    pub network: Option<String>,
    /// `false` for the plain address, for a browser that already holds the page cookie.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handoff: Option<bool>,
}

/// The body of `POST /v1/user/pages/{id}/remember`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RememberRequest {
    /// Keep the page past its expiry.
    pub remember: bool,
}

/// The body of `PUT /v1/user/pages/{id}/shares`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharesRequest {
    /// Whom the page is shared with, in place of whom it was.
    pub subjects: Vec<String>,
}

/// The body of `PUT /v1/user/pages/{id}/public`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicRequest {
    /// Whether the page has a public link.
    pub on: bool,
}

/// One page of the list a person reads.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PageRow {
    /// The page's ID.
    pub id: String,
    /// What it holds.
    pub kind: Option<String>,
    /// Its size.
    #[serde(default)]
    pub bytes: u64,
    /// When it expires, as Unix seconds; none for a remembered page.
    #[serde(default)]
    pub expires_at: Option<f64>,
    /// Its title.
    pub title: Option<String>,
    /// Who shared it, for a page that is not the person's own.
    #[serde(default)]
    pub shared_by: Option<String>,
}

/// Where a page opens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageLink {
    /// The address.
    pub url: String,
    /// When the link ends, as Unix seconds.
    #[serde(default)]
    pub expires_at: Option<f64>,
}

/// A page's shares after a change.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PageShares {
    /// Whom it is shared with.
    pub shares: Vec<String>,
}

/// A page's public link after a change.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PagePublic {
    /// The public address, when it has one.
    #[serde(default)]
    pub public_url: Option<String>,
}
