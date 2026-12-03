//! One Source instance of an Operation, `[operation.<id>.sources.<name>]`: the keys the Station
//! reads, then the chosen provider's own settings beside them.
//!
//! A bare text is shorthand for the provider's `target`. The record is read from guatiao's value,
//! so a TOML, YAML, JSON or `.cfg` document gives the same instance.

use std::collections::BTreeMap;

use guatiao::{Alloc, FromValue, Map, MapError, Schema, ToValue, Value, ValueError};

use crate::directorates::m::family_forms::SourceInstanceForm;

/// How many times a failed Mission of a still-labeled item is taken again unless the instance says.
pub const DEFAULT_RETAKES: u64 = 1;

/// The words a Mission's progress is written in on an instance: a label or a workflow
/// transition per milestone. Unset milestones write nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct StatusWords {
    /// While an Agent works.
    #[schema(title = "While working")]
    pub working: Option<String>,
    /// While the Mission waits for an answer on the issue.
    #[schema(title = "While waiting for an answer")]
    pub waiting: Option<String>,
    /// While the Mission is paused.
    #[schema(title = "While paused")]
    pub paused: Option<String>,
    /// When the Mission ended successfully.
    #[schema(title = "When done")]
    pub done: Option<String>,
    /// When the Mission ended without completing.
    #[schema(title = "When failed")]
    pub failed: Option<String>,
}

/// What the Station itself reads of `[operation.ID.sources.NAME]`; the rest of the table goes
/// to the provider.
#[derive(Debug, Clone, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct InstanceKeys {
    /// The labels a Mission's milestones write.
    #[schema(title = "Status labels")]
    #[map(default)]
    pub status_labels: StatusWords,
    /// The workflow transitions a Mission's milestones make.
    #[schema(title = "Status transitions")]
    #[map(default)]
    pub status_transitions: StatusWords,
    /// The only labels an Agent may add or remove on a linked issue.
    #[schema(title = "Labels Agents may touch")]
    #[map(default)]
    pub agent_labels: Vec<String>,
    /// The workflow transitions an Agent may make without green ink.
    #[schema(title = "Transitions Agents may make")]
    #[map(default)]
    pub agent_transitions: Vec<String>,
    /// The priority a mirrored issue takes here, by the priority it has where it comes from.
    #[schema(title = "Priority map")]
    #[map(default)]
    pub priority_map: BTreeMap<String, String>,
    /// What queues an item whose Mission settled again, as the Mission's next run.
    #[schema(title = "Reopen a settled item on")]
    #[map(default)]
    pub reopen: Reopen,
    /// How many times an item whose Mission failed is queued again while it is still labeled for
    /// work; `0` leaves a failed Mission failed. Past the count the item stays failed.
    #[schema(title = "Retakes of a failed Mission")]
    #[map(default = DEFAULT_RETAKES)]
    pub retakes: u64,
    /// Who may decide green ink by a comment on a linked item. Off by default.
    #[schema(title = "Decisions by comment")]
    #[map(default)]
    pub decisions: Decisions,
    /// Which comments AI6 writes on this instance's issues; unset, the Operation's `updates`
    /// decides.
    #[schema(title = "Status comments")]
    pub comments: Option<StatusComments>,
    /// Regular expressions for hidden HTML comments in this instance's issues that vetting does
    /// not hold, beside the ones its issue templates carry. A pattern matches the comment's
    /// text as written.
    #[schema(title = "Hidden comments to allow")]
    #[map(default)]
    pub allowed_hidden: Vec<String>,
}
/// Which of its own comments AI6 writes on one instance's issues. A claim comment is the
/// progress status (working, waiting, paused); a settle comment is the report when the Mission
/// ends, and the final status on a linked issue other than the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(rename_all = "kebab-case")]
pub enum StatusComments {
    /// Neither: nothing is written on the issue by itself.
    #[schema(label = "None")]
    Off,
    /// The progress status only.
    #[schema(label = "When work starts, and while it waits or pauses")]
    ClaimOnly,
    /// The closing comment only.
    #[schema(label = "When the Mission ends")]
    SettleOnly,
    /// Both.
    #[schema(label = "Both")]
    Both,
}

impl StatusComments {
    /// Whether the progress status is written.
    pub fn claims(self) -> bool {
        matches!(self, Self::ClaimOnly | Self::Both)
    }

    /// Whether the closing comment is written.
    pub fn settles(self) -> bool {
        matches!(self, Self::SettleOnly | Self::Both)
    }
}
impl Default for InstanceKeys {
    fn default() -> Self {
        Self {
            status_labels: StatusWords::default(),
            status_transitions: StatusWords::default(),
            agent_labels: Vec::new(),
            agent_transitions: Vec::new(),
            priority_map: BTreeMap::new(),
            reopen: Reopen::default(),
            retakes: DEFAULT_RETAKES,
            decisions: Decisions::default(),
            comments: None,
            allowed_hidden: Vec::new(),
        }
    }
}

impl InstanceKeys {
    const NAMES: [&str; 10] = [
        "status_labels",
        "status_transitions",
        "agent_labels",
        "agent_transitions",
        "priority_map",
        "reopen",
        "retakes",
        "decisions",
        "comments",
        "allowed_hidden",
    ];
}

/// What reopens an item whose Mission settled. A reopened item is queued again as the same
/// Mission's next run, from the item as it reads then; never while a run is in flight.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(rename_all = "lowercase")]
pub enum Reopen {
    /// A label added after the Mission settled: a poll finds the item with a label it did not
    /// have when AI6 last read it. The labels AI6 and its Agents write do not count.
    #[default]
    #[schema(label = "A label added again")]
    Label,
    /// As `label`, and also a comment that AI6 did not write, by anyone the tracker lets answer
    /// for the item. Reported as a weakening: such a person can then start work again.
    #[schema(label = "A label or a comment")]
    Comment,
    /// Nothing: a settled item stays settled.
    #[schema(label = "Never")]
    Never,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct Decisions {
    /// The tracker's account IDs whose `/approve` and `/reject` comments decide green ink. Empty
    /// turns tracker decisions off, and such comments are ordinary comments.
    #[schema(title = "Approvers")]
    #[map(default)]
    pub approvers: Vec<String>,
    /// Seconds an approval given by comment covers its step; the same default as an approval
    /// given in the app when unset.
    #[schema(title = "An approval lasts", format = "seconds")]
    pub approval_secs: Option<u64>,
}

/// The keys of an instance that the desk reads itself; the others belong to the provider.
const DESK_KEYS: [&str; 3] = ["provider", "intake", "interval_secs"];

/// One Source instance of an Operation: the keys the Station reads, then the provider's own.
///
/// The provider's settings are written beside the Station's keys and checked by the provider's
/// own schema when it is built, so they are kept as the settings the provider is handed: the
/// one pass-through of this record.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SourceInstance {
    /// The Source provider; the instance's name when unset.
    pub provider: Option<String>,
    /// Whether items are polled in; `true` when unset.
    pub intake: Option<bool>,
    /// Seconds between polls, at least the Station's shortest interval; the Station's own
    /// interval when unset.
    pub interval_secs: Option<u64>,
    /// What the Station reads of the instance.
    pub keys: InstanceKeys,
    /// The chosen provider's own settings: every key that is not one of the Station's.
    pub settings: serde_json::Map<String, serde_json::Value>,
}

impl SourceInstance {
    /// An instance of `provider` with its `target` set, as a bare text under `sources` reads.
    pub fn targeting(provider: Option<&str>, target: &str) -> Self {
        let mut settings = serde_json::Map::new();
        settings.insert("target".to_owned(), target.into());
        Self {
            provider: provider.map(str::to_owned),
            intake: None,
            interval_secs: None,
            keys: InstanceKeys::default(),
            settings,
        }
    }
}

/// `value` with the keys of every table in order.
fn canonical(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(table) => {
            let mut entries: Vec<_> = table.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            serde_json::Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, canonical(value)))
                    .collect(),
            )
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(canonical).collect())
        }
        other => other,
    }
}

fn desk_key<T: FromValue>(map: &Map, key: &str) -> Result<Option<T>, MapError> {
    map.get(key)
        .map(|value| T::from_value(value).map_err(|error| error.under(key)))
        .transpose()
}

impl FromValue for SourceInstance {
    fn from_value(value: &Value) -> Result<Self, MapError> {
        if let Ok(target) = <&str>::try_from(value) {
            return Ok(Self::targeting(None, target));
        }
        let map = <&Map>::try_from(value).map_err(|_| {
            MapError::bad_value("a table of settings, or the provider's target as text")
        })?;
        let provider: Option<String> = desk_key(map, "provider")?;
        if provider.as_deref().is_some_and(str::is_empty) {
            return Err(MapError::bad_value("a provider ID").under("provider"));
        }
        let interval_secs: Option<u64> = desk_key(map, "interval_secs")?;
        if interval_secs == Some(0) {
            return Err(MapError::bad_value("a positive number of seconds").under("interval_secs"));
        }
        let mut own = Map::new();
        let mut settings: Vec<(String, serde_json::Value)> = Vec::new();
        for entry in map.iter() {
            let key = entry.key();
            if DESK_KEYS.contains(&key) {
                continue;
            }
            if InstanceKeys::NAMES.contains(&key) {
                own.set(key, entry.value().clone());
                continue;
            }
            let setting = serde_json::to_value(guatiao_serde::Serializable::from(entry.value()))
                .map_err(|_| MapError::bad_value("a setting").under(key))?;
            settings.push((key.to_owned(), canonical(setting)));
        }
        // Whatever order the document wrote them in, the same keys are the same instance.
        settings.sort_by(|a, b| a.0.cmp(&b.0));
        let settings: serde_json::Map<String, serde_json::Value> = settings.into_iter().collect();
        Ok(Self {
            provider,
            intake: desk_key(map, "intake")?,
            interval_secs,
            keys: InstanceKeys::from_value(&Value::from(own))?,
            settings,
        })
    }
}

impl ToValue for SourceInstance {
    fn to_value_in(&self, alloc: Alloc) -> Result<Value, ValueError> {
        let mut map = Map::new_in(alloc);
        if let Some(provider) = &self.provider {
            map.try_set("provider", provider.to_value_in(alloc)?)?;
        }
        if let Some(intake) = self.intake {
            map.try_set("intake", intake.to_value_in(alloc)?)?;
        }
        if let Some(interval) = self.interval_secs {
            map.try_set("interval_secs", interval.to_value_in(alloc)?)?;
        }
        // Only the keys that differ from their defaults, as a person wrote them.
        let keys = self.keys.to_value_in(alloc)?;
        let defaults = InstanceKeys::default().to_value_in(alloc)?;
        if let (Ok(keys), Ok(defaults)) = (<&Map>::try_from(&keys), <&Map>::try_from(&defaults)) {
            for entry in keys.iter() {
                if defaults.get(entry.key()) != Some(entry.value()) {
                    map.try_set(entry.key(), entry.value().clone())?;
                }
            }
        }
        for (key, setting) in &self.settings {
            let setting = guatiao_serde::from_serde(setting.clone())
                .map_err(|_: serde_json::Error| ValueError::Unrepresentable)?;
            map.try_set(key, setting)?;
        }
        Ok(map.into())
    }
}

impl Schema for SourceInstance {
    fn kind(alloc: Alloc) -> guatiao::schema::KindBuilder {
        SourceInstanceForm::kind(alloc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `mixed_settings` as an instance holds it: keys sorted, numbers as written.
    const MIXED_SORTED: &str = "{\"alpha\":1,\"big\":9007199254740993,\"huge\":18446744073709551615,\"list\":[1,\"two\",{\"k\":[]}],\"negative\":-7,\"nested\":{\"a\":{\"y\":\"x\"},\"z\":1},\"none\":null,\"on\":true,\"ratio\":1.5,\"text\":\"café ☃\",\"whole\":2.0,\"zeta\":\"last\"}";
    /// A provider's settings of every shape a record may hold, keys deliberately out of order.
    fn mixed_settings() -> serde_json::Value {
        serde_json::json!({
            "zeta": "last",
            "alpha": 1,
            "negative": -7,
            "big": 9_007_199_254_740_993_i64,
            "huge": 18_446_744_073_709_551_615_u64,
            "ratio": 1.5,
            "whole": 2.0,
            "on": true,
            "none": null,
            "list": [1, "two", {"k": []}],
            "nested": {"z": 1, "a": {"y": "x"}},
            "text": "caf\u{e9} \u{2603}"
        })
    }

    fn read(record: serde_json::Value) -> SourceInstance {
        let value: Value = guatiao_serde::from_serde(record)
            .map_err(|error: serde_json::Error| error)
            .unwrap();
        SourceInstance::from_value(&value).unwrap()
    }

    fn written(instance: &SourceInstance) -> serde_json::Value {
        let value = instance.to_value().unwrap();
        serde_json::to_value(guatiao_serde::Serializable::from(&value)).unwrap()
    }

    #[test]
    fn fixed_json_a_stored_source_instance_keeps_its_provider_settings() {
        let mut record = mixed_settings();
        let keys = record.as_object_mut().unwrap();
        keys.insert("provider".to_owned(), "mock".into());
        keys.insert("interval_secs".to_owned(), 90.into());
        keys.insert("retakes".to_owned(), 3.into());
        keys.insert("agent_labels".to_owned(), serde_json::json!(["ai6:working"]));
        let instance = read(record);
        assert_eq!(instance.provider.as_deref(), Some("mock"));
        assert_eq!(instance.interval_secs, Some(90));
        // The provider's keys, in order, and none of the Station's.
        assert_eq!(
            serde_json::to_string(&instance.settings).unwrap(),
            MIXED_SORTED
        );
        // The Station's keys first, then the provider's in order.
        let expected = format!(
            "{{\"provider\":\"mock\",\"interval_secs\":90,\"agent_labels\":[\"ai6:working\"],\"retakes\":3,{}",
            &MIXED_SORTED[1..]
        );
        assert_eq!(serde_json::to_string(&written(&instance)).unwrap(), expected);
    }

    #[test]
    fn fixed_json_a_bare_target_and_a_written_instance() {
        let bare = read(serde_json::json!("GUA"));
        assert_eq!(serde_json::to_value(&bare.settings).unwrap(), serde_json::json!({"target": "GUA"}));
        assert_eq!(written(&bare), serde_json::json!({"target": "GUA"}));
    }
}
