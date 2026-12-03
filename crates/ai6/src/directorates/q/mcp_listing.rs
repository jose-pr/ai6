//! What is exchanged to list an MCP server's tools on request, and what a Station reports of the
//! overlays it holds. Neither carries a path or a secret value.

use serde::{Deserialize, Serialize};

/// A person's request, through Universal Exports, for one `[mcp.<name>]` server's tools.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct McpToolsRequest {
    /// Universal Exports' identity for the request.
    pub id: String,
    /// The server's name in `[mcp.<name>]`.
    pub server: String,
    /// The one Station asked; `None` lets any Station take it.
    #[serde(default)]
    pub station: Option<String>,
}

/// One tool a server offers, as the server described it: text written by whoever wrote the
/// server, so untrusted.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct McpTool {
    /// The tool's name.
    pub name: String,
    /// Its description, when the server gave one.
    #[serde(default)]
    pub description: Option<String>,
    /// The JSON Schema of its arguments, as the server sent it: a server's own document, carried
    /// whole and never interpreted here.
    #[serde(default)]
    pub input_schema: coqui_acp_api::jsonrpc::Carried,
}

/// The server's own name and version from its `initialize` answer.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct McpServerInfo {
    /// The name it gave itself.
    pub name: String,
    /// Its version, when it gave one.
    #[serde(default)]
    pub version: Option<String>,
}

/// A Station's answer to an [`McpToolsRequest`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct McpToolsAnswer {
    /// The server asked about.
    pub server: String,
    /// The Station that started it.
    pub station_id: String,
    /// When, as Unix seconds.
    pub at: f64,
    /// What the server called itself, when it got as far as `initialize`.
    #[serde(default)]
    pub server_info: Option<McpServerInfo>,
    /// Its tools, in the order it listed them.
    #[serde(default)]
    pub tools: Vec<McpTool>,
    /// Why no listing was made, or why it stopped part way: the server's own reason where it
    /// gave one.
    #[serde(default)]
    pub error: Option<String>,
}

/// One overlay in a Station's store, as reported at check-in under `overlays`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct OverlayReport {
    /// The `[overlay.<name>]` that names it.
    pub name: String,
    /// Its tree digest, `sha256:<hex>`.
    pub digest: String,
    /// The Git commit it was fetched at, when its source is Git and the Station knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The skills it offers.
    pub skills: Vec<String>,
    /// Whether it has a `bin/`.
    pub has_bin: bool,
    /// Whether it holds Python: `lib/python/`, `cmds/` or a setup script in Python.
    pub has_python: bool,
    /// When the Station last looked, as Unix seconds.
    pub at: f64,
}
