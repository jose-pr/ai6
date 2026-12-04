//! An Operation's Sleepers as a person reads them, the verbs that change one, and what each
//! answers.

use serde::{Deserialize, Serialize};

/// The last window of a Sleeper that fired, and what became of its Mission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastWindow {
    /// The window's label: a scheduled one (`20261025T0300Z`), an event's (`event-…`) or one an
    /// operator ran by hand (`manual-…`).
    pub window: String,
    /// When its brief was queued, as Unix seconds.
    pub fired_at: Option<i64>,
    /// The Mission it made, by UID.
    pub mission_id: String,
    /// The Mission's handle.
    pub handle: String,
    /// The Mission's state in the Registry: `new`, `held`, `claimed`, `done` or `failed`.
    pub state: String,
    /// What the Registry filed as the outcome's reason, once it finished.
    pub reason: Option<String>,
}

/// What starts a Sleeper's briefs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SleeperTrigger {
    /// Its cron schedule.
    Schedule,
    /// An event it waits for.
    Event,
}

/// Whether an operator approved a Sleeper's definition as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SleeperAuthorization {
    /// This exact definition.
    Authorized,
    /// Edited since it was authorized.
    Changed,
    /// Never authorized.
    Waiting,
}

/// One Sleeper as the Operation's roster and the Registry say it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleeperView {
    /// Its name.
    pub name: String,
    /// What each brief is called.
    pub title: String,
    /// `schedule` or `event`.
    pub trigger: SleeperTrigger,
    /// The five cron fields, UTC; empty for an event order.
    pub schedule: String,
    /// The event it waits for (`source:PROVIDER:EVENT`), when it runs on one.
    pub on: Option<String>,
    /// The Agent that takes it, when always the same one.
    pub agent: Option<String>,
    /// The role it asks for, when no one Agent is named.
    pub role: Option<String>,
    /// The Stations its briefs are limited to; empty adds no limit.
    pub stations: Vec<String>,
    /// One standing Mission, each window a Run of it.
    pub standing: bool,
    /// Each window's Run resumes the last one's.
    pub resume: bool,
    /// Whether an operator has not stopped it (`false` while disabled).
    pub enabled: bool,
    /// `authorized` (this exact definition), `changed` (edited since it was) or `waiting`.
    pub authorization: SleeperAuthorization,
    /// Who authorized it, while an approval stands.
    pub authorized_by: Option<String>,
    /// The next scheduled window, as Unix seconds; none for an event order.
    pub next_window: Option<i64>,
    /// The last window that fired, newest brief first.
    pub last: Option<LastWindow>,
    /// Why the latest scheduled window has not fired, when it has not.
    pub not_fired: Option<String>,
    /// Whether a run now is waiting for the Run in flight to be superseded.
    pub run_now_waiting: bool,
}

/// The Sleepers of one Operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleeperList {
    /// The Operation.
    pub operation_id: String,
    /// Its Sleepers by name.
    pub sleepers: Vec<SleeperView>,
}

/// What a verb left a Sleeper as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SleeperVerbState {
    /// Its definition stands approved.
    Authorized,
    /// The approval was withdrawn.
    Revoked,
    /// It mints no briefs.
    Disabled,
    /// It mints briefs again.
    Enabled,
}

/// What a Sleeper is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleeperState {
    /// The Operation.
    pub operation_id: String,
    /// The Sleeper's name.
    pub name: String,
    /// What the verb left it as.
    pub state: SleeperVerbState,
}

/// The body of a run now.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FireRequest {
    /// End the standing Mission's Run in flight first.
    #[serde(default)]
    pub supersede: bool,
}

/// Whether a run now fired or waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SleeperFiring {
    /// Its brief is queued.
    Fired,
    /// The Run in flight is being superseded first.
    Waiting,
}

/// What a run now came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleeperFired {
    /// The Operation.
    pub operation_id: String,
    /// The Sleeper's name.
    pub name: String,
    /// `fired` (its brief is queued) or `waiting` (the Run in flight is being superseded first).
    pub state: SleeperFiring,
    /// The manual window's label.
    pub window: String,
}

impl SleeperAuthorization {
    /// The wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Authorized => "authorized",
            Self::Changed => "changed",
            Self::Waiting => "waiting",
        }
    }
}

impl SleeperVerbState {
    /// The wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Authorized => "authorized",
            Self::Revoked => "revoked",
            Self::Disabled => "disabled",
            Self::Enabled => "enabled",
        }
    }
}

impl SleeperFiring {
    /// The wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fired => "fired",
            Self::Waiting => "waiting",
        }
    }
}
