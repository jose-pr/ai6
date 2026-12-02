//! What the Registry keeps of how a Mission's brief ended: [`MissionOutcome`], a tagged enum
//! by its `state`. A Station files one when a Mission ends or fails to place, the Registry
//! stores it beside the finished brief (`KEY.outcome.json`, or the SQL row's outcome column),
//! and the Station, the gateway, the Source worker and `ai6ctl` read it back.
//!
//! The keys keep the order the Stations have always written them in (`state` first), a key an
//! outcome never had stays absent, and a key it had as `null` stays `null` ([`Kept`]), so what a
//! Station files today is what it filed before outcomes were typed.

use serde::{Deserialize, Deserializer, Serialize};

use crate::directorates::m::identity::RunId;
use crate::directorates::m::mission::{Denial, MissionState};
use crate::directorates::m::vetting::Vetting;
use crate::directorates::registry::runs::MissionVerdict;

/// A field that may be absent, `null` or set: `None` is absent, `Some(None)` is `null`.
pub type Kept<T> = Option<Option<T>>;

/// Reads a [`Kept`] field: a key that is present as `null` is `Some(None)`.
pub(super) fn kept<'de, D, T>(deserializer: D) -> Result<Kept<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// How a Mission's brief ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum MissionOutcome {
    /// The Mission's work was done.
    Done(Ended),
    /// The Mission failed, or was settled failed by an operator or a cancel nobody confirmed.
    Failed(Ended),
    /// The work was done but broke its Operation's cover policy.
    Blown(Ended),
    /// The Mission was withdrawn or handed off.
    Abandoned(Ended),
    /// The Station that held the claim went dark and its last allowed run was lost.
    Lost(Lost),
    /// Vetting held the brief and an operator refused it, or vetting refused it outright.
    Refused(Refused),
    /// An operator withdrew the brief before any Station took it.
    Withdrawn(Withdrawn),
}

/// The outcome of a Mission that ran, or that a person or a Station settled by hand. Which keys
/// a filed outcome has depends on who filed it: the Station that ended the Mission, a cancel
/// nobody confirmed, a charge, or a brief no Agent could be placed for.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ended {
    /// The Mission's ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission_id: Option<String>,
    /// The Runs of the Mission, oldest first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_ids: Option<Vec<RunId>>,
    /// The Agent codename that ran the Mission.
    #[serde(
        default,
        deserialize_with = "kept",
        skip_serializing_if = "Option::is_none"
    )]
    pub agent: Kept<String>,
    /// The safe house branch the work is on.
    #[serde(
        default,
        deserialize_with = "kept",
        skip_serializing_if = "Option::is_none"
    )]
    pub branch: Kept<String>,
    /// The commit the work started from.
    #[serde(
        default,
        deserialize_with = "kept",
        skip_serializing_if = "Option::is_none"
    )]
    pub starting_commit: Kept<String>,
    /// The calls the harness refused by its permission rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub denials: Option<Vec<Denial>>,
    /// How a trial was graded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial: Option<TrialResult>,
    /// Why it did not end well.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// That `reason` is the harness's own words, kept in the Run's outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_from_harness: Option<bool>,
    /// The Agent's last message, with credentials masked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_report: Option<String>,
    /// A person's verdict on how the last Run ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<MissionVerdict>,
    /// What the work did, in a line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// The Station that held the claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station: Option<String>,
    /// The provider's ID of the Run a settled claim ran.
    #[serde(
        default,
        deserialize_with = "kept",
        skip_serializing_if = "Option::is_none"
    )]
    pub run_id: Kept<String>,
    /// When a cancel was asked, as Unix seconds, for a cancel nobody confirmed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_requested_at: Option<f64>,
    /// Who settled the claim by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_by: Option<String>,
    /// That the Mission could not be placed on any Station.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<bool>,
}

/// How a trial Mission was graded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialResult {
    /// Whether the grader passed it; `null` while no grade was made.
    #[serde(default)]
    pub passed: Option<bool>,
    /// The commit the trial was measured against.
    pub baseline: String,
}

/// A brief whose last allowed run was lost with its Station.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lost {
    /// Why it was lost.
    pub reason: String,
    /// Who filed it: the Station that recovered the expired claim.
    pub recovered_by: String,
}

/// A brief vetting held and an operator refused, or vetting refused outright.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Refused {
    /// The Mission's ID.
    pub mission_id: String,
    /// Why.
    pub reason: String,
    /// The operator who refused it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused_by: Option<String>,
    /// When an operator refused it, as Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused_at: Option<f64>,
    /// What vetting found.
    pub vetting: Vetting,
}

/// A brief an operator withdrew before any Station took it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Withdrawn {
    /// The Mission's ID.
    pub mission_id: String,
    /// Why.
    pub reason: String,
    /// Who withdrew it.
    pub withdrawn_by: String,
    /// When it was withdrawn, as Unix seconds.
    pub withdrawn_at: f64,
}

impl MissionOutcome {
    /// An outcome of `state` for a Mission that ended: `Done`, `Blown` or `Abandoned` as such
    /// and every other state as `Failed`. A Station files only the four states that end one.
    pub fn ended(state: MissionState, ended: Ended) -> Self {
        match state {
            MissionState::Done => Self::Done(ended),
            MissionState::Blown => Self::Blown(ended),
            MissionState::Abandoned => Self::Abandoned(ended),
            _ => Self::Failed(ended),
        }
    }

    /// The outcome of a brief that finished, with nothing recorded of how: `Done` when `ok`,
    /// `Failed` when not.
    pub fn bare(ok: bool) -> Self {
        let ended = Ended::default();
        if ok {
            Self::Done(ended)
        } else {
            Self::Failed(ended)
        }
    }

    /// A failure settled by hand or by the Registry, with its reason.
    pub fn failed(reason: impl Into<String>) -> Self {
        Self::Failed(Ended {
            reason: Some(reason.into()),
            ..Ended::default()
        })
    }

    /// The outcome of a brief whose last allowed run was lost with its Station.
    pub fn lost(reason: impl Into<String>, recovered_by: impl Into<String>) -> Self {
        Self::Lost(Lost {
            reason: reason.into(),
            recovered_by: recovered_by.into(),
        })
    }

    /// The word the outcome is tagged with.
    pub fn state(&self) -> &'static str {
        match self {
            Self::Done(_) => "done",
            Self::Failed(_) => "failed",
            Self::Blown(_) => "blown",
            Self::Abandoned(_) => "abandoned",
            Self::Lost(_) => "lost",
            Self::Refused(_) => "refused",
            Self::Withdrawn(_) => "withdrawn",
        }
    }

    /// The outcome of a Mission that ran or was settled by hand.
    pub fn as_ended(&self) -> Option<&Ended> {
        match self {
            Self::Done(ended)
            | Self::Failed(ended)
            | Self::Blown(ended)
            | Self::Abandoned(ended) => Some(ended),
            _ => None,
        }
    }

    /// The same, to change.
    pub fn as_ended_mut(&mut self) -> Option<&mut Ended> {
        match self {
            Self::Done(ended)
            | Self::Failed(ended)
            | Self::Blown(ended)
            | Self::Abandoned(ended) => Some(ended),
            _ => None,
        }
    }

    /// Why it did not end well, when it says.
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Done(ended)
            | Self::Failed(ended)
            | Self::Blown(ended)
            | Self::Abandoned(ended) => ended.reason.as_deref(),
            Self::Lost(lost) => Some(&lost.reason),
            Self::Refused(refused) => Some(&refused.reason),
            Self::Withdrawn(withdrawn) => Some(&withdrawn.reason),
        }
    }

    /// The Agent that ran it, when it says.
    pub fn agent(&self) -> Option<&str> {
        self.as_ended()?.agent.as_ref()?.as_deref()
    }

    /// The branch the work is on, when it says.
    pub fn branch(&self) -> Option<&str> {
        self.as_ended()?.branch.as_ref()?.as_deref()
    }

    /// The Agent's last message, when it filed one.
    pub fn final_report(&self) -> Option<&str> {
        self.as_ended()?.final_report.as_deref()
    }

    /// The Mission's ID, when the outcome carries it.
    pub fn mission_id(&self) -> Option<&str> {
        match self {
            Self::Done(ended)
            | Self::Failed(ended)
            | Self::Blown(ended)
            | Self::Abandoned(ended) => ended.mission_id.as_deref(),
            Self::Refused(refused) => Some(&refused.mission_id),
            Self::Withdrawn(withdrawn) => Some(&withdrawn.mission_id),
            Self::Lost(_) => None,
        }
    }

    /// The commit the work started from, when it says.
    pub fn starting_commit(&self) -> Option<&str> {
        self.as_ended()?.starting_commit.as_ref()?.as_deref()
    }

    /// Whether the grader passed a trial Mission, when it was graded.
    pub fn trial_passed(&self) -> Option<bool> {
        self.as_ended()?.trial.as_ref()?.passed
    }

    /// Whether it is the outcome of a brief lost with its Station.
    pub fn is_lost(&self) -> bool {
        matches!(self, Self::Lost(_))
    }

    /// Whether it is a withdrawal's.
    pub fn is_withdrawn(&self) -> bool {
        matches!(self, Self::Withdrawn(_))
    }

    /// Whether it is a refusal's.
    pub fn is_refused(&self) -> bool {
        matches!(self, Self::Refused(_))
    }

    /// The outcome as compact JSON: what a revision hashes and what a reader shown the outcome
    /// as text sees.
    pub fn to_text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// The outcome as indented JSON, as the file Registry stores it.
    ///
    /// # Errors
    ///
    /// A value that cannot be written as JSON.
    pub fn to_pretty(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec_pretty(self)
    }

    /// Reads an outcome, refusing one that is not a known state's.
    ///
    /// # Errors
    ///
    /// Text that is not a JSON object with a known `state` and the keys of that state.
    pub fn from_text(text: &[u8]) -> serde_json::Result<Self> {
        serde_json::from_slice(text)
    }

    /// Appends every string the outcome holds to `into`, one to a line, for a text search.
    pub fn push_texts(&self, into: &mut String) {
        // typed-boundary: free-form a read-only walk over the outcome's own text
        fn walk(value: &serde_json::Value, into: &mut String) {
            if let Some(text) = value.as_str() {
                into.push('\n');
                into.push_str(text);
            } else if let Some(items) = value.as_array() {
                items.iter().for_each(|item| walk(item, into));
            } else if let Some(fields) = value.as_object() {
                fields.values().for_each(|item| walk(item, into));
            }
        }
        if let Ok(tree) = serde_json::to_value(self) {
            walk(&tree, into);
        }
    }
}

impl std::fmt::Display for MissionOutcome {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.to_text())
    }
}

/// Reads an outcome file, refusing one that is not an object of a known state.
pub(super) fn read_outcome(bytes: &[u8], what: &str) -> std::io::Result<MissionOutcome> {
    MissionOutcome::from_text(bytes).map_err(|error| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("invalid {what}: {error}"),
        )
    })
}
