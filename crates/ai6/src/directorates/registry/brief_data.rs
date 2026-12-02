//! What a brief and its lease carry beyond the brief's own fields: [`BriefData`], where the
//! brief came from and what it asks, and [`LeaseMeta`], whom the claim is for. A Station, the
//! gateway, a Source or a Sleeper writes them when it files, claims, renews or hands over a
//! brief, the Registry stores them with the brief or its lease, and the Station, the gateway
//! and `ai6ctl` read them back.
//!
//! They are stored as JSON objects, and the keys keep the order they have always had: a brief's
//! data and a lease's metadata by name, and what a Source or a Sleeper writes in the order it
//! writes it, so a stored row reads and writes back byte for byte.

use std::collections::BTreeMap;

use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};

use super::outcome::Kept;
use super::trials::Trial;
use crate::directorates::m::review::{PanelTarget, ReviewChoice};
use crate::directorates::m::vetting::ReviewTarget;

/// JSON AI6 keeps for someone else and never reads: the keys of a brief a person dropped into
/// the queue by hand, which no AI6 code looks at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Opaque(
    // typed-boundary: free-form data AI6 neither owns nor reads, kept as it came
    serde_json::Value,
);

/// What a brief carries beyond its own fields.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct BriefData {
    /// Marks the brief as a trial Mission and says how it is graded.
    #[serde(default, rename = "ai6_trial")]
    pub trial: Option<Trial>,
    /// When a retried brief was asked, as Unix seconds, so it differs from the one just ended.
    #[serde(default)]
    pub asked_at: Option<i64>,
    /// The compartment an Agent of another Operation wrote the brief through.
    #[serde(default)]
    pub compartment: Option<String>,
    /// What the Mission owes besides its role's deliverables, as text.
    #[serde(default)]
    pub deliverables: Option<Vec<String>>,
    /// Where the brief's text was exposed to outside text; each names a source of exposure.
    #[serde(default)]
    pub exposure: Option<Vec<String>>,
    /// The tracker item a person's brief follows up.
    #[serde(default)]
    pub follow_up: Option<FollowUp>,
    /// The Operation whose Agent wrote the brief, for a brief written through a compartment.
    #[serde(default)]
    pub from_operation: Option<String>,
    /// What a reviewer's turn reviews.
    #[serde(default, rename = "mission_review")]
    pub panel: Option<PanelTarget>,
    /// How often the brief's item was taken up again after it failed.
    #[serde(default)]
    pub retakes: Option<u64>,
    /// The review policy the brief names, per gate.
    #[serde(default)]
    pub review: Option<ReviewChoice>,
    /// The Sleeper that queued the brief.
    #[serde(default)]
    pub sleeper: Option<SleeperOrigin>,
    /// The tracker item a Source took the brief from.
    #[serde(default)]
    pub source: Option<SourceOrigin>,
    /// What a Chief of Staff review of a brief reviews.
    #[serde(default, rename = "vetting_review")]
    pub vetting_review: Option<ReviewTarget>,
    /// Keys of a brief dropped in by hand that AI6 does not read.
    #[serde(flatten)]
    pub extras: BTreeMap<String, Opaque>,
}

// Every number in it is a whole number, so it is always equal to itself.
impl Eq for BriefData {}

/// Writes the keys of a brief's data by name, as the sorted map they were kept in was written,
/// with the keys of a brief dropped in by hand among them.
impl Serialize for BriefData {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let named = [
            self.trial.is_some(),
            self.asked_at.is_some(),
            self.compartment.is_some(),
            self.deliverables.is_some(),
            self.exposure.is_some(),
            self.follow_up.is_some(),
            self.from_operation.is_some(),
            self.panel.is_some(),
            self.retakes.is_some(),
            self.review.is_some(),
            self.sleeper.is_some(),
            self.source.is_some(),
            self.vetting_review.is_some(),
        ]
        .into_iter()
        .filter(|present| *present)
        .count();
        let mut map = serializer.serialize_map(Some(named + self.extras.len()))?;
        let mut extras = self.extras.iter().peekable();
        macro_rules! entry {
            ($key:literal, $value:expr) => {
                if let Some(value) = &$value {
                    while let Some((other, opaque)) =
                        extras.next_if(|&(other, _)| other.as_str() < $key)
                    {
                        map.serialize_entry(other, opaque)?;
                    }
                    map.serialize_entry($key, value)?;
                }
            };
        }
        entry!("ai6_trial", self.trial);
        entry!("asked_at", self.asked_at);
        entry!("compartment", self.compartment);
        entry!("deliverables", self.deliverables);
        entry!("exposure", self.exposure);
        entry!("follow_up", self.follow_up);
        entry!("from_operation", self.from_operation);
        entry!("mission_review", self.panel);
        entry!("retakes", self.retakes);
        entry!("review", self.review);
        entry!("sleeper", self.sleeper);
        entry!("source", self.source);
        entry!("vetting_review", self.vetting_review);
        for (other, opaque) in extras {
            map.serialize_entry(other, opaque)?;
        }
        map.end()
    }
}

impl BriefData {
    /// Whether it carries nothing.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The tracker item the brief is about: its Source's, else the one it follows up.
    pub fn item(&self) -> Option<&str> {
        self.source
            .as_ref()
            .map(|source| source.item.as_str())
            .or_else(|| {
                self.follow_up
                    .as_ref()
                    .map(|follow_up| follow_up.item.as_str())
            })
    }
}

/// The tracker item a brief follows up, as a person asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowUp {
    /// The tracker's name.
    pub tracker: String,
    /// The item's ID in its tracker.
    pub item: String,
}

/// The tracker item a Source took a brief from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceOrigin {
    /// The provider's name.
    pub provider: String,
    /// The item's ID in its tracker.
    pub item: String,
    /// The Operation the Source belongs to.
    pub operation: String,
    /// A digest of the item's title, body, labels and update time: a change to it updates the
    /// queued brief.
    pub fingerprint: String,
}

/// The Sleeper that queued a brief, and the window or event it queued it for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleeperOrigin {
    /// The Operation it belongs to.
    pub operation: String,
    /// The Sleeper's name.
    pub name: String,
    /// The window or event the brief is for.
    pub window: String,
    /// Who ran it by hand, for a window an operator ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual: Option<OriginManual>,
    /// The event that started it, for a Sleeper that waits on an event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<OriginEvent>,
    /// That its windows are one standing Mission.
    #[serde(default, skip_serializing_if = "is_false")]
    pub standing: bool,
    /// That its windows resume the last Run.
    #[serde(default, skip_serializing_if = "is_false")]
    pub resume: bool,
    /// The fingerprint of the Sleeper's definition the brief was made from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<String>,
}

fn is_false(flag: &bool) -> bool {
    !flag
}

/// The event a Sleeper's brief was started by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OriginEvent {
    /// The Source instance that reported it.
    pub source: String,
    /// What happened.
    pub event: String,
    /// The item it happened to.
    pub item: String,
}

/// Who ran a Sleeper's window by hand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OriginManual {
    /// The operator.
    pub by: String,
}

/// Whom a claim is for, written when a Station claims or hands over a brief.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseMeta {
    /// The Station an adopted Mission came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adopt: Option<String>,
    /// The Agent the Mission was placed with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The Mission's ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission_id: Option<String>,
    /// The Operation the Mission belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    /// The role the Agent has in it; `null` when the Mission has none.
    #[serde(
        default,
        deserialize_with = "super::outcome::kept",
        skip_serializing_if = "Option::is_none"
    )]
    pub role: Kept<String>,
}

impl LeaseMeta {
    /// The role the Agent has in the Mission, when it has one.
    pub fn role(&self) -> Option<&str> {
        self.role.as_ref()?.as_deref()
    }

    /// The metadata of a claim for Mission `mission_id`.
    pub fn mission(mission_id: impl Into<String>) -> Self {
        Self {
            mission_id: Some(mission_id.into()),
            ..Self::default()
        }
    }

    /// This metadata with each key `other` sets replacing the one it has.
    #[must_use]
    pub fn merged(mut self, other: Self) -> Self {
        for (mine, theirs) in [
            (&mut self.adopt, other.adopt),
            (&mut self.agent, other.agent),
            (&mut self.mission_id, other.mission_id),
            (&mut self.operation, other.operation),
        ] {
            if theirs.is_some() {
                *mine = theirs;
            }
        }
        if other.role.is_some() {
            self.role = other.role;
        }
        self
    }
}
