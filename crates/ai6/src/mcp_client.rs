// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What AI6 says when it is a client of an MCP server, as structs: the `initialize` parameters
//! and the part of its answer AI6 reads, and the `tools/list` parameters. The envelope and the
//! tool types are `coqui_acp_api`'s.

use coqui_acp_api::jsonrpc::Carried;
use serde::{Deserialize, Serialize};

/// What the client calls itself in `initialize`.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClientInfo<'a> {
    pub(crate) name: &'a str,
    pub(crate) version: &'a str,
}

/// The capabilities a client declares: none, written as an empty object.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NoCapabilities {}

/// The parameters of `initialize`.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InitializeParams<'a> {
    #[serde(rename = "protocolVersion")]
    pub(crate) protocol_version: &'a str,
    pub(crate) capabilities: NoCapabilities,
    #[serde(rename = "clientInfo")]
    pub(crate) client_info: ClientInfo<'a>,
}

impl<'a> InitializeParams<'a> {
    /// The parameters of a client `name` at `version` asking for protocol revision `protocol_version`.
    pub(crate) const fn new(protocol_version: &'a str, name: &'a str, version: &'a str) -> Self {
        Self {
            protocol_version,
            capabilities: NoCapabilities {},
            client_info: ClientInfo { name, version },
        }
    }
}

/// What AI6 reads of an `initialize` answer: the revision the server chose and who it says it is.
#[derive(Deserialize, Debug, Default)]
pub(crate) struct InitializeResult {
    #[serde(rename = "protocolVersion", default)]
    pub(crate) protocol_version: Option<String>,
    /// Read into [`ServerIdentity`] apart, so a server that words it another way is still listed.
    #[serde(rename = "serverInfo", default)]
    pub(crate) server_info: Option<Carried>,
}

/// A server's name and version as it gives them in `serverInfo`.
#[derive(guatiao::FromValue, Debug, PartialEq, Eq)]
pub(crate) struct ServerIdentity {
    pub(crate) name: String,
    pub(crate) version: Option<String>,
}

/// The parameters of `tools/list`: where the page starts.
#[derive(Serialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ListParams<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<&'a str>,
}

/// The parameters of `tools/call`: the tool and the struct of its arguments.
#[derive(Serialize, Debug, Clone, Copy)]
pub(crate) struct CallParams<'a, A: Serialize> {
    pub(crate) name: &'a str,
    pub(crate) arguments: &'a A,
}

/// The answer to a ping, `{}`.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pong {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_says_who_it_is_and_asks_for_no_capability() {
        let params = InitializeParams::new("2025-06-18", "ai6", "1.2.3");
        assert_eq!(
            serde_json::to_string(&params).unwrap(),
            r#"{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"ai6","version":"1.2.3"}}"#
        );
        assert_eq!(serde_json::to_string(&ListParams::default()).unwrap(), "{}");
        assert_eq!(
            serde_json::to_string(&ListParams { cursor: Some("p2") }).unwrap(),
            r#"{"cursor":"p2"}"#
        );
    }

    #[test]
    fn a_server_that_words_its_identity_otherwise_is_still_read() {
        let result: InitializeResult = serde_json::from_str(
            r#"{"protocolVersion":"2025-03-26","serverInfo":{"title":"x"},"capabilities":{}}"#,
        )
        .unwrap();
        assert_eq!(result.protocol_version.as_deref(), Some("2025-03-26"));
        let identity = result.server_info.unwrap().read::<ServerIdentity>();
        assert!(identity.is_err());
        let named: InitializeResult =
            serde_json::from_str(r#"{"serverInfo":{"name":"s","version":"1","title":"x"}}"#)
                .unwrap();
        assert_eq!(
            named.server_info.unwrap().read::<ServerIdentity>().unwrap(),
            ServerIdentity {
                name: "s".to_owned(),
                version: Some("1".to_owned())
            }
        );
    }
}
