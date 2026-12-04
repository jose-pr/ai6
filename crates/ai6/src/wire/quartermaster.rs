//! The overlay and MCP server records a loadout issues, and what each Station holds of the
//! overlays, as Universal Exports lists them.

use serde::{Deserialize, Serialize};

use crate::OverlayReport;

/// `GET /v1/user/roster/{kind}`: the records of one kind, each with its definition as `D`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RosterListing<D> {
    /// The records, by key.
    pub records: Vec<RosterListed<D>>,
}

/// One record of a [`RosterListing`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RosterListed<D> {
    /// The record's key.
    pub key: String,
    /// The keys of the record's table.
    pub definition: D,
}

/// The keys of an `[overlay.<name>]` table. A key the record does not set is absent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OverlayDefinition {
    /// Where the overlay is fetched from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// A directory on the Station.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The digest the overlay must have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    /// The digest at which its hooks may run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks: Option<String>,
    /// The `[secret.<name>]` names its source is fetched with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<Vec<String>>,
    /// Whether what it issues stays off routes whose source may train on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private: Option<bool>,
}

/// The keys of an `[mcp.<name>]` table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct McpDefinition {
    /// The program and its arguments.
    #[serde(default)]
    pub command: Vec<String>,
    /// Tools of the server a Run may not call.
    #[serde(default)]
    pub deny: Vec<String>,
}

/// What one Station reported of its overlay store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StationOverlays {
    /// The Station.
    pub station: String,
    /// Its overlays.
    pub overlays: Vec<OverlayReport>,
}

/// `GET /v1/user/overlays`: what each Station reported at its last check-in; a Station that
/// reports none is not listed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OverlaysHeld {
    /// The Stations, by name.
    pub stations: Vec<StationOverlays>,
}

/// The body of `POST /v1/user/mcp/{name}/tools`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpToolsAsk {
    /// The one Station to ask; any Station that can takes it otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub station_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_overlay_definition_keeps_what_the_record_sets() {
        let definition: OverlayDefinition = serde_json::from_str(
            r#"{"source":"git+https://example.invalid/t.git","pin":"sha256:ab","private":false}"#,
        )
        .unwrap();
        assert_eq!(definition.pin.as_deref(), Some("sha256:ab"));
        assert_eq!(definition.private, Some(false));
        assert_eq!(definition.path, None);
        assert_eq!(
            serde_json::to_string(&definition).unwrap(),
            r#"{"source":"git+https://example.invalid/t.git","pin":"sha256:ab","private":false}"#
        );
    }

    #[test]
    fn a_tools_request_names_a_station_or_nothing() {
        assert_eq!(
            serde_json::to_string(&McpToolsAsk::default()).unwrap(),
            "{}"
        );
        assert_eq!(
            serde_json::to_string(&McpToolsAsk {
                station_id: Some("hq".to_owned())
            })
            .unwrap(),
            r#"{"station_id":"hq"}"#
        );
        assert!(serde_json::from_str::<McpToolsAsk>(r#"{"station":"hq"}"#).is_err());
    }
}
