//! Deleting a settled Mission or Run in SQL: every row kept by it, in one transaction.

use std::io;

use super::briefs::filed_row;
use super::db::Tx;
use super::runs::{records, run_in};
use super::{SqlRegistry, to_json};
use crate::directorates::registry::purge::{
    PurgeError, PurgeStore, Removed, brief_revision, check_mission, check_run, kinds, run_revision,
};
use crate::directorates::registry::store::validate_registry_key;
use crate::directorates::registry::usage::{parse_ledger, without_run};

impl PurgeStore for SqlRegistry {
    fn mission_deleted(&self, mission_id: &str) -> io::Result<bool> {
        validate_registry_key(mission_id)?;
        self.read(|tx| tombstoned(tx, mission_id))
    }

    fn delete_mission(
        &self,
        mission_id: &str,
        expected_revision: Option<u64>,
    ) -> Result<Removed, PurgeError> {
        validate_registry_key(mission_id)?;
        let limits = self.current_limits();
        self.write(|tx, clock| {
            let row = tx
                .query_opt(
                    "SELECT brief, provenance, state, claims, outcome FROM ai6_briefs \
                     WHERE key = $1",
                    &[mission_id.into()],
                )?
                .ok_or(PurgeError::NotFound)?;
            let filed = filed_row(&row)?;
            let runs = records(tx, Some(mission_id), &limits.runs)?;
            let revision = brief_revision(&filed.state, filed.runs, filed.outcome.as_ref());
            check_mission(&filed.state, revision, expected_revision, &runs)?;

            let mut removed = Removed::new(
                filed.brief.operation.as_deref(),
                filed.brief.handle.as_deref(),
            );
            let run_ids: Vec<String> = runs.iter().map(|run| run.id.clone()).collect();
            for run in &run_ids {
                removed.add(
                    kinds::CONTEXTS,
                    tx.execute(
                        "DELETE FROM ai6_run_contexts WHERE run = $1",
                        &[run.as_str().into()],
                    )?,
                );
            }
            removed.add(
                kinds::FINAL_REPORTS,
                tx.execute(
                    "DELETE FROM ai6_final_reports WHERE mission_id = $1",
                    &[mission_id.into()],
                )?,
            );
            removed.add(
                kinds::RUNS,
                tx.execute(
                    "DELETE FROM ai6_runs WHERE mission_id = $1",
                    &[mission_id.into()],
                )?,
            );
            removed.add(
                kinds::LEDGER_LINES,
                tx.execute(
                    "DELETE FROM ai6_run_ledger_lines WHERE mission = $1",
                    &[mission_id.into()],
                )?,
            );
            for (kind, sql) in [
                (
                    kinds::LEDGERS,
                    "DELETE FROM ai6_run_ledgers WHERE mission = $1",
                ),
                (
                    kinds::APPROVALS,
                    "DELETE FROM ai6_approvals WHERE mission = $1",
                ),
                (
                    kinds::REVIEWS,
                    "DELETE FROM ai6_mission_reviews WHERE mission_id = $1",
                ),
                (
                    kinds::ISSUE_LINKS,
                    "DELETE FROM ai6_mission_issues WHERE mission_id = $1",
                ),
                (
                    kinds::ISSUE_QUESTIONS,
                    "DELETE FROM ai6_issue_questions WHERE mission_id = $1",
                ),
                (
                    kinds::ISSUE_REPLIES,
                    "DELETE FROM ai6_issue_replies WHERE mission_id = $1",
                ),
                (
                    kinds::ISSUE_PROPOSALS,
                    "DELETE FROM ai6_issue_proposals WHERE mission_id = $1",
                ),
            ] {
                removed.add(kind, tx.execute(sql, &[mission_id.into()])?);
            }
            removed.add(
                kinds::LEASES,
                tx.execute(
                    "DELETE FROM ai6_brief_leases WHERE key = $1",
                    &[mission_id.into()],
                )?,
            );
            removed.add(
                kinds::BRIEFS,
                tx.execute(
                    "DELETE FROM ai6_briefs WHERE key = $1",
                    &[mission_id.into()],
                )?,
            );
            removed.add(
                kinds::TOMBSTONES,
                tx.execute(
                    "INSERT INTO ai6_mission_tombstones (mission_id, operation, handle, revision) \n                     VALUES ($1, $2, $3, $4) ON CONFLICT (mission_id) DO NOTHING",
                    &[
                        mission_id.into(),
                        filed.brief.operation.as_deref().unwrap_or("").into(),
                        filed.brief.handle.as_deref().unwrap_or("").into(),
                        clock.into(),
                    ],
                )?,
            );
            Ok(removed)
        })
    }

    fn delete_run(
        &self,
        run_id: &str,
        expected_revision: Option<u64>,
    ) -> Result<Removed, PurgeError> {
        validate_registry_key(run_id)?;
        let limits = self.current_limits();
        self.write(|tx, revision| {
            let record = run_in(tx, run_id, &limits.runs)?.ok_or(PurgeError::NotFound)?;
            check_run(&record, run_revision(&record)?, expected_revision)?;
            let mut removed = Removed::new(record.operation.as_deref(), record.handle.as_deref());
            let operation = record.operation.as_deref().unwrap_or("");
            if let Some(row) = tx.query_opt(
                "SELECT ledger FROM ai6_usage WHERE operation = $1 AND mission = $2",
                &[operation.into(), record.mission_id.as_str().into()],
            )? {
                let mut usage = parse_ledger(row.text(0)?.as_bytes(), &limits.usage)?;
                if without_run(&mut usage, run_id) {
                    tx.execute(
                        "UPDATE ai6_usage SET ledger = $3, revision = $4 \
                         WHERE operation = $1 AND mission = $2",
                        &[
                            operation.into(),
                            record.mission_id.as_str().into(),
                            to_json(&usage)?.into(),
                            revision.into(),
                        ],
                    )?;
                    removed.add(kinds::USAGE, 1);
                }
            }
            removed.add(
                kinds::CONTEXTS,
                tx.execute(
                    "DELETE FROM ai6_run_contexts WHERE run = $1",
                    &[run_id.into()],
                )?,
            );
            removed.add(
                kinds::FINAL_REPORTS,
                tx.execute(
                    "DELETE FROM ai6_final_reports WHERE run_id = $1",
                    &[run_id.into()],
                )?,
            );
            removed.add(
                kinds::RUNS,
                tx.execute("DELETE FROM ai6_runs WHERE run_id = $1", &[run_id.into()])?,
            );
            Ok(removed)
        })
    }
}

/// Whether the Mission `key` was deleted, inside the caller's transaction.
pub(super) fn tombstoned(tx: &mut Tx<'_>, key: &str) -> io::Result<bool> {
    Ok(tx
        .query_opt(
            "SELECT 1 FROM ai6_mission_tombstones WHERE mission_id = $1",
            &[key.into()],
        )?
        .is_some())
}
