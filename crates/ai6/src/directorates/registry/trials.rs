//! Trial suites and the immutable instructions copied to each trial Mission.

use std::fs;
use std::io;
use std::num::{NonZeroU32, NonZeroU64};
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use super::store::{Brief, FileRegistry, invalid_data, validate_registry_key};
use crate::directorates::m::roster::RouteRef;

/// The reserved brief metadata key for a trial.
pub const TRIAL: &str = "ai6_trial";

/// The ceilings and estimate shown before a trial is queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialBudget {
    /// Maximum model turns reported by the handler.
    pub turns: NonZeroU32,
    /// Maximum input and output tokens together.
    pub tokens: NonZeroU64,
    /// Estimated spend in millionths of a US dollar, which the handler is also told as its
    /// cost cap where it takes one.
    pub estimate_micro_usd: u64,
    /// Wall-clock seconds the trial may run before it is stopped, whatever the handler reports.
    #[serde(default = "default_seconds")]
    pub seconds: NonZeroU64,
}

fn default_seconds() -> NonZeroU64 {
    NonZeroU64::new(600).expect("nonzero")
}

/// A deterministic check of a file produced in the trial's own workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialGrader {
    /// Path relative to the workspace, with no parent components.
    pub file: String,
    /// Exact expected UTF-8 content.
    pub equals: String,
}

impl TrialGrader {
    fn validate(&self) -> io::Result<()> {
        let mut parts = Path::new(&self.file).components().peekable();
        if self.file.contains(['\\', ':', '\0'])
            || parts.peek().is_none()
            || parts.any(|part| !matches!(part, Component::Normal(name) if name != ".git"))
        {
            return Err(invalid_data(
                "a trial grader needs a relative workspace file",
            ));
        }
        Ok(())
    }
}

/// One brief in a recorded suite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialCase {
    /// Stable name within the suite.
    pub id: String,
    /// Brief title.
    pub title: String,
    /// Brief instructions.
    pub body: String,
    /// Check of the result.
    pub grader: TrialGrader,
}

/// Repeatable briefs on an Operation's fixture checkout, testing a role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialSuite {
    /// Name of the suite within its Operation.
    pub id: String,
    /// Role the suite tests.
    pub role: String,
    /// Full Git object ID of the fixture baseline.
    pub commit: String,
    /// Budget per Mission.
    pub budget: TrialBudget,
    /// Briefs and their graders.
    pub cases: Vec<TrialCase>,
}

impl TrialSuite {
    pub(super) fn validate(&self) -> io::Result<()> {
        validate_registry_key(&self.id)?;
        validate_registry_key(&self.role)?;
        validate_commit(&self.commit)?;
        if self.cases.is_empty() {
            return Err(invalid_data("a trial suite needs at least one brief"));
        }
        let mut seen = std::collections::BTreeSet::new();
        for case in &self.cases {
            validate_registry_key(&case.id)?;
            case.grader.validate()?;
            if !seen.insert(&case.id) || case.title.trim().is_empty() {
                return Err(invalid_data(
                    "each trial brief needs a distinct ID and a title",
                ));
            }
        }
        Ok(())
    }
}

fn validate_commit(commit: &str) -> io::Result<()> {
    if matches!(commit.len(), 40 | 64) && commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(invalid_data(
            "a trial starting commit must be a full Git object ID",
        ))
    }
}

/// Trial metadata, fixed when its brief enters the Registry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trial {
    /// Test suite name, or absent for a replay.
    pub suite: Option<String>,
    /// Case within the suite, or the original Mission ID for a replay.
    pub case: String,
    /// Role being tested.
    pub role: String,
    /// Exact route to try.
    pub route: RouteRef,
    /// Starting commit when it was recorded.
    pub commit: Option<String>,
    /// Budget for this trial.
    pub budget: TrialBudget,
    /// Grader to run against the result.
    pub grader: TrialGrader,
}

impl Trial {
    /// Reads a trial marker. An unreadable marker refuses the brief.
    pub fn of(brief: &Brief) -> io::Result<Option<Self>> {
        let Some(value) = brief.data.get(TRIAL) else {
            return Ok(None);
        };
        let trial: Self = serde_json::from_value(value.clone()).map_err(io::Error::other)?;
        if let Some(suite) = &trial.suite {
            validate_registry_key(suite)?;
        }
        validate_registry_key(&trial.case)?;
        validate_registry_key(&trial.role)?;
        if let Some(commit) = &trial.commit {
            validate_commit(commit)?;
        }
        trial.grader.validate()?;
        Ok(Some(trial))
    }
}

/// Whether a durable brief marks this Mission as a trial.
///
/// # Errors
///
/// Any failure to read the brief. Outward paths must treat a read failure as a refusal.
pub fn marked(
    registry: &(impl super::store::BriefStore + ?Sized),
    mission: &str,
) -> io::Result<bool> {
    Ok(registry
        .filed_brief(mission)?
        .is_some_and(|filed| filed.brief.data.contains_key(TRIAL)))
}

/// Immutable trial suites scoped to their Operation.
pub trait TrialStore {
    /// Records a new suite. An existing ID is never overwritten.
    fn put_trial_suite(&self, operation: &str, suite: &TrialSuite) -> io::Result<()>;

    /// Reads the suite in this Operation, if present.
    fn trial_suite(&self, operation: &str, id: &str) -> io::Result<Option<TrialSuite>>;

    /// Lists suites by ID in this Operation.
    fn trial_suites(&self, operation: &str) -> io::Result<Vec<TrialSuite>>;
}

impl TrialStore for FileRegistry {
    fn put_trial_suite(&self, operation: &str, suite: &TrialSuite) -> io::Result<()> {
        validate_registry_key(operation)?;
        suite.validate()?;
        let bytes = serde_json::to_vec(suite).map_err(io::Error::other)?;
        let _lock = self.lock()?;
        let path = self
            .root
            .join("trial-suites")
            .join(operation)
            .join(format!("{}.json", suite.id));
        if path.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "trial suite already exists",
            ));
        }
        self.write_atomic(&path, &bytes)
    }

    fn trial_suite(&self, operation: &str, id: &str) -> io::Result<Option<TrialSuite>> {
        validate_registry_key(operation)?;
        validate_registry_key(id)?;
        match fs::read(
            self.root
                .join("trial-suites")
                .join(operation)
                .join(format!("{id}.json")),
        ) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn trial_suites(&self, operation: &str) -> io::Result<Vec<TrialSuite>> {
        validate_registry_key(operation)?;
        let entries = match fs::read_dir(self.root.join("trial-suites").join(operation)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut suites = Vec::new();
        for entry in entries {
            let suite = serde_json::from_slice::<TrialSuite>(&fs::read(entry?.path())?)
                .map_err(io::Error::other)?;
            suites.push(suite);
        }
        suites.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(suites)
    }
}

#[cfg(test)]
pub(crate) fn example_suite() -> TrialSuite {
    serde_json::from_str(include_str!("../../../../../examples/trials/suite.json")).unwrap()
}

#[cfg(test)]
pub(crate) fn example_trial() -> Trial {
    let suite = example_suite();
    Trial {
        suite: Some(suite.id),
        case: suite.cases[0].id.clone(),
        role: suite.role,
        route: RouteRef::new("mock", Some("stand-in".to_owned()), None),
        commit: Some(suite.commit),
        budget: suite.budget,
        grader: suite.cases[0].grader.clone(),
    }
}

#[cfg(test)]
pub(crate) fn mark_example(brief: &mut Brief) {
    brief.data.insert(
        TRIAL.to_owned(),
        serde_json::to_value(example_trial()).unwrap(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::registry::suite::{Store, backend_tests};

    fn trial_suites_are_immutable_and_operation_scoped(store: &dyn Store) {
        let registry = store.handle();
        let suite = example_suite();
        registry.put_trial_suite("G", &suite).unwrap();
        assert_eq!(
            registry.trial_suite("G", &suite.id).unwrap(),
            Some(suite.clone())
        );
        assert_eq!(registry.trial_suites("G").unwrap(), vec![suite.clone()]);
        assert!(registry.trial_suites("H").unwrap().is_empty());
        assert_eq!(
            registry.put_trial_suite("G", &suite).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
    }

    backend_tests!(trial_suites_are_immutable_and_operation_scoped);
}
