//! Reports in SQL: one row per Report holding its record as JSON beside what a list filters and
//! orders by, one row per link, and one row per rated source.

use std::io;

use super::db::{Dialect, Tx, Value};
use super::{SqlRegistry, from_json, to_json};
use crate::directorates::registry::knowledge::{Held, check_room, index_words};
use crate::directorates::registry::reports::{
    KNOWN_KINDS, Report, ReportChange, ReportClearance, ReportFilter, ReportSource, ReportState,
    ReportStore, SourceRating, apply_change, check_rate, closed_before, parse_report, report_bytes,
    window_start,
};
use crate::directorates::registry::store::{invalid_data, validate_registry_key};

/// Writes `report`'s row, its links and its words, replacing what it had.
pub(super) fn put(
    registry: &SqlRegistry,
    tx: &mut Tx<'_>,
    report: &Report,
    text: String,
    revision: i64,
) -> io::Result<()> {
    tx.execute(
        "DELETE FROM ai6_report_links WHERE report_id = $1",
        &[report.id.as_str().into()],
    )?;
    tx.execute(
        "DELETE FROM ai6_reports WHERE id = $1",
        &[report.id.as_str().into()],
    )?;
    let words = index_words(report, registry.current_limits().reports.index_bytes);
    tx.execute(
        "INSERT INTO ai6_reports \
         (id, scope, state, kind, run_id, source_key, priority, deadline, credibility, \
          created, updated, record, revision, words) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
        &[
            report.id.as_str().into(),
            report.scope.to_string().into(),
            report.state.as_str().into(),
            report.kind.as_str().into(),
            report.filer.run().unwrap_or_default().into(),
            report.filer.source_key().into(),
            report.priority.as_deref().unwrap_or_default().into(),
            report.deadline.map_or(Value::Null, Value::from),
            report
                .credibility
                .map_or(Value::Null, |credibility| i64::from(credibility).into()),
            report.created.into(),
            report.updated.into(),
            text.into(),
            revision.into(),
            words.as_str().into(),
        ],
    )?;
    set_search_words(registry, tx, &report.id, &words)?;
    for link in &report.links {
        tx.execute(
            "INSERT INTO ai6_report_links (report_id, kind, target) VALUES ($1, $2, $3) \
             ON CONFLICT (report_id, kind, target) DO NOTHING",
            &[
                report.id.as_str().into(),
                link.kind.as_str().into(),
                link.id.as_str().into(),
            ],
        )?;
    }
    Ok(())
}

/// Keeps a Report's words where its backend looks for them, in the transaction writing it.
fn set_search_words(
    registry: &SqlRegistry,
    tx: &mut Tx<'_>,
    id: &str,
    words: &str,
) -> io::Result<()> {
    match registry.db.dialect() {
        #[cfg(feature = "sqlite")]
        Dialect::Sqlite => {
            tx.execute("DELETE FROM ai6_reports_search WHERE id = $1", &[id.into()])?;
            tx.execute(
                "INSERT INTO ai6_reports_search (id, words) VALUES ($1, $2)",
                &[id.into(), words.into()],
            )?;
        }
        // The generated column indexes the words written with the row.
        #[cfg(feature = "postgres")]
        Dialect::Postgres => {
            let _ = (tx, id, words);
        }
    }
    Ok(())
}

/// Removes the search rows of the closed Reports that `stale` (`updated`, `state`) selects,
/// before those Reports go.
fn drop_search_words(registry: &SqlRegistry, tx: &mut Tx<'_>, stale: &[Value]) -> io::Result<()> {
    match registry.db.dialect() {
        #[cfg(feature = "sqlite")]
        Dialect::Sqlite => {
            tx.execute(
                "DELETE FROM ai6_reports_search WHERE id IN \
                 (SELECT id FROM ai6_reports WHERE updated < $1 AND state = $2)",
                stale,
            )?;
        }
        #[cfg(feature = "postgres")]
        Dialect::Postgres => {
            let _ = (tx, stale);
        }
    }
    Ok(())
}

impl SqlRegistry {
    /// Files `report`. A historical filing is a recovery of past work, not an Agent filing now:
    /// it skips the rate window and prunes nothing, and the count and size bounds still apply.
    fn insert_report(&self, report: &Report, historical: bool) -> io::Result<()> {
        let limits = &self.current_limits().reports;
        report.validate(limits)?;
        let text = String::from_utf8(report_bytes(report, limits)?).map_err(io::Error::other)?;
        let scope = report.scope.to_string();
        self.write(|tx, revision| {
            if tx
                .query_opt(
                    "SELECT id FROM ai6_reports WHERE id = $1",
                    &[report.id.as_str().into()],
                )?
                .is_some()
            {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "a report with this ID exists",
                ));
            }
            if !historical {
                let recent = tx
                    .query(
                        "SELECT run_id FROM ai6_reports \
                         WHERE scope = $1 AND created >= $2 AND run_id <> ''",
                        &[
                            scope.as_str().into(),
                            window_start(limits, report.created).into(),
                        ],
                    )?
                    .iter()
                    .map(|row| row.text(0))
                    .collect::<io::Result<Vec<_>>>()?;
                check_rate(limits, report, &recent)?;
            }
            if let Some(before) = (!historical)
                .then(|| closed_before(limits, report.created))
                .flatten()
            {
                let stale = [before.into(), ReportState::Closed.as_str().into()];
                drop_search_words(self, tx, &stale)?;
                tx.execute(
                    "DELETE FROM ai6_report_versions WHERE id IN \
                     (SELECT id FROM ai6_reports WHERE updated < $1 AND state = $2)",
                    &stale,
                )?;
                tx.execute(
                    "DELETE FROM ai6_report_links WHERE report_id IN \
                     (SELECT id FROM ai6_reports WHERE updated < $1 AND state = $2)",
                    &stale,
                )?;
                tx.execute(
                    "DELETE FROM ai6_reports WHERE updated < $1 AND state = $2",
                    &stale,
                )?;
            }
            let count = tx
                .query_opt("SELECT count(*) FROM ai6_reports", &[])?
                .map_or(Ok(0), |row| row.int(0))?;
            if !limits.reports.allows(count + 1) {
                return Err(invalid_data("too many reports"));
            }
            let held = known_held(tx, &scope)?;
            check_room(limits, report, held, None)?;
            put(self, tx, report, text, revision)
        })
    }
}

impl ReportStore for SqlRegistry {
    fn file_report(&self, report: &Report) -> io::Result<()> {
        self.insert_report(report, false)
    }

    fn file_historical_report(&self, report: &Report) -> io::Result<()> {
        self.insert_report(report, true)
    }

    fn report(&self, id: &str) -> io::Result<Option<Report>> {
        validate_registry_key(id)?;
        self.read(|tx| {
            tx.query_opt("SELECT record FROM ai6_reports WHERE id = $1", &[id.into()])?
                .map(|row| from_json(&row.text(0)?, "report"))
                .transpose()
        })
    }

    fn reports(&self, filter: &ReportFilter) -> io::Result<Vec<Report>> {
        let limits = &self.current_limits().reports;
        let mut clauses: Vec<String> = Vec::new();
        let mut params: Vec<Value> = Vec::new();
        let mut bind = |clause: &str, value: Value| {
            params.push(value);
            clauses.push(clause.replace('?', &format!("${}", params.len())));
        };
        if let Some(scope) = &filter.scope {
            bind("r.scope = ?", scope.to_string().into());
        }
        if let Some(state) = filter.state {
            bind("r.state = ?", state.as_str().into());
        }
        if let Some(kind) = &filter.kind {
            bind("r.kind = ?", kind.as_str().into());
        }
        if let Some(source) = &filter.source {
            bind("r.source_key = ?", source.as_str().into());
        }
        if let Some(mission) = &filter.mission {
            bind(
                "r.id IN (SELECT report_id FROM ai6_report_links WHERE kind = 'mission' AND target = ?)",
                mission.as_str().into(),
            );
        }
        let filtered = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {} ", clauses.join(" AND "))
        };
        // The deployment's priorities, most urgent first; one not in the list, or none, last.
        let mut arms = String::new();
        for (rank, priority) in filter.priorities.iter().enumerate() {
            params.push(priority.as_str().into());
            arms.push_str(&format!("WHEN ${} THEN {rank} ", params.len()));
        }
        let priority = if arms.is_empty() {
            "0".to_owned()
        } else {
            format!("CASE r.priority {arms}ELSE {} END", filter.priorities.len())
        };
        params.push(
            i64::try_from(filter.page(limits))
                .unwrap_or(i64::MAX)
                .into(),
        );
        params.push(i64::try_from(filter.skip).unwrap_or(i64::MAX).into());
        let sql = format!(
            "SELECT r.record FROM ai6_reports r \
             LEFT JOIN ai6_report_sources s ON s.source_key = r.source_key \
             {filtered}ORDER BY {priority}, COALESCE(r.deadline, 1e300), \
             COALESCE(r.credibility, 7), COALESCE(s.reliability, 'F'), r.created, r.id \
             LIMIT ${} OFFSET ${}",
            params.len() - 1,
            params.len()
        );
        let rows = self.read(|tx| tx.query(&sql, &params))?;
        let mut reports = Vec::with_capacity(rows.len());
        for row in rows {
            if let Ok(report) = parse_report(row.text(0)?.as_bytes(), limits) {
                reports.push(report);
            }
        }
        Ok(reports)
    }

    fn change_report(&self, id: &str, change: ReportChange<'_>) -> io::Result<Report> {
        self.change_report_rated(id, change, &mut |_, _| false)
    }

    fn change_report_rated(
        &self,
        id: &str,
        change: ReportChange<'_>,
        rating: SourceRating<'_>,
    ) -> io::Result<Report> {
        validate_registry_key(id)?;
        let limits = &self.current_limits().reports;
        self.write(|tx, revision| {
            let stored = tx
                .query_opt("SELECT record FROM ai6_reports WHERE id = $1", &[id.into()])?
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such report"))?;
            let stored = parse_report(stored.text(0)?.as_bytes(), limits)?;
            let changed = apply_change(limits, &stored, change)?;
            if stored.state != ReportState::Standing && changed.state == ReportState::Standing {
                let held = known_held(tx, &stored.scope.to_string())?;
                check_room(limits, &changed, held, None)?;
            }
            let key = changed.filer.source_key();
            let mut source = tx
                .query_opt(
                    "SELECT record FROM ai6_report_sources WHERE source_key = $1",
                    &[key.as_str().into()],
                )?
                .map(|row| from_json::<ReportSource>(&row.text(0)?, "report source"))
                .transpose()?
                .filter(|source| source.key == key)
                .unwrap_or_else(|| ReportSource::new(&key));
            let rated = rating(&changed, &mut source);
            if rated {
                source.validate(limits)?;
            }
            let text =
                String::from_utf8(report_bytes(&changed, limits)?).map_err(io::Error::other)?;
            put(self, tx, &changed, text, revision)?;
            if rated {
                tx.execute(
                    "DELETE FROM ai6_report_sources WHERE source_key = $1",
                    &[source.key.as_str().into()],
                )?;
                tx.execute(
                    "INSERT INTO ai6_report_sources (source_key, reliability, record, revision) \
                     VALUES ($1, $2, $3, $4)",
                    &[
                        source.key.as_str().into(),
                        source.reliability.as_str().into(),
                        to_json(&source)?.into(),
                        revision.into(),
                    ],
                )?;
            }
            Ok(changed)
        })
    }

    fn report_source(&self, key: &str) -> io::Result<ReportSource> {
        ReportSource::new(key).validate(&self.current_limits().reports)?;
        let found = self.read(|tx| {
            tx.query_opt(
                "SELECT record FROM ai6_report_sources WHERE source_key = $1",
                &[key.into()],
            )?
            .map(|row| from_json::<ReportSource>(&row.text(0)?, "report source"))
            .transpose()
        })?;
        Ok(found
            .filter(|source| source.key == key)
            .unwrap_or_else(|| ReportSource::new(key)))
    }

    fn put_report_source(&self, source: &ReportSource) -> io::Result<()> {
        source.validate(&self.current_limits().reports)?;
        let text = to_json(source)?;
        self.write(|tx, revision| {
            tx.execute(
                "DELETE FROM ai6_report_sources WHERE source_key = $1",
                &[source.key.as_str().into()],
            )?;
            tx.execute(
                "INSERT INTO ai6_report_sources (source_key, reliability, record, revision) \
                 VALUES ($1, $2, $3, $4)",
                &[
                    source.key.as_str().into(),
                    source.reliability.as_str().into(),
                    text.into(),
                    revision.into(),
                ],
            )?;
            Ok(())
        })
    }

    fn report_clearances(&self) -> io::Result<Vec<ReportClearance>> {
        let limits = &self.current_limits().reports;
        let rows = self.read(|tx| {
            tx.query(
                "SELECT record FROM ai6_report_clearances ORDER BY subject",
                &[],
            )
        })?;
        let mut clearances = Vec::with_capacity(rows.len());
        for row in rows {
            if let Ok(clearance) = from_json::<ReportClearance>(&row.text(0)?, "report clearance")
                && clearance.validate(limits).is_ok()
            {
                clearances.push(clearance);
            }
        }
        Ok(clearances)
    }

    fn put_report_clearance(&self, clearance: &ReportClearance) -> io::Result<()> {
        clearance.validate(&self.current_limits().reports)?;
        let text = to_json(clearance)?;
        self.write(|tx, revision| {
            tx.execute(
                "DELETE FROM ai6_report_clearances WHERE subject = $1",
                &[clearance.subject.as_str().into()],
            )?;
            tx.execute(
                "INSERT INTO ai6_report_clearances (subject, record, revision) VALUES ($1, $2, $3)",
                &[
                    clearance.subject.as_str().into(),
                    text.into(),
                    revision.into(),
                ],
            )?;
            Ok(())
        })
    }

    fn revoke_report_clearance(&self, subject: &str) -> io::Result<bool> {
        self.write(|tx, _| {
            let removed = tx.execute(
                "DELETE FROM ai6_report_clearances WHERE subject = $1",
                &[subject.into()],
            )?;
            Ok(removed > 0)
        })
    }
}

/// What `scope` holds of the known kinds now, as this transaction sees it.
pub(super) fn known_held(tx: &mut Tx<'_>, scope: &str) -> io::Result<Held> {
    let kinds = KNOWN_KINDS
        .iter()
        .map(|kind| format!("'{kind}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let rows = tx.query(
        &format!(
            "SELECT record FROM ai6_reports \
             WHERE scope = $1 AND kind IN ({kinds}) AND state IN ('standing', 'open')"
        ),
        &[scope.into()],
    )?;
    let mut reports = Vec::with_capacity(rows.len());
    for row in rows {
        reports.push(from_json::<Report>(&row.text(0)?, "report")?);
    }
    Ok(Held::of(reports.iter()))
}

#[cfg(test)]
impl SqlRegistry {
    pub(crate) fn drop_report(&self, report: &Report, raw_json: &str) {
        self.write(|tx, revision| put(self, tx, report, raw_json.to_owned(), revision))
            .expect("write raw report row");
    }

    pub(crate) fn raw_report(
        &self,
        id: &str,
        _scope: &crate::directorates::registry::reports::ReportScope,
    ) -> Option<String> {
        self.read(|tx| {
            tx.query_opt("SELECT record FROM ai6_reports WHERE id = $1", &[id.into()])?
                .map(|row| row.text(0))
                .transpose()
        })
        .expect("read raw report row")
    }
}
