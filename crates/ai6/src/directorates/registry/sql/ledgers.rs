//! Each Mission's Run ledger in SQL: one row for its header and counters, one row per line.

use std::io;

use super::{SqlRegistry, row_limit};
use crate::directorates::registry::ledgers::{LedgerWrite, RunLedger, RunLedgerStore, cut_point};
use crate::directorates::registry::store::invalid_data;

fn count(value: i64) -> io::Result<u64> {
    u64::try_from(value).map_err(|error| invalid_data(error.to_string()))
}

impl RunLedgerStore for SqlRegistry {
    fn append_run_ledger(&self, write: &LedgerWrite<'_>) -> io::Result<()> {
        let limits = self.current_limits().ledgers.clone();
        write.validate(limits.line_bytes)?;
        self.write(|tx, revision| {
            let (mut next, mut bytes, mut cut) = match tx.query_opt(
                "SELECT next_seq, bytes, cut FROM ai6_run_ledgers WHERE mission = $1",
                &[write.mission.into()],
            )? {
                Some(row) => (row.int(0)?, row.int(1)?, row.int(2)?),
                None => (0, 0, 0),
            };
            for line in write.lines {
                tx.execute(
                    "INSERT INTO ai6_run_ledger_lines (mission, seq, line, revision) \
                     VALUES ($1, $2, $3, $4)",
                    &[
                        write.mission.into(),
                        next.into(),
                        line.as_str().into(),
                        revision.into(),
                    ],
                )?;
                next += 1;
                bytes += i64::try_from(line.len() + 1).unwrap_or(i64::MAX);
            }
            if !limits
                .ledger_bytes
                .allows(usize::try_from(bytes).unwrap_or(usize::MAX))
            {
                let rows = tx.query(
                    "SELECT seq, line FROM ai6_run_ledger_lines WHERE mission = $1 ORDER BY seq",
                    &[write.mission.into()],
                )?;
                let mut seqs = Vec::with_capacity(rows.len());
                let mut lines = Vec::with_capacity(rows.len());
                for row in &rows {
                    seqs.push(row.int(0)?);
                    lines.push(row.text(1)?);
                }
                let first = cut_point(&lines, limits.ledger_bytes);
                if first > 0 {
                    tx.execute(
                        "DELETE FROM ai6_run_ledger_lines WHERE mission = $1 AND seq < $2",
                        &[write.mission.into(), seqs[first].into()],
                    )?;
                    bytes -= lines[..first]
                        .iter()
                        .map(|line| i64::try_from(line.len() + 1).unwrap_or(i64::MAX))
                        .sum::<i64>();
                    cut += i64::try_from(first).unwrap_or(i64::MAX);
                }
            }
            tx.execute(
                "INSERT INTO ai6_run_ledgers \
                 (mission, operation, header, updated_micros, cut, next_seq, bytes, revision) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
                 ON CONFLICT (mission) DO UPDATE SET operation = excluded.operation, \
                 header = excluded.header, updated_micros = excluded.updated_micros, \
                 cut = excluded.cut, next_seq = excluded.next_seq, bytes = excluded.bytes, \
                 revision = excluded.revision",
                &[
                    write.mission.into(),
                    write.operation.into(),
                    write.header.into(),
                    write.micros().into(),
                    cut.into(),
                    next.into(),
                    bytes.into(),
                    revision.into(),
                ],
            )?;
            let total = tx
                .query_opt("SELECT count(*) FROM ai6_run_ledgers", &[])?
                .map_or(Ok(0), |row| row.int(0))?;
            let excess = total.saturating_sub(row_limit(limits.ledgers));
            if excess > 0 {
                let gone = tx.query(
                    "SELECT mission FROM ai6_run_ledgers ORDER BY updated_micros, mission \
                     LIMIT $1",
                    &[excess.into()],
                )?;
                for row in gone {
                    let mission = row.text(0)?;
                    tx.execute(
                        "DELETE FROM ai6_run_ledger_lines WHERE mission = $1",
                        &[mission.as_str().into()],
                    )?;
                    tx.execute(
                        "DELETE FROM ai6_run_ledgers WHERE mission = $1",
                        &[mission.as_str().into()],
                    )?;
                }
            }
            Ok(())
        })
    }

    fn run_ledger(&self, mission: &str) -> io::Result<Option<RunLedger>> {
        let Some((head, rows)) = self.read(|tx| {
            let Some(head) = tx.query_opt(
                "SELECT operation, header, updated_micros, cut FROM ai6_run_ledgers \
                 WHERE mission = $1",
                &[mission.into()],
            )?
            else {
                return Ok::<_, io::Error>(None);
            };
            let rows = tx.query(
                "SELECT line FROM ai6_run_ledger_lines WHERE mission = $1 ORDER BY seq",
                &[mission.into()],
            )?;
            Ok::<_, io::Error>(Some((head, rows)))
        })?
        else {
            return Ok(None);
        };
        Ok(Some(RunLedger {
            mission: mission.to_owned(),
            operation: head.text(0)?,
            header: head.text(1)?,
            lines: rows
                .iter()
                .map(|row| row.text(0))
                .collect::<io::Result<_>>()?,
            cut: count(head.int(3)?)?,
            updated_at: head.int(2)? as f64 / 1_000_000.0,
        }))
    }
}
