// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The check-in keys whose values use AI6's own types.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::directorates::q::mcp_listing::OverlayReport;
use crate::directorates::section_00::agent::StartOptions;
use crate::providers::{FoundLibrary, ProviderEntry};
use crate::station::settings_status::SettingsNotice;
use crate::{AgentRole, ConfigStatus, Degradation, OperationPolicy, RouteRef, StationReport};

use super::BoardQueueEntry;

type Info = BTreeMap<String, Value>;

/// An Agent's effective and configured clearance in an Operation, with its aliases.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentClearance {
    /// The level the Agent works at.
    pub clearance: Option<String>,
    /// The level its roster sets.
    pub configured: Option<String>,
    /// Its other names in this Operation.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Whether its grant could not be read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unreadable: bool,
}

/// A Mission that failed before any harness started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedStart {
    /// The Mission's ID.
    pub mission_id: String,
    /// The Operation that owns the Mission.
    pub operation_id: String,
    /// The Agent assigned when it failed.
    pub agent: Option<String>,
    /// Why it failed.
    pub reason: Option<String>,
}

/// What one account or route may use, as its handler said: a model look's report.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelFound {
    /// `pool/account`, or `agent/handler/model` for a route that draws from no pool.
    pub source: String,
    /// The pool, for an account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    /// The account, for an account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The Agent, for a route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The route, for a route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<RouteRef>,
    /// The handler asked.
    pub handler: String,
    /// Tokens one request to the route may hold, when the route has a cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_cap: Option<u64>,
    /// What it said.
    pub options: StartOptions,
    /// When, as Unix seconds.
    pub at: f64,
}

macro_rules! check_in {
    ($(
        $(#[$meta:meta])*
        $field:ident: $ty:ty => $reader:ident
    ),+ $(,)?) => {
        /// A Station's shared check-in, including the keys that carry AI6 records.
        #[derive(Debug, Clone, Default, PartialEq, Serialize)]
        pub struct CheckIn {
            /// The protocol-only keys, which also build without AI6.
            #[serde(flatten)]
            pub common: ai6_diptel::station::CheckIn,
            $(
                $(#[$meta])*
                pub $field: $ty,
            )+
        }

        impl CheckIn {
            /// Read each field independently, so an unreadable key leaves the others visible.
            pub fn read(info: &Info) -> Self {
                Self {
                    common: ai6_diptel::station::CheckIn::read(info),
                    $($field: Self::$field(info),)+
                }
            }

            $(
                #[doc = concat!("Read the ", stringify!($field), " key without decoding other keys.")]
                pub fn $field(info: &Info) -> $ty {
                    $reader(info.get(stringify!($field)))
                }
            )+
        }
    };
}

check_in! {
    /// The global role catalog, absent when it exceeded the check-in budget.
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_roles: Option<Vec<AgentRole>> => list,
    /// Each posted Agent's clearance by Operation and codename.
    agent_clearances: BTreeMap<String, BTreeMap<String, AgentClearance>> => field,
    /// What each account and route may start with, as its handler said.
    models: Vec<ModelFound> => entries,
    /// Overlays the Station last reported, absent if it did not report them.
    #[serde(skip_serializing_if = "Option::is_none")]
    overlays: Option<Vec<OverlayReport>> => list,
    /// Providers loaded by the Station, with their configuration schemas and forms.
    providers: Vec<ProviderEntry> => field,
    /// Libraries the Station found and left unloaded.
    found_libraries: Vec<FoundLibrary> => field,
    /// Missions waiting to start or resume.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    queue: Vec<BoardQueueEntry> => entries,
    /// Missions that failed before their first Run.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    failed_starts: Vec<FailedStart> => entries,
    /// The Station's configuration status.
    #[serde(skip_serializing_if = "Option::is_none")]
    config: Option<ConfigStatus> => field,
    /// The latest report filed in the Station's logbook.
    #[serde(skip_serializing_if = "Option::is_none")]
    head_of_station: Option<StationReport> => field,
    /// What keeps the Station from being whole.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    degraded: Vec<Degradation> => field,
    /// The Station's effective settings and fallbacks.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    settings_status: Vec<SettingsNotice> => field,
    /// The placement and operating policies, absent when they exceeded the check-in budget.
    #[serde(skip_serializing_if = "Option::is_none")]
    operation_policies: Option<BTreeMap<String, OperationPolicy>> => policies,
}

impl CheckIn {
    /// Read the named Operation's policy independently of other Operations' policies.
    pub fn operation_policy(info: &Info, operation: &str) -> Option<OperationPolicy> {
        Self::operation_policies(info)?.remove(operation)
    }

    /// Write the check-in's keys into its Registry record.
    pub fn write_to(&self, info: &mut Info) {
        if let Ok(Value::Object(keys)) = serde_json::to_value(self) {
            info.extend(keys);
        }
    }
}

fn field<T: DeserializeOwned + Default>(value: Option<&Value>) -> T {
    value
        .and_then(|value| T::deserialize(value).ok())
        .unwrap_or_default()
}

fn list<T: DeserializeOwned>(value: Option<&Value>) -> Option<Vec<T>> {
    Some(
        value?
            .as_array()?
            .iter()
            .filter_map(|entry| T::deserialize(entry).ok())
            .collect(),
    )
}

fn entries<T: DeserializeOwned>(value: Option<&Value>) -> Vec<T> {
    list(value).unwrap_or_default()
}

fn policies(value: Option<&Value>) -> Option<BTreeMap<String, OperationPolicy>> {
    Some(
        value?
            .as_object()?
            .iter()
            .filter_map(|(operation, policy)| {
                Some((
                    operation.clone(),
                    OperationPolicy::deserialize(policy).ok()?,
                ))
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_in_keeps_the_wire_older_peers_read() {
        let legacy: Info = serde_json::from_str(
            r#"{
                "host": "h", "roles": ["execution"], "capacity": 2, "running": 1,
                "labels": {}, "operations": ["G"], "runnable_operations": ["G"],
                "operation_names": {},
                "agent_roles": [{"id": "case", "purpose": "work", "policy": "report"}],
                "agent_clearances": {"G": {
                    "007": {"clearance": "desk", "configured": "field", "aliases": ["Bond"], "unreadable": true},
                    "008": {"clearance": "field", "configured": "field", "aliases": []}
                }},
                "models": [{"source": "team/a", "pool": "team", "account": "a", "handler": "codex", "at": 2.0,
                    "options": {
                        "models": {"state": "known", "value": [{"id": "m", "name": null, "description": null, "efforts": ["low"]}]},
                        "efforts": {"state": "unknown", "reason": "not said"},
                        "modes": {"state": "not_supported"},
                        "config": {"state": "not_supported"},
                        "sessions": {"state": "not_supported"}
                    }}],
                "overlays": [{"name": "tools", "digest": "sha256:tree", "skills": ["check"],
                              "has_bin": true, "has_python": false, "at": 3.0}],
                "providers": [{"id": "pipe", "name": "Pipe", "version": "1", "kinds": ["terminal"],
                                "schema": {"type": "object"}, "digest": "sha256:schema"}],
                "found_libraries": [{"file": "sample.so", "digest": "sha256:library", "kinds": [],
                                     "verdict": "unpinned", "signed": false}],
                "queue": [{"mission_id": "queued", "operation_id": "G", "agent": null, "state": "queued",
                           "failures": 1, "retry_in_secs": 5.0, "waiting": null}],
                "failed_starts": [{"mission_id": "failed", "operation_id": "G", "agent": "007", "reason": "start failed"}],
                "config": {"revision": "9007199254740993", "needs_restart": ["theater"]},
                "head_of_station": {"station": "s", "at": 4, "summary": "ready", "findings": []},
                "degraded": [{"kind": "source-poll", "subject": "work", "reason": "unreachable"}],
                "settings_status": [{"class": "configured", "text": "set", "operation": "G"}],
                "operation_policies": {"G": {
                    "operation": "G", "station_labels": {}, "stations": [], "theater": null,
                    "checkout": false, "agents": [], "placement": "spread",
                    "scorecard": {"window_days": 3, "small_sample": 2},
                    "retention": {"settled_missions": null, "max_per_pass": 7}
                }}
            }"#,
        )
        .unwrap();
        let mut encoded = Info::new();
        CheckIn::read(&legacy).write_to(&mut encoded);
        assert_eq!(encoded, legacy);

        let mut empty = Info::new();
        CheckIn::default().write_to(&mut empty);
        for key in ["agent_clearances", "models", "providers", "found_libraries"] {
            assert!(
                empty.contains_key(key),
                "{key} is published even when empty"
            );
        }
        for key in [
            "agent_roles",
            "overlays",
            "queue",
            "failed_starts",
            "config",
            "head_of_station",
            "degraded",
            "settings_status",
            "operation_policies",
        ] {
            assert!(
                !empty.contains_key(key),
                "{key} is absent when there is nothing to publish"
            );
        }
    }

    #[test]
    fn a_malformed_queue_row_leaves_the_other_rows_and_keys_readable() {
        let info: Info = serde_json::from_str(
            r#"{"queue":[{"mission_id":42},{"mission_id":"m","operation_id":"G","state":"queued"}],
                "config":{"revision":"12"}}"#,
        )
        .unwrap();
        let check_in = CheckIn::read(&info);
        assert_eq!(check_in.queue.len(), 1);
        assert_eq!(check_in.queue[0].mission_id, "m");
        assert_eq!(check_in.config.unwrap().revision.as_deref(), Some("12"));
    }
}
