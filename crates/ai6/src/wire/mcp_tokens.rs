//! The bodies of `POST /v1/user/assistant/mcp-tokens`: the token a page hands an agent it speaks
//! to itself, so the agent reaches Moneypenny's MCP as the person and only as that conversation.

use serde::{Deserialize, Serialize};

/// Asks for a token bound to one conversation of the caller's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpTokenRequest {
    /// The conversation the token serves. It must be the caller's own.
    pub conversation: String,
}

/// A conversation-bound MCP token, shown once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpToken {
    /// Names the token for `DELETE /v1/user/assistant/mcp-tokens/{id}`; it opens nothing itself.
    pub id: String,
    /// The bearer an agent presents to `url`; never the person's sign-in.
    pub token: String,
    /// When the token stops being accepted, Unix seconds.
    pub expires_at: f64,
    /// Moneypenny's MCP endpoint, for the agent's `http` server entry.
    pub url: String,
}

/// What a revoke did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpTokenRevoked {
    /// The token that was withdrawn.
    pub id: String,
}
