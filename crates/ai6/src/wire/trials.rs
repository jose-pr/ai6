//! What a person sends to queue a trial and what the gateway answers.

use serde::{Deserialize, Serialize};

use crate::directorates::m::roster::RouteRef;
use crate::directorates::registry::trials::{Trial, TrialBudget, TrialGrader};

/// What a trial runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueWork {
    /// One case of a registered suite.
    Suite {
        /// The suite.
        suite: String,
        /// The case.
        case: String,
    },
    /// A replay of a recorded Mission.
    Replay {
        /// The Mission to replay.
        mission: String,
        /// The role to try.
        role: String,
        /// The budget.
        budget: TrialBudget,
        /// The grader.
        grader: TrialGrader,
    },
}

/// The body of `POST .../trials`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueTrial {
    /// The Agent to try.
    pub agent: String,
    /// The route to try.
    pub route: RouteRef,
    /// What to run.
    pub work: QueueWork,
}

/// What queueing a trial answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedTrial {
    /// The trial Mission's UID.
    pub mission_id: String,
    /// Its handle.
    pub handle: Option<String>,
    /// The trial as recorded.
    pub trial: Trial,
    /// What the trial is compared with.
    pub baseline: String,
}
