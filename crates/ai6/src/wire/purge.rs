//! Settled Mission and Run deletion requests and replies.

use crate::directorates::registry::purge::Due;
use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::fmt;

/// What a delete answers.
#[derive(Debug, Serialize, Deserialize)]
pub struct Deleted {
    /// The Operation owning the Mission.
    pub operation_id: String,
    /// The Mission's UID.
    pub mission_id: String,
    /// The Mission's handle, or the Run's.
    pub handle: Option<String>,
    /// The Run's ID, for a Run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// How many records of each kind went.
    pub removed: RemovedCounts,
}

/// Counts by record kind, in the order the gateway sent them.
#[derive(Debug)]
pub struct RemovedCounts(Vec<(String, u64)>);

impl RemovedCounts {
    /// Iterate over the record kinds in reply order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, u64)> {
        self.0.iter().map(|(kind, count)| (kind.as_str(), *count))
    }
}

impl From<BTreeMap<String, u64>> for RemovedCounts {
    fn from(counts: BTreeMap<String, u64>) -> Self {
        Self(counts.into_iter().collect())
    }
}

impl Serialize for RemovedCounts {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (kind, count) in &self.0 {
            map.serialize_entry(kind, count)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for RemovedCounts {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Counts;

        impl<'de> Visitor<'de> for Counts {
            type Value = RemovedCounts;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("record counts by kind")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut counts = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    counts.push(entry);
                }
                Ok(RemovedCounts(counts))
            }
        }

        deserializer.deserialize_map(Counts)
    }
}

/// One Mission's answer in a batch.
#[derive(Debug, Serialize, Deserialize)]
pub struct DeleteAttempt {
    /// The Mission as the request named it.
    pub mission: String,
    /// What went, when it was deleted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted: Option<Deleted>,
    /// Why it was not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The status the single route would have answered.
    pub status: u16,
}

/// What a retention purge by hand asks for.
#[derive(Debug, Serialize, Deserialize)]
pub struct PurgeRequest {
    /// Only list what is due. The default: nothing is deleted unless the request says
    /// `"dry_run": false`.
    #[serde(default = "listing")]
    pub dry_run: bool,
}

fn listing() -> bool {
    true
}

/// What a retention purge answers.
#[derive(Debug, Serialize, Deserialize)]
pub struct Purged {
    /// The Operation owning the Mission.
    pub operation_id: String,
    /// Whether the request was a dry run.
    pub dry_run: bool,
    /// How long the Operation keeps a settled Mission, in seconds.
    pub kept_for_secs: u64,
    /// The Missions due, oldest first, at most the Operation's per-pass maximum.
    pub due: Vec<Due>,
    /// Whether more were due than the maximum lets one pass take.
    pub more: bool,
    /// What each delete answered; empty for a dry run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<DeleteAttempt>,
}

/// One Mission a search found.
#[derive(Debug, Serialize, Deserialize)]
pub struct FoundMission {
    /// The Mission's UID.
    pub mission_id: String,
    /// The handle it shows.
    pub handle: String,
    /// The Mission's Operation.
    pub operation_id: String,
    /// Where its brief stands in the Registry.
    pub state: String,
    /// The Agent assigned to it, when named.
    pub agent: Option<String>,
    /// The role the Mission asks for, when named.
    pub role: Option<String>,
    /// The brief's title.
    pub title: String,
    /// The Mission's name, when given.
    pub name: Option<String>,
    /// The Source's link, when available.
    pub url: Option<String>,
    /// The tracker item it came from or follows up, as the Source names it.
    pub ticket: Option<String>,
    /// When the brief was filed.
    pub created: String,
    /// How many times a Station claimed it.
    pub attempts: u32,
    /// How many Run records it has.
    pub runs: usize,
}

/// The answer: a page of Missions, and whether more matched.
#[derive(Debug, Serialize, Deserialize)]
pub struct MissionSearchPage {
    /// The matches on this page.
    pub missions: Vec<FoundMission>,
    /// Whether more Missions matched than this page holds.
    pub more: bool,
}
