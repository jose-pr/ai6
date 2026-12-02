//! What a Station sends to Universal Exports, each body declared once.
//!
//! The Station writes these and the gateway reads the same type, so a field added on one side
//! cannot be missed on the other. Each derives guatiao's value and schema, and serde's
//! `Serialize` and `Deserialize`, which fix the JSON spelling both sides have always used: a
//! reader keeps ignoring keys it does not know, and an absent key reads as its default.
//!
//! [`CheckIn`] is the part of a Station's check-in that holds plain data. The Registry keeps the
//! common keys alongside AI6-specific records such as Theaters and the Mission queue.

use std::collections::BTreeMap;

use guatiao::{FromValue, Schema, ToValue};
use serde::{Deserialize, Serialize};

/// The check-in key under which a Station publishes [`PublishedSources`].
pub const SOURCE_FACTS_KEY: &str = "source_facts";

/// What a Station publishes at check-in of one Source instance, so a gateway that loads no
/// Source provider can name its page and intake labels. It carries no credential: no variable
/// name and no value.
#[non_exhaustive]
#[derive(
    Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToValue, FromValue, Schema,
)]
pub struct PublishedSource {
    /// The Source provider's ID: `github`, `gitlab`, `jira`.
    pub provider: String,
    /// The `https` page of the repository or project, or a Jira site's root.
    #[serde(default)]
    pub web: Option<String>,
    /// The project's key at the tracker, when it has one.
    #[serde(default)]
    pub project: Option<String>,
    /// The labels an item needs to be taken in.
    #[serde(default)]
    #[map(default)]
    pub intake_labels: Vec<String>,
}

impl PublishedSource {
    /// A published instance of `provider` with nothing else said of it.
    pub fn new(provider: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            ..Self::default()
        }
    }

    /// With its page.
    #[must_use]
    pub fn web(mut self, web: Option<String>) -> Self {
        self.web = web;
        self
    }

    /// With its project's key.
    #[must_use]
    pub fn project(mut self, project: Option<String>) -> Self {
        self.project = project;
        self
    }

    /// With the labels an item needs to be taken in.
    #[must_use]
    pub fn intake_labels(mut self, labels: Vec<String>) -> Self {
        self.intake_labels = labels;
        self
    }
}

/// An Operation's published Source instances by Operation ID, then instance name.
pub type PublishedSources = BTreeMap<String, BTreeMap<String, PublishedSource>>;

/// The plain-data keys of a Station's check-in. A key a Station leaves out reads as its
/// default, and a key that does not read claims nothing, so an older or newer peer is
/// understood as far as it goes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToValue, FromValue, Schema)]
pub struct CheckIn {
    /// The Station's host name.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_key"
    )]
    pub host: Option<String>,
    /// The operating system it runs on.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_key"
    )]
    pub platform: Option<String>,
    /// Its process ID.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_key"
    )]
    pub process_id: Option<u32>,
    /// Its roles.
    #[serde(default, deserialize_with = "read_key")]
    #[map(default)]
    pub roles: Vec<String>,
    /// How many Missions it runs at once; 0 for a Station that runs none.
    #[serde(default, deserialize_with = "read_key")]
    #[map(default)]
    pub capacity: usize,
    /// How many Runs it has running.
    #[serde(default, deserialize_with = "read_key")]
    #[map(default)]
    pub running: usize,
    /// Its labels.
    #[serde(default, deserialize_with = "read_key")]
    #[map(default)]
    pub labels: BTreeMap<String, String>,
    /// The Operations whose checkout it has.
    #[serde(default, deserialize_with = "read_key")]
    #[map(default)]
    pub operations: Vec<String>,
    /// The AgentHandler providers it can run; absent when it did not report them.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_key"
    )]
    pub handlers: Option<Vec<String>>,
    /// Every Operation it may place a Mission of, which is wider than `operations`.
    #[serde(default, deserialize_with = "read_key")]
    #[map(default)]
    pub runnable_operations: Vec<String>,
    /// Every roster Operation's ancestors, nearest first; absent when they did not fit the
    /// check-in's budget.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_key"
    )]
    pub operation_lineage: Option<BTreeMap<String, Vec<String>>>,
    /// The names Operations are called by.
    #[serde(default, deserialize_with = "read_key")]
    #[map(default)]
    pub operation_names: BTreeMap<String, String>,
    /// What the Source providers say of each instance; absent when it did not fit the
    /// check-in's budget.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_key"
    )]
    pub source_facts: Option<PublishedSources>,
    /// Each Operation's issue settings looser than the default, one line each.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_key"
    )]
    #[map(default, skip_serializing_if = Vec::is_empty)]
    pub issues_weakened: Vec<String>,
    /// Peer-pairing settings looser than the strict defaults, one line each.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_key"
    )]
    #[map(default, skip_serializing_if = Vec::is_empty)]
    pub peers_weakened: Vec<String>,
    /// Bootstrap settings looser than the strict defaults, one line each.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_key"
    )]
    #[map(default, skip_serializing_if = Vec::is_empty)]
    pub bootstrap_weakened: Vec<String>,
    /// The Station's TLS policy where it is looser than the default, one line each.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_key"
    )]
    #[map(default, skip_serializing_if = Vec::is_empty)]
    pub tls_weakened: Vec<String>,
    /// Handler settings looser than the default, one line each.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_key"
    )]
    #[map(default, skip_serializing_if = Vec::is_empty)]
    pub agents_weakened: Vec<String>,
    /// What the plugin scan accepted that the strict profile refuses, one line each.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_key"
    )]
    #[map(default, skip_serializing_if = Vec::is_empty)]
    pub plugins_weakened: Vec<String>,
    /// Moneypenny's settings looser than the default, one line each.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_key"
    )]
    #[map(default, skip_serializing_if = Vec::is_empty)]
    pub assistant_weakened: Vec<String>,
    /// Cable relay settings looser than the default, one line each.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_key"
    )]
    #[map(default, skip_serializing_if = Vec::is_empty)]
    pub cables_weakened: Vec<String>,
    /// Sealing trust looser than the default, one line each.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_key"
    )]
    #[map(default, skip_serializing_if = Vec::is_empty)]
    pub secrets_weakened: Vec<String>,
}

fn read_key<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(T::deserialize(value).unwrap_or_default())
}

impl CheckIn {
    /// The plain-data field names shared with a Registry check-in.
    pub const KEYS: &'static [&'static str] = &[
        "host",
        "platform",
        "process_id",
        "roles",
        "capacity",
        "running",
        "labels",
        "operations",
        "handlers",
        "runnable_operations",
        "operation_lineage",
        "operation_names",
        "source_facts",
        "issues_weakened",
        "peers_weakened",
        "bootstrap_weakened",
        "tls_weakened",
        "agents_weakened",
        "plugins_weakened",
        "assistant_weakened",
        "cables_weakened",
        "secrets_weakened",
    ];
}

/// The gateway's answer to a Run's registration.
#[non_exhaustive]
#[derive(
    Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToValue, FromValue, Schema,
)]
pub struct RunRegistered {
    /// The sequence number of the next event of the Run the gateway takes.
    pub next_sequence: u64,
    /// The most terminal output the gateway takes in one event of this Run.
    #[serde(default)]
    pub terminal_bytes: Option<u64>,
}

impl RunRegistered {
    /// An answer with the next sequence and the terminal-output limit.
    pub fn new(next_sequence: u64, terminal_bytes: Option<u64>) -> Self {
        Self {
            next_sequence,
            terminal_bytes,
        }
    }
}

/// The state a Station reports for a Run's Mission.
#[non_exhaustive]
#[derive(
    Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToValue, FromValue, Schema,
)]
pub struct LifecycleReport {
    /// The Operation that owns the Mission.
    pub operation_id: String,
    /// The Mission.
    pub mission_id: String,
    /// The Mission's state, in the spelling of [`RunState::as_str`](crate::RunState::as_str).
    pub state: String,
    /// Why AI6 holds it in that state, when it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl LifecycleReport {
    /// A report of `state` for a Mission of an Operation.
    pub fn new(
        operation_id: impl Into<String>,
        mission_id: impl Into<String>,
        state: impl Into<String>,
        reason: Option<String>,
    ) -> Self {
        Self {
            operation_id: operation_id.into(),
            mission_id: mission_id.into(),
            state: state.into(),
            reason,
        }
    }
}

/// What a Station did with an operator control, reported back to the gateway.
#[non_exhaustive]
#[derive(
    Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToValue, FromValue, Schema,
)]
#[serde(deny_unknown_fields)]
pub struct ControlReport {
    /// The reporting Station.
    pub station: String,
    /// `applied` or `rejected`.
    pub outcome: String,
    /// The Mission's state afterwards, when the Station has the Mission.
    #[serde(default)]
    pub state: Option<String>,
    /// Why a control was rejected; AI6's own wording, never provider or Agent text.
    #[serde(default)]
    pub reason: Option<String>,
}

impl ControlReport {
    /// A report from `station` of `outcome`.
    pub fn new(
        station: impl Into<String>,
        outcome: impl Into<String>,
        state: Option<String>,
        reason: Option<String>,
    ) -> Self {
        Self {
            station: station.into(),
            outcome: outcome.into(),
            state,
            reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json<T: Serialize>(value: &T) -> String {
        serde_json::to_string(value).unwrap()
    }

    #[test]
    fn a_check_in_keeps_the_wire_older_peers_read() {
        let check_in = CheckIn {
            host: Some("h".to_owned()),
            platform: Some("linux".to_owned()),
            process_id: Some(7),
            roles: vec!["execution".to_owned()],
            capacity: 2,
            running: 1,
            labels: BTreeMap::from([("site".to_owned(), "a".to_owned())]),
            operations: vec!["G".to_owned()],
            handlers: None,
            runnable_operations: vec!["G".to_owned()],
            operation_lineage: Some(BTreeMap::from([("G".to_owned(), Vec::new())])),
            operation_names: BTreeMap::from([("G".to_owned(), "guatiao".to_owned())]),
            source_facts: None,
            peers_weakened: vec!["line".to_owned()],
            ..CheckIn::default()
        };
        assert_eq!(
            json(&check_in),
            concat!(
                r#"{"host":"h","platform":"linux","process_id":7,"roles":["execution"],"#,
                r#""capacity":2,"running":1,"labels":{"site":"a"},"operations":["G"],"#,
                r#""runnable_operations":["G"],"#,
                r#""operation_lineage":{"G":[]},"operation_names":{"G":"guatiao"},"#,
                r#""peers_weakened":["line"]}"#
            )
        );
    }

    #[test]
    fn a_check_in_reads_what_it_wrote_and_a_key_that_does_not_read_claims_nothing() {
        let mut info = serde_json::to_value(CheckIn {
            roles: vec!["head".to_owned()],
            capacity: 3,
            ..CheckIn::default()
        })
        .unwrap();
        info["running"] = serde_json::json!("many");
        info["labels"] = serde_json::json!(["not", "a", "map"]);
        info["theaters"] = serde_json::json!([{"id": "local"}]);
        let read: CheckIn = serde_json::from_value(info).unwrap();
        assert_eq!(read.roles, ["head"]);
        assert_eq!(read.capacity, 3);
        assert_eq!(read.running, 0);
        assert!(read.labels.is_empty());
    }

    #[test]
    fn a_check_in_is_one_value_and_one_schema() {
        let value = CheckIn {
            capacity: 4,
            ..CheckIn::default()
        };
        let tree = guatiao::ToValue::to_value_in(&value, guatiao::Alloc::rust()).unwrap();
        assert_eq!(<CheckIn as FromValue>::from_value(&tree).unwrap(), value);
        let schema = CheckIn::schema().unwrap();
        let schema = <&guatiao::Map>::try_from(&schema).unwrap();
        let properties = <&guatiao::Map>::try_from(schema.get("properties").unwrap()).unwrap();
        assert!(properties.get("runnable_operations").is_some());
        assert!(properties.get("source_facts").is_some());
    }

    #[test]
    fn a_published_source_keeps_its_wire() {
        let source = PublishedSource::new("github")
            .web(Some("https://github.example/o/r".to_owned()))
            .intake_labels(vec!["ai6:go".to_owned()]);
        assert_eq!(
            json(&source),
            r#"{"provider":"github","web":"https://github.example/o/r","project":null,"intake_labels":["ai6:go"]}"#
        );
        let older: PublishedSource = serde_json::from_str(r#"{"provider":"jira"}"#).unwrap();
        assert_eq!(older, PublishedSource::new("jira"));
    }

    #[test]
    fn the_reports_keep_the_wire_older_peers_read() {
        assert_eq!(
            json(&LifecycleReport::new("op", "m", "working", None)),
            r#"{"operation_id":"op","mission_id":"m","state":"working"}"#
        );
        assert_eq!(
            json(&LifecycleReport::new(
                "op",
                "m",
                "parked",
                Some("budget".into())
            )),
            r#"{"operation_id":"op","mission_id":"m","state":"parked","reason":"budget"}"#
        );
        assert_eq!(
            json(&ControlReport::new(
                "s",
                "rejected",
                None,
                Some("no".into())
            )),
            r#"{"station":"s","outcome":"rejected","state":null,"reason":"no"}"#
        );
        assert_eq!(
            json(&RunRegistered::new(3, Some(65_536))),
            r#"{"next_sequence":3,"terminal_bytes":65536}"#
        );
        let older: RunRegistered = serde_json::from_str(r#"{"next_sequence":1}"#).unwrap();
        assert_eq!(older.terminal_bytes, None);
        assert!(
            serde_json::from_str::<ControlReport>(r#"{"station":"s","outcome":"applied","x":1}"#)
                .is_err()
        );
    }
}
