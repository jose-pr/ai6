//! Deleting a settled Mission or Run, and every record the Registry keeps by it.
//!
//! [`PurgeStore::delete_mission`] and [`PurgeStore::delete_run`] are the one place that knows
//! each table or directory a Mission or a Run touches. A Mission goes only once it is settled
//! (its brief is done or failed) and none of its Runs is live, a Run only once it has ended or
//! been lost. A caller that read the record names its [revision](PurgeStore::mission_revision)
//! and is refused when the record has moved on since.
//!
//! The Operation's Mission counter stays as it is, so a handle is never given again. So do the
//! handles and the entries that named the Mission (a tracker item, a Sleeper window, a review):
//! a tombstone says the Mission was deleted, so intake finds them handled and never files them
//! again as a new Mission. A Mission's usage ledger stays too, so what it spent still counts
//! toward the Operation's budgets. The audit log and the timeline are never touched: they are
//! the record that the Mission existed.
//!
//! The SQL Registry removes everything in one transaction. The file Registry holds its lock
//! for the whole delete and removes what depends on the brief first and the brief last, so a
//! delete that stops half way is repeated to the end.

use std::collections::BTreeMap;
use std::fmt;
use std::io;

use serde::{Deserialize, Serialize};

use super::runs::{RunRecord, RunStore};
use super::store::{BriefSearch, BriefStore, FileRegistry, validate_registry_key};
use crate::bounds::Limit;

/// The kinds of record a delete counts in [`Removed`].
pub mod kinds {
    /// The Mission's brief, in whatever state it was.
    pub const BRIEFS: &str = "briefs";
    /// The lease of a claimed brief.
    pub const LEASES: &str = "leases";
    /// The tombstone left in its place, which keeps its handles and entries from being used again.
    pub const TOMBSTONES: &str = "tombstones";
    /// Issues linked to the Mission.
    pub const ISSUE_LINKS: &str = "issue_links";
    /// Questions Agents asked on the linked issues.
    pub const ISSUE_QUESTIONS: &str = "issue_questions";
    /// Comments from the linked issues.
    pub const ISSUE_REPLIES: &str = "issue_replies";
    /// Issues the Mission's Agents proposed.
    pub const ISSUE_PROPOSALS: &str = "issue_proposals";
    /// Reviews, one per gate.
    pub const REVIEWS: &str = "reviews";
    /// Green ink requests and their decisions.
    pub const APPROVALS: &str = "approvals";
    /// Run records.
    pub const RUNS: &str = "runs";
    /// What each Run's Agent said last.
    pub const FINAL_REPORTS: &str = "final_reports";
    /// Each Run's harness context.
    pub const CONTEXTS: &str = "contexts";
    /// The Mission's Run ledger.
    pub const LEDGERS: &str = "ledgers";
    /// The lines of that ledger.
    pub const LEDGER_LINES: &str = "ledger_lines";
    /// A Run's share of its Mission's usage ledger (a Mission's own ledger stays).
    pub const USAGE: &str = "usage";
}

/// What a delete took out, by kind of record (see [`kinds`]); a kind with nothing removed is
/// absent.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removed {
    /// The Operation the Mission belonged to, when its brief named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    /// The Mission's handle when it went, or the Run's Mission's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    /// The number removed of each kind of record.
    pub counts: BTreeMap<String, u64>,
}

impl Removed {
    /// How many of `kind` went.
    pub fn count(&self, kind: &str) -> u64 {
        self.counts.get(kind).copied().unwrap_or(0)
    }

    /// How many records went in all.
    pub fn total(&self) -> u64 {
        self.counts.values().sum()
    }

    pub(super) fn new(operation: Option<&str>, handle: Option<&str>) -> Self {
        Self {
            operation: operation.map(str::to_owned),
            handle: handle.map(str::to_owned),
            counts: BTreeMap::new(),
        }
    }

    pub(super) fn add(&mut self, kind: &str, count: u64) {
        if count > 0 {
            *self.counts.entry(kind.to_owned()).or_default() += count;
        }
    }
}

/// Why a delete did not happen.
#[non_exhaustive]
#[derive(Debug)]
pub enum PurgeError {
    /// The Registry has no such Mission or Run.
    NotFound,
    /// The Mission is queued or working, or one of its Runs is live; the reason says which.
    Unsettled(String),
    /// The record has moved on from the revision the delete was made from.
    Changed {
        /// The revision it is at.
        revision: u64,
    },
    /// The Registry could not be read or written.
    Io(io::Error),
}

impl fmt::Display for PurgeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => formatter.write_str("the Registry has no such record"),
            Self::Unsettled(reason) => formatter.write_str(reason),
            Self::Changed { revision } => {
                write!(formatter, "the record has moved on to revision {revision}")
            }
            Self::Io(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for PurgeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for PurgeError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<PurgeError> for io::Error {
    fn from(error: PurgeError) -> Self {
        match error {
            PurgeError::NotFound => Self::new(io::ErrorKind::NotFound, error.to_string()),
            PurgeError::Unsettled(_) | PurgeError::Changed { .. } => {
                Self::new(io::ErrorKind::WouldBlock, error.to_string())
            }
            PurgeError::Io(error) => error,
        }
    }
}

/// Deletes of settled Missions and Runs.
pub trait PurgeStore: BriefStore + RunStore {
    /// Deletes the settled Mission `mission_id` with its Runs, ledger, usage, handles, issue
    /// links, reviews, proposals, final reports, green ink requests and every other record
    /// kept by it, and says what went. The Operation's counter and the audit log stay.
    ///
    /// `expected_revision`, when given, is what [`mission_revision`](Self::mission_revision)
    /// answered when the caller read the Mission.
    ///
    /// # Errors
    ///
    /// [`PurgeError::NotFound`] for a Mission the Registry does not have;
    /// [`PurgeError::Unsettled`] while its brief is queued, held or claimed or a Run of it is
    /// live; [`PurgeError::Changed`] for a stale revision; otherwise Registry I/O failures.
    fn delete_mission(
        &self,
        mission_id: &str,
        expected_revision: Option<u64>,
    ) -> Result<Removed, PurgeError>;

    /// Deletes the ended or lost Run `run_id` with its final report, harness context and share
    /// of the usage ledger. Its Mission stays, as does the Mission's Run ledger.
    ///
    /// # Errors
    ///
    /// As [`delete_mission`](Self::delete_mission), for a Run that is live.
    fn delete_run(
        &self,
        run_id: &str,
        expected_revision: Option<u64>,
    ) -> Result<Removed, PurgeError>;

    /// Whether the Mission `mission_id` was deleted: its tombstone is there. `Ok(false)` only when
    /// the Registry reads its records and has none; a record it cannot read is an error. A Registry
    /// that answers empty for everything (a new or wrong one) says `false`.
    ///
    /// # Errors
    ///
    /// Returns an error when the Registry cannot be read.
    fn mission_deleted(&self, mission_id: &str) -> io::Result<bool>;

    /// Where the Mission `mission_id` stands: a number that changes whenever its state, the
    /// count of its claims or its outcome does. `None` when the Registry has no such Mission.
    ///
    /// # Errors
    ///
    /// Returns an error when the Registry cannot be read.
    fn mission_revision(&self, mission_id: &str) -> io::Result<Option<u64>> {
        Ok(self
            .filed_brief(mission_id)?
            .map(|filed| brief_revision(&filed.state, filed.runs, filed.outcome.as_ref())))
    }

    /// Where the Run `run_id` stands: a number that changes whenever its record does. `None`
    /// when the Registry has no such Run.
    ///
    /// # Errors
    ///
    /// Returns an error when the Registry cannot be read.
    fn run_revision(&self, run_id: &str) -> io::Result<Option<u64>> {
        self.run(run_id)?
            .map(|record| run_revision(&record))
            .transpose()
    }

    /// The done and failed Missions of `operation` that settled before the Unix time `cutoff`,
    /// oldest first, at most `most` of them (`more` says whether others were due too).
    ///
    /// A Mission settled when its last Run closed, or when its brief was created when it never
    /// had a Run. One whose brief names neither is never due. A Mission with a Run still live is
    /// passed over: a delete would refuse it.
    ///
    /// # Errors
    ///
    /// Returns an error when the Registry cannot be read.
    fn settled_before(
        &self,
        operation: &str,
        cutoff: f64,
        most: Limit,
    ) -> io::Result<(Vec<Due>, bool)> {
        let mut settled = Vec::new();
        for state in ["done", "failed"] {
            let search = BriefSearch {
                operation: Some(operation.to_owned()),
                state: Some(state.to_owned()),
                ..BriefSearch::default()
            };
            settled.extend(self.search_briefs(&search, usize::MAX)?);
        }
        if settled.is_empty() {
            return Ok((Vec::new(), false));
        }
        let mut closed: BTreeMap<String, Option<f64>> = BTreeMap::new();
        for run in self.runs()? {
            let entry = closed.entry(run.mission_id).or_insert(Some(0.0));
            // One Run that has not closed keeps the Mission, as does one with no time.
            *entry = match (*entry, run.status.is_closed(), run.closed_at) {
                (Some(latest), true, Some(at)) => Some(latest.max(at)),
                _ => None,
            };
        }
        let mut due: Vec<Due> = settled
            .into_iter()
            .filter_map(|filed| {
                let mission_id = filed.brief.key();
                let settled_at = match closed.get(&mission_id) {
                    Some(Some(at)) => *at,
                    Some(None) => return None,
                    None => created_at(&filed.brief.created)?,
                };
                (settled_at < cutoff).then(|| Due {
                    handle: filed.brief.shown_handle(),
                    mission_id,
                    settled_at,
                })
            })
            .collect();
        due.sort_by(|left, right| {
            left.settled_at
                .total_cmp(&right.settled_at)
                .then_with(|| left.mission_id.cmp(&right.mission_id))
        });
        let more = !most.allows(due.len());
        due.truncate(most.or_max());
        Ok((due, more))
    }
}

/// A settled Mission that has been kept as long as its Operation keeps them.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Due {
    /// The Mission's UID.
    pub mission_id: String,
    /// The handle it shows.
    pub handle: String,
    /// When it settled, as Unix seconds.
    pub settled_at: f64,
}

/// A brief's creation time as Unix seconds, when it is a valid RFC 3339 time.
fn created_at(created: &str) -> Option<f64> {
    time::OffsetDateTime::parse(created, &time::format_description::well_known::Rfc3339)
        .ok()
        .map(|at| at.unix_timestamp() as f64)
}

/// The 53 bits of a hash a JSON number carries exactly.
const REVISION_BITS: u64 = (1 << 53) - 1;

fn fnv(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash & REVISION_BITS
}

/// The revision of a brief filed in `state`, claimed `claims` times, with `outcome`.
pub fn brief_revision(
    state: &str,
    claims: u32,
    outcome: Option<&super::outcome::MissionOutcome>,
) -> u64 {
    let outcome = outcome.map(ToString::to_string).unwrap_or_default();
    fnv(format!("{state}\n{claims}\n{outcome}").as_bytes())
}

/// The revision of a Run record.
///
/// # Errors
///
/// Returns an error when the record cannot be written as JSON.
pub fn run_revision(record: &RunRecord) -> io::Result<u64> {
    serde_json::to_vec(record)
        .map(|bytes| fnv(&bytes))
        .map_err(io::Error::other)
}

/// Whether the brief state `state` is a finished one.
pub(super) fn settled(state: &str) -> bool {
    matches!(state, "done" | "failed")
}

/// Refuses a Mission that is not settled, or whose revision is not `expected`.
pub(super) fn check_mission(
    state: &str,
    revision: u64,
    expected: Option<u64>,
    runs: &[RunRecord],
) -> Result<(), PurgeError> {
    if !settled(state) {
        return Err(PurgeError::Unsettled(format!(
            "the Mission is {state}, and only a done or failed Mission is deleted"
        )));
    }
    if let Some(live) = runs.iter().find(|run| !run.status.is_closed()) {
        return Err(PurgeError::Unsettled(format!(
            "the Mission's Run {} is still live",
            live.id
        )));
    }
    check_revision(revision, expected)
}

/// Refuses a Run that is live, or whose revision is not `expected`.
pub(super) fn check_run(
    record: &RunRecord,
    revision: u64,
    expected: Option<u64>,
) -> Result<(), PurgeError> {
    if !record.status.is_closed() {
        return Err(PurgeError::Unsettled(
            "the Run is live, and only an ended or lost Run is deleted".to_owned(),
        ));
    }
    check_revision(revision, expected)
}

fn check_revision(revision: u64, expected: Option<u64>) -> Result<(), PurgeError> {
    match expected {
        Some(expected) if expected != revision => Err(PurgeError::Changed { revision }),
        _ => Ok(()),
    }
}

impl PurgeStore for FileRegistry {
    fn mission_deleted(&self, mission_id: &str) -> io::Result<bool> {
        validate_registry_key(mission_id)?;
        let _lock = self.lock()?;
        self.tombstoned_locked(mission_id)
    }

    fn delete_mission(
        &self,
        mission_id: &str,
        expected_revision: Option<u64>,
    ) -> Result<Removed, PurgeError> {
        validate_registry_key(mission_id)?;
        let _lock = self.lock()?;
        let filed = self.filed_brief(mission_id)?.ok_or(PurgeError::NotFound)?;
        let runs: Vec<RunRecord> = self
            .runs_locked()?
            .into_iter()
            .filter(|run| run.mission_id == mission_id)
            .collect();
        let revision = brief_revision(&filed.state, filed.runs, filed.outcome.as_ref());
        check_mission(&filed.state, revision, expected_revision, &runs)?;

        let operation = filed.brief.operation.as_deref();
        let mut removed = Removed::new(operation, filed.brief.handle.as_deref());
        for run in &runs {
            let (record, report) = self.purge_run_locked(&run.id)?;
            removed.add(kinds::RUNS, u64::from(record));
            removed.add(kinds::FINAL_REPORTS, u64::from(report));
            removed.add(
                kinds::CONTEXTS,
                u64::from(self.purge_context_locked(&run.id)?),
            );
        }
        let (ledger, lines) = self.purge_ledger_locked(mission_id)?;
        removed.add(kinds::LEDGERS, u64::from(ledger));
        removed.add(kinds::LEDGER_LINES, lines);
        if let Some(operation) = operation {
            removed.add(
                kinds::APPROVALS,
                self.purge_approvals_locked(operation, mission_id)?,
            );
        }
        removed.add(kinds::REVIEWS, self.purge_reviews_locked(mission_id)?);
        let issues = self.purge_issues_locked(mission_id)?;
        removed.add(kinds::ISSUE_LINKS, issues.links);
        removed.add(kinds::ISSUE_QUESTIONS, issues.questions);
        removed.add(kinds::ISSUE_REPLIES, issues.replies);
        removed.add(kinds::ISSUE_PROPOSALS, issues.proposals);
        self.tombstone_locked(mission_id, operation, filed.brief.handle.as_deref())?;
        removed.add(kinds::TOMBSTONES, 1);
        // The brief goes last: while it stays, a delete that stopped half way can be repeated.
        let (briefs, leases) = self.purge_brief_locked(mission_id)?;
        removed.add(kinds::BRIEFS, briefs);
        removed.add(kinds::LEASES, leases);
        Ok(removed)
    }

    fn delete_run(
        &self,
        run_id: &str,
        expected_revision: Option<u64>,
    ) -> Result<Removed, PurgeError> {
        validate_registry_key(run_id)?;
        let _lock = self.lock()?;
        let record = super::runs::read_run(&self.run_path(run_id), &self.current_limits().runs)?
            .ok_or(PurgeError::NotFound)?;
        check_run(&record, run_revision(&record)?, expected_revision)?;
        let mut removed = Removed::new(record.operation.as_deref(), record.handle.as_deref());
        removed.add(
            kinds::USAGE,
            u64::from(self.purge_run_usage_locked(
                record.operation.as_deref(),
                &record.mission_id,
                run_id,
            )?),
        );
        removed.add(
            kinds::CONTEXTS,
            u64::from(self.purge_context_locked(run_id)?),
        );
        let (run, report) = self.purge_run_locked(run_id)?;
        removed.add(kinds::RUNS, u64::from(run));
        removed.add(kinds::FINAL_REPORTS, u64::from(report));
        Ok(removed)
    }
}

#[cfg(test)]
#[path = "purge_tests.rs"]
mod tests;
