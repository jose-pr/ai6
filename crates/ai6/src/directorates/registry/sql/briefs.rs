//! The brief queue, held briefs, Mission proposals and Source briefs in `ai6_briefs`,
//! `ai6_brief_leases` and `ai6_mission_proposals`.

use std::collections::BTreeMap;
use std::io;
use std::time::Duration;

use super::db::{Row, Tx};
use super::{SqlRegistry, bounded_json, from_json, row_limit, to_json};
use crate::directorates::m::vetting::{FindingKind, Vetting, content_digest};
use crate::directorates::registry::bona_fides::{self, Provenance, proposal_provenance};
use crate::directorates::registry::brief_data::LeaseMeta;
use crate::directorates::registry::limits::BriefLimits;
use crate::directorates::registry::mission_ids::{self, MissionBook, MissionEntry, MissionHandle};
use crate::directorates::registry::outcome::MissionOutcome;
use crate::directorates::registry::sources::{
    FinishedSourceBrief, Ingest, IntakeRoles, SOURCE_BRIEF_PREFIX, SourceItem, SourceStore,
    refresh_queued, source_brief, source_entry, source_provenance,
};
use crate::directorates::registry::store::{
    Brief, BriefSearch, BriefStore, FiledBrief, Lease, LeaseRecovery, MissionProposal, Reentry,
    current_handle, invalid_data, lost_outcome, newest_first, unix_time, validate_registry_key,
};
use crate::directorates::registry::subtree::{LeaseClaim, SubtreeGuard};
use crate::directorates::registry::vetting::{
    Clearance, HeldBrief, VettingStore, already_decided, check_actor, check_limit, merge_clearance,
    not_queued, refused_outcome, too_many_held, withdrawn_outcome,
};

/// The brief record, without its provenance.
fn brief_json(brief: &Brief, limits: &BriefLimits) -> io::Result<String> {
    let (record, _) = bona_fides::seal(brief)?;
    bounded_json(&record, limits.record_bytes, "brief")
}

/// The `provenance` column for `brief`.
fn provenance_json(brief: &Brief) -> io::Result<Option<String>> {
    bona_fides::seal(brief)?
        .1
        .map(|provenance| to_json(&provenance))
        .transpose()
}

/// A stored brief and its `provenance` column; a record's own `provenance` is never read.
fn stored_brief(record: &str, provenance: Option<String>) -> io::Result<Brief> {
    let mut brief: Brief = from_json(record, "brief")?;
    let kept = provenance.and_then(|text| serde_json::from_str::<Provenance>(&text).ok());
    bona_fides::unseal(&mut brief, kept);
    Ok(brief)
}

/// The brief record stored under `key`, without its provenance.
fn stored_record(tx: &mut Tx<'_>, key: &str) -> io::Result<Option<Brief>> {
    tx.query_opt("SELECT brief FROM ai6_briefs WHERE key = $1", &[key.into()])?
        .map(|row| from_json::<Brief>(&row.text(0)?, "brief"))
        .transpose()
}

/// One row of `SELECT brief, provenance, state, claims, outcome`.
pub(super) fn filed_row(row: &Row) -> io::Result<FiledBrief> {
    let brief = stored_brief(&row.text(0)?, row.opt_text(1)?)?;
    brief.validate()?;
    Ok(FiledBrief {
        brief,
        state: row.text(2)?,
        runs: u32::try_from(row.int(3)?).unwrap_or(u32::MAX),
        outcome: row
            .opt_text(4)?
            .map(|text| from_json(&text, "filed outcome"))
            .transpose()?,
    })
}

/// The queued briefs in Registry order: priority, creation time, key.
fn queued(tx: &mut Tx<'_>, limits: &BriefLimits) -> io::Result<Vec<Brief>> {
    let rows = tx.query(
        "SELECT brief, provenance FROM ai6_briefs WHERE state = 'new' LIMIT $1",
        &[row_limit(limits.records).saturating_add(1).into()],
    )?;
    if !limits.records.allows(rows.len()) {
        return Err(invalid_data(format!(
            "Registry has more than {} queued briefs",
            limits.records
        )));
    }
    let mut briefs = Vec::with_capacity(rows.len());
    for row in rows {
        if let Ok(brief) = stored_brief(&row.text(0)?, row.opt_text(1)?)
            && brief.validate().is_ok()
        {
            briefs.push(brief);
        }
    }
    briefs.sort_by(|left, right| {
        right
            .priority
            .cmp(&left.priority)
            .then_with(|| left.created.cmp(&right.created))
            .then_with(|| left.key().cmp(&right.key()))
    });
    Ok(briefs)
}

/// The SQL Registry's handle book, inside the caller's write transaction:
/// `ai6_mission_counters` per Operation, and `ai6_mission_ids` for every handle given, current
/// or former, by its lower-case form, with its Mission's UID and the entry that names it.
struct SqlBook<'a, 'b> {
    tx: &'a mut Tx<'b>,
    revision: i64,
}

fn entered_in(tx: &mut Tx<'_>, name: &str) -> io::Result<Option<MissionHandle>> {
    tx.query_opt(
        "SELECT mission_id, handle FROM ai6_mission_ids WHERE entry = $1",
        &[name.into()],
    )?
    .map(|row| Ok(MissionHandle::new(row.text(0)?, row.text(1)?)))
    .transpose()
}

/// What `handle` was given to, compared without case, and the entry it was given for.
fn issued_in(tx: &mut Tx<'_>, handle: &str) -> io::Result<Option<(MissionHandle, Option<String>)>> {
    if !mission_ids::valid_handle(handle) {
        return Ok(None);
    }
    tx.query_opt(
        "SELECT mission_id, handle, entry FROM ai6_mission_ids WHERE folded = $1",
        &[mission_ids::folded(handle).into()],
    )?
    .map(|row| {
        Ok((
            MissionHandle::new(row.text(0)?, row.text(1)?),
            row.opt_text(2)?,
        ))
    })
    .transpose()
}

impl MissionBook for SqlBook<'_, '_> {
    fn entered(&mut self, name: &str) -> io::Result<Option<MissionHandle>> {
        entered_in(self.tx, name)
    }

    fn holder(&mut self, handle: &str) -> io::Result<Option<String>> {
        Ok(issued_in(self.tx, handle)?.map(|(issued, _)| issued.mission_id))
    }

    fn entry_of(&mut self, handle: &str) -> io::Result<Option<String>> {
        Ok(issued_in(self.tx, handle)?.and_then(|(_, entry)| entry))
    }

    fn next_number(&mut self, name: &str) -> io::Result<u64> {
        let row = self
            .tx
            .query_opt(
                "INSERT INTO ai6_mission_counters (name, last, revision) VALUES ($1, 1, $2) \
                 ON CONFLICT (name) DO UPDATE SET last = ai6_mission_counters.last + 1, \
                 revision = excluded.revision RETURNING last",
                &[name.into(), self.revision.into()],
            )?
            .ok_or_else(|| invalid_data("Mission counter did not answer"))?;
        u64::try_from(row.int(0)?).map_err(|_| invalid_data("invalid Mission counter"))
    }

    fn issue(&mut self, mission: &MissionHandle, name: Option<&str>) -> io::Result<()> {
        let folded = mission_ids::folded(&mission.handle);
        if let Some(name) = name {
            self.tx.execute(
                "UPDATE ai6_mission_ids SET entry = NULL, revision = $3 \
                 WHERE entry = $1 AND folded <> $2",
                &[name.into(), folded.as_str().into(), self.revision.into()],
            )?;
        }
        self.tx.execute(
            "INSERT INTO ai6_mission_ids (folded, handle, mission_id, entry, revision) \
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT (folded) DO UPDATE SET \
             handle = excluded.handle, entry = excluded.entry, revision = excluded.revision",
            &[
                folded.into(),
                mission.handle.as_str().into(),
                mission.mission_id.as_str().into(),
                name.into(),
                self.revision.into(),
            ],
        )?;
        Ok(())
    }
}

fn allot_in(
    tx: &mut Tx<'_>,
    revision: i64,
    entry: &MissionEntry,
    limits: &BriefLimits,
) -> io::Result<MissionHandle> {
    mission_ids::allot(&mut SqlBook { tx, revision }, entry, limits)
}

fn brief_state(tx: &mut Tx<'_>, key: &str) -> io::Result<Option<String>> {
    tx.query_opt("SELECT state FROM ai6_briefs WHERE key = $1", &[key.into()])?
        .map(|row| row.text(0))
        .transpose()
}

fn insert_brief(
    tx: &mut Tx<'_>,
    brief: &Brief,
    revision: i64,
    limits: &BriefLimits,
) -> io::Result<()> {
    tx.execute(
        "INSERT INTO ai6_briefs (key, state, brief, provenance, revision) \
         VALUES ($1, 'new', $2, $3, $4)",
        &[
            brief.key().into(),
            brief_json(brief, limits)?.into(),
            provenance_json(brief)?.into(),
            revision.into(),
        ],
    )?;
    Ok(())
}

fn lease_in(tx: &mut Tx<'_>, key: &str) -> io::Result<Option<Lease>> {
    let Some(row) = tx.query_opt(
        "SELECT station, expires, number, meta FROM ai6_brief_leases WHERE key = $1",
        &[key.into()],
    )?
    else {
        return Ok(None);
    };
    let station = row.text(0)?;
    let expires = row.real(1)?;
    if station.trim().is_empty() || !expires.is_finite() {
        return Err(invalid_data("invalid Registry lease"));
    }
    Ok(Some(Lease {
        key: key.to_owned(),
        station,
        expires,
        number: u32::try_from(row.int(2)?)
            .map_err(|_| invalid_data("invalid Registry attempt count"))?,
        meta: from_json(&row.text(3)?, "Registry lease")?,
    }))
}

fn put_lease(tx: &mut Tx<'_>, lease: &Lease, revision: i64) -> io::Result<()> {
    tx.execute(
        "INSERT INTO ai6_brief_leases (key, station, expires, number, meta, revision) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (key) DO UPDATE SET station = excluded.station, expires = excluded.expires, \
         number = excluded.number, meta = excluded.meta, revision = excluded.revision",
        &[
            lease.key.as_str().into(),
            lease.station.as_str().into(),
            lease.expires.into(),
            lease.number.into(),
            to_json(&lease.meta)?.into(),
            revision.into(),
        ],
    )?;
    Ok(())
}

/// The leases of claimed briefs, in key order.
fn leases_in(tx: &mut Tx<'_>) -> io::Result<Vec<Lease>> {
    let keys = tx.query(
        "SELECT l.key FROM ai6_brief_leases l JOIN ai6_briefs b ON b.key = l.key \
         WHERE b.state = 'claimed' ORDER BY l.key",
        &[],
    )?;
    let mut leases = Vec::with_capacity(keys.len());
    for row in keys {
        if let Some(lease) = lease_in(tx, &row.text(0)?)? {
            leases.push(lease);
        }
    }
    Ok(leases)
}

fn is_claimed(tx: &mut Tx<'_>, key: &str) -> io::Result<bool> {
    Ok(brief_state(tx, key)?.as_deref() == Some("claimed"))
}

fn check_lease_request(station: &str, duration: Duration) -> io::Result<()> {
    if station.trim().is_empty() || duration.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a Registry lease needs a station and positive duration",
        ));
    }
    Ok(())
}

/// Files `brief` as done or failed with its outcome, keeping the claimed copy when there is
/// one, and drops its lease.
fn finish_in(
    tx: &mut Tx<'_>,
    brief: &Brief,
    outcome: &MissionOutcome,
    ok: bool,
    transcript: Option<&[u8]>,
    revision: i64,
    limits: &BriefLimits,
) -> io::Result<()> {
    let state = if ok { "done" } else { "failed" };
    let key = brief.key();
    let outcome = to_json(outcome)?;
    // Only a Source's brief owes a report; a key does not say which it is.
    let reported = !brief.source.starts_with(SOURCE_BRIEF_PREFIX);
    if is_claimed(tx, &key)? {
        // The provenance is spent: a row queued again under this key finds none.
        tx.execute(
            "UPDATE ai6_briefs SET state = $2, outcome = $3, \
             transcript = coalesce($4, transcript), revision = $5, \
             finished_provenance = provenance, provenance = NULL, reported = $6, \
             cancel_requested_at = NULL WHERE key = $1",
            &[
                key.as_str().into(),
                state.into(),
                outcome.into(),
                transcript.into(),
                revision.into(),
                reported.into(),
            ],
        )?;
    } else {
        tx.execute(
            "INSERT INTO ai6_briefs \
             (key, state, brief, outcome, transcript, revision, finished_provenance, reported) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
             ON CONFLICT (key) DO UPDATE SET state = excluded.state, brief = excluded.brief, \
             outcome = excluded.outcome, \
             transcript = coalesce(excluded.transcript, ai6_briefs.transcript), \
             revision = excluded.revision, \
             finished_provenance = coalesce(ai6_briefs.provenance, excluded.finished_provenance), \
             provenance = NULL, reported = excluded.reported, cancel_requested_at = NULL",
            &[
                key.as_str().into(),
                state.into(),
                brief_json(brief, limits)?.into(),
                outcome.into(),
                transcript.into(),
                revision.into(),
                provenance_json(brief)?.into(),
                reported.into(),
            ],
        )?;
    }
    tx.execute("DELETE FROM ai6_brief_leases WHERE key = $1", &[key.into()])?;
    Ok(())
}

fn proposal(
    tx: &mut Tx<'_>,
    operation: &str,
    id: &str,
) -> io::Result<Option<(String, MissionProposal)>> {
    let Some(row) = tx.query_opt(
        "SELECT state, proposal FROM ai6_mission_proposals WHERE operation = $1 AND id = $2",
        &[operation.into(), id.into()],
    )?
    else {
        return Ok(None);
    };
    let proposal: MissionProposal = from_json(&row.text(1)?, "Mission proposal")?;
    proposal
        .validate()
        .map_err(|error| invalid_data(error.to_string()))?;
    if proposal.operation_id != operation || proposal.id != id {
        return Err(invalid_data(
            "Mission proposal record does not match its identity",
        ));
    }
    Ok(Some((row.text(0)?, proposal)))
}

fn set_proposal_state(
    tx: &mut Tx<'_>,
    operation: &str,
    id: &str,
    state: &str,
    revision: i64,
) -> io::Result<()> {
    tx.execute(
        "UPDATE ai6_mission_proposals SET state = $3, revision = $4 WHERE operation = $1 AND id = $2",
        &[operation.into(), id.into(), state.into(), revision.into()],
    )?;
    Ok(())
}

#[cfg(test)]
impl SqlRegistry {
    pub(crate) fn drop_brief(&self, key: &str, record: &str) {
        self.write(|tx, revision| {
            tx.execute(
                "INSERT INTO ai6_briefs (key, state, brief, revision) VALUES ($1, 'new', $2, $3) \
                 ON CONFLICT (key) DO UPDATE SET state = 'new', brief = excluded.brief",
                &[key.into(), record.into(), revision.into()],
            )
            .map(drop)
        })
        .unwrap();
    }

    /// Files `brief` and `outcome` as stored texts in `state` (`done` or `failed`), as an older
    /// Station left them.
    pub(crate) fn drop_filed(&self, key: &str, state: &str, brief: &str, outcome: &str) {
        self.write(|tx, revision| {
            tx.execute(
                "INSERT INTO ai6_briefs (key, state, brief, outcome, revision) \
                 VALUES ($1, $2, $3, $4, $5) \
                 ON CONFLICT (key) DO UPDATE SET state = excluded.state, \
                 brief = excluded.brief, outcome = excluded.outcome",
                &[
                    key.into(),
                    state.into(),
                    brief.into(),
                    outcome.into(),
                    revision.into(),
                ],
            )
            .map(drop)
        })
        .unwrap();
    }

    /// The stored text of the outcome filed under `key`.
    pub(crate) fn stored_outcome(&self, key: &str) -> Option<String> {
        self.stored_text("SELECT outcome FROM ai6_briefs WHERE key = $1", key)
    }

    /// The stored text of the brief under `key`, in whatever state it is.
    pub(crate) fn stored_brief(&self, key: &str) -> Option<String> {
        self.stored_text("SELECT brief FROM ai6_briefs WHERE key = $1", key)
    }

    /// The stored text of the lease metadata of `key`.
    pub(crate) fn stored_lease_meta(&self, key: &str) -> Option<String> {
        self.stored_text("SELECT meta FROM ai6_brief_leases WHERE key = $1", key)
    }

    fn stored_text(&self, query: &str, key: &str) -> Option<String> {
        self.read(|tx| {
            tx.query_opt(query, &[key.into()])?
                .map(|row| row.opt_text(0))
                .transpose()
                .map(Option::flatten)
        })
        .unwrap()
    }
}

/// Promotes a pending proposal inside the caller's write transaction, recording
/// `received_by` in the promoted brief's provenance.
fn promote_in(
    tx: &mut Tx<'_>,
    revision: i64,
    operation: &str,
    proposal_id: &str,
    received_by: &str,
    limits: &BriefLimits,
) -> io::Result<Brief> {
    let (state, proposal) = proposal(tx, operation, proposal_id)?.ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "Mission proposal does not exist")
    })?;
    let stored = |tx: &mut Tx<'_>, key: String| -> io::Result<Option<Brief>> {
        tx.query_opt(
            "SELECT brief, provenance FROM ai6_briefs WHERE key = $1",
            &[key.into()],
        )?
        .map(|row| stored_brief(&row.text(0)?, row.opt_text(1)?))
        .transpose()
    };
    match state.as_str() {
        "approved" => {
            let mut brief = proposal.brief;
            let entry = MissionEntry::proposal(operation, proposal_id);
            if let Some(name) = entry.book_name()
                && let Some(entered) = entered_in(tx, &name)?
            {
                brief.enter_as(entered);
            }
            let key = brief.key();
            return Ok(stored(tx, key)?.unwrap_or(brief));
        }
        "rejected" => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Mission proposal has already been rejected",
            ));
        }
        _ => {}
    }
    let mut brief = proposal.brief.clone();
    brief.enter_as(allot_in(
        tx,
        revision,
        &MissionEntry::proposal(operation, proposal_id),
        limits,
    )?);
    let key = brief.key();
    match brief_state(tx, &key)?.as_deref() {
        Some("new") => {
            let queued = stored(tx, key)?.ok_or_else(|| invalid_data("queued brief vanished"))?;
            let record = Brief {
                provenance: None,
                ..queued.clone()
            };
            brief.handle.clone_from(&queued.handle);
            if record != brief {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Mission proposal brief conflicts with queued intake",
                ));
            }
            brief = queued;
        }
        Some(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Mission proposal brief already exists in a terminal intake state",
            ));
        }
        None => {
            brief.provenance = Some(proposal_provenance(&proposal, &brief, received_by));
            insert_brief(tx, &brief, revision, limits)?;
        }
    }
    set_proposal_state(tx, operation, proposal_id, "approved", revision)?;
    Ok(brief)
}

impl BriefStore for SqlRegistry {
    fn submit_mission_proposal(&self, proposal: &MissionProposal) -> io::Result<()> {
        proposal.validate()?;
        self.write(|tx, revision| {
            let mut stored = proposal.clone();
            stored.vetting = None;
            if let Some((_, existing)) = self::proposal(tx, &proposal.operation_id, &proposal.id)? {
                stored.created_at = existing.created_at;
                stored.vetting.clone_from(&existing.vetting);
                if existing == stored {
                    return Ok(());
                }
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Mission proposal identity already has different content",
                ));
            }
            let pending = tx
                .query_opt(
                    "SELECT count(*) FROM ai6_mission_proposals WHERE operation = $1 AND state = 'pending'",
                    &[proposal.operation_id.as_str().into()],
                )?
                .map_or(Ok(0), |row| row.int(0))?;
            let most = self.current_limits().proposals.records;
            if !most.allows(pending + 1) {
                return Err(invalid_data(format!(
                    "Operation has reached the {most} pending Mission proposal limit"
                )));
            }
            stored.created_at = unix_time()?;
            let text = bounded_json(&stored, self.current_limits().proposals.record_bytes, "Mission proposal")?;
            tx.execute(
                "INSERT INTO ai6_mission_proposals (operation, id, state, proposal, created_at, revision) \
                 VALUES ($1, $2, 'pending', $3, $4, $5)",
                &[
                    stored.operation_id.as_str().into(),
                    stored.id.as_str().into(),
                    text.into(),
                    stored.created_at.into(),
                    revision.into(),
                ],
            )?;
            Ok(())
        })
    }

    fn list_mission_proposals(
        &self,
        operation: &str,
        limit: usize,
    ) -> io::Result<Vec<MissionProposal>> {
        validate_registry_key(operation)?;
        let most = self.current_limits().proposals.results;
        if limit == 0 || !most.allows(limit) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Mission proposal result limit must be between 1 and {most}"),
            ));
        }
        self.read(|tx| {
            let rows = tx.query(
                "SELECT proposal FROM ai6_mission_proposals \
                 WHERE operation = $1 AND state = 'pending' ORDER BY created_at, id LIMIT $2",
                &[operation.into(), limit.into()],
            )?;
            let mut proposals = Vec::with_capacity(rows.len());
            for row in rows {
                if let Ok(proposal) = serde_json::from_str::<MissionProposal>(&row.text(0)?)
                    && proposal.validate().is_ok()
                    && proposal.operation_id == operation
                {
                    proposals.push(proposal);
                }
            }
            Ok(proposals)
        })
    }

    fn promote_mission_proposal(
        &self,
        operation: &str,
        proposal_id: &str,
        received_by: &str,
    ) -> io::Result<Brief> {
        validate_registry_key(operation)?;
        validate_registry_key(proposal_id)?;
        self.write(|tx, revision| {
            promote_in(
                tx,
                revision,
                operation,
                proposal_id,
                received_by,
                &self.current_limits().briefs,
            )
        })
    }

    fn reject_mission_proposal(
        &self,
        operation: &str,
        proposal_id: &str,
    ) -> io::Result<MissionProposal> {
        validate_registry_key(operation)?;
        validate_registry_key(proposal_id)?;
        self.write(|tx, revision| {
            let (state, proposal) = proposal(tx, operation, proposal_id)?.ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "Mission proposal does not exist")
            })?;
            match state.as_str() {
                "rejected" => Ok(proposal),
                "approved" => Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Mission proposal has already been approved",
                )),
                _ => {
                    set_proposal_state(tx, operation, proposal_id, "rejected", revision)?;
                    Ok(proposal)
                }
            }
        })
    }

    fn set_proposal_vetting(
        &self,
        operation: &str,
        proposal_id: &str,
        vetting: &Vetting,
    ) -> io::Result<MissionProposal> {
        validate_registry_key(operation)?;
        validate_registry_key(proposal_id)?;
        self.write(|tx, revision| {
            let mut proposal = match proposal(tx, operation, proposal_id)? {
                Some((state, proposal)) if state == "pending" => proposal,
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "Mission proposal is not pending",
                    ));
                }
            };
            proposal.vetting = Some(vetting.clone());
            let text = bounded_json(
                &proposal,
                self.current_limits().proposals.record_bytes,
                "Mission proposal",
            )?;
            tx.execute(
                "UPDATE ai6_mission_proposals SET proposal = $3, revision = $4 \
                 WHERE operation = $1 AND id = $2",
                &[
                    operation.into(),
                    proposal_id.into(),
                    text.into(),
                    revision.into(),
                ],
            )?;
            Ok(proposal)
        })
    }

    fn list_new(&self) -> io::Result<Vec<Brief>> {
        self.read(|tx| queued(tx, &self.current_limits().briefs))
    }

    fn submit_brief(&self, brief: &Brief) -> io::Result<()> {
        brief.validate()?;
        let key = brief.key();
        self.write(|tx, revision| {
            if let Some(state) = brief_state(tx, &key)? {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("brief {key} already exists in {state}"),
                ));
            }
            insert_brief(tx, brief, revision, &self.current_limits().briefs)
        })
    }

    fn allot_mission_id(&self, entry: &MissionEntry) -> io::Result<MissionHandle> {
        self.write(|tx, revision| allot_in(tx, revision, entry, &self.current_limits().briefs))
    }

    fn entered_mission_id(&self, entry: &MissionEntry) -> io::Result<Option<String>> {
        let Some(name) = entry.book_name() else {
            return Ok(None);
        };
        self.read(|tx| Ok(entered_in(tx, &name)?.map(|entered| entered.mission_id)))
    }

    fn resolve_mission(&self, id: &str) -> io::Result<Option<MissionHandle>> {
        if validate_registry_key(id).is_err() {
            return Ok(None);
        }
        self.read(|tx| {
            // A handle first: a brief dropped by hand may go by a key that reads as one.
            if let Some((issued, _)) = issued_in(tx, id)? {
                return Ok(Some(match stored_record(tx, &issued.mission_id)? {
                    Some(brief) => brief.mission_handle(),
                    None => issued,
                }));
            }
            Ok(stored_record(tx, id)?.map(|brief| brief.mission_handle()))
        })
    }

    fn rename_mission(&self, mission_id: &str, handle: &str) -> io::Result<MissionHandle> {
        validate_registry_key(mission_id)?;
        self.write(|tx, revision| {
            let row = tx
                .query_opt(
                    "SELECT brief, held FROM ai6_briefs WHERE key = $1",
                    &[mission_id.into()],
                )?
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "no Mission has this UID")
                })?;
            let mut brief: Brief = from_json(&row.text(0)?, "brief")?;
            let held = row.opt_text(1)?;
            let renamed = mission_ids::rename(
                &mut SqlBook { tx, revision },
                &current_handle(&brief)?,
                handle,
                &self.current_limits().briefs,
            )?;
            brief.handle = Some(renamed.handle.clone());
            let held = held
                .map(|text| {
                    let mut held: HeldBrief = from_json(&text, "held brief")?;
                    held.brief.handle = Some(renamed.handle.clone());
                    bounded_json(
                        &held,
                        self.current_limits().held_record_bytes(),
                        "held brief",
                    )
                })
                .transpose()?;
            tx.execute(
                "UPDATE ai6_briefs SET brief = $2, held = $3, revision = $4 WHERE key = $1",
                &[
                    mission_id.into(),
                    brief_json(&brief, &self.current_limits().briefs)?.into(),
                    held.into(),
                    revision.into(),
                ],
            )?;
            Ok(renamed)
        })
    }

    fn enter_brief(&self, brief: &Brief, entry: &MissionEntry) -> io::Result<Brief> {
        brief.validate()?;
        self.write(|tx, revision| {
            let mut entered = brief.clone();
            entered.enter_as(allot_in(
                tx,
                revision,
                entry,
                &self.current_limits().briefs,
            )?);
            let key = entered.key();
            if super::purge::tombstoned(tx, &key)? {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("Mission {key} was deleted"),
                ));
            }
            if let Some(state) = brief_state(tx, &key)? {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("brief {key} already exists in {state}"),
                ));
            }
            insert_brief(tx, &entered, revision, &self.current_limits().briefs)?;
            Ok(entered)
        })
    }

    fn reenter_brief(
        &self,
        brief: &Brief,
        entry: &MissionEntry,
        again: &dyn Fn(&Brief) -> bool,
    ) -> io::Result<Reentry> {
        brief.validate()?;
        let Some(name) = entry.book_name() else {
            return Ok(Reentry::Unknown);
        };
        self.write(|tx, revision| {
            let Some(mission) = entered_in(tx, &name)? else {
                return Ok(Reentry::Unknown);
            };
            let mut entered = brief.clone();
            entered.enter_as(mission);
            let key = entered.key();
            let Some(row) = tx.query_opt(
                "SELECT brief, coalesce(provenance, finished_provenance), state, claims, \
                 outcome FROM ai6_briefs WHERE key = $1",
                &[key.as_str().into()],
            )?
            else {
                return Ok(Reentry::Unknown);
            };
            let filed = filed_row(&row)?;
            if !matches!(filed.state.as_str(), "done" | "failed") || !again(&filed.brief) {
                return Ok(Reentry::Unchanged(Box::new(filed)));
            }
            tx.execute(
                "UPDATE ai6_briefs SET state = 'new', brief = $2, provenance = $3, outcome = NULL, \
                 transcript = NULL, claims = 0, report_attempts = 0, reported = $4, \
                 finished_provenance = NULL, cancel_requested_at = NULL, revision = $5 \
                 WHERE key = $1",
                &[
                    key.as_str().into(),
                    brief_json(&entered, &self.current_limits().briefs)?.into(),
                    provenance_json(&entered)?.into(),
                    false.into(),
                    revision.into(),
                ],
            )?;
            Ok(Reentry::Queued(Box::new(entered)))
        })
    }

    fn retarget_queued_brief(&self, brief: &Brief, entry: &MissionEntry) -> io::Result<bool> {
        brief.validate()?;
        let Some(name) = entry.book_name() else {
            return Ok(false);
        };
        self.write(|tx, revision| {
            let Some(mission) = entered_in(tx, &name)? else {
                return Ok(false);
            };
            let mut entered = brief.clone();
            entered.enter_as(mission);
            let key = entered.key();
            let Some(row) = tx.query_opt(
                "SELECT brief, coalesce(provenance, finished_provenance), state, claims, \
                 outcome FROM ai6_briefs WHERE key = $1",
                &[key.as_str().into()],
            )?
            else {
                return Ok(false);
            };
            let filed = filed_row(&row)?;
            if filed.state != "new"
                || !super::super::store::asks_differently(&filed.brief, &entered)
            {
                return Ok(false);
            }
            tx.execute(
                "UPDATE ai6_briefs SET brief = $2, provenance = $3, revision = $4 \
                 WHERE key = $1 AND state = 'new'",
                &[
                    key.as_str().into(),
                    brief_json(&entered, &self.current_limits().briefs)?.into(),
                    provenance_json(&entered)?.into(),
                    revision.into(),
                ],
            )?;
            Ok(true)
        })
    }

    fn claim_new(&self, key: Option<&str>) -> io::Result<Option<Brief>> {
        self.write(|tx, revision| {
            for brief in queued(tx, &self.current_limits().briefs)? {
                if key.is_some_and(|key| brief.key() != key) {
                    continue;
                }
                tx.execute(
                    "UPDATE ai6_briefs SET state = 'claimed', revision = $2 WHERE key = $1",
                    &[brief.key().into(), revision.into()],
                )?;
                return Ok(Some(brief));
            }
            Ok(None)
        })
    }

    fn claim_with_lease_within(
        &self,
        key: Option<&str>,
        station: &str,
        duration: Duration,
        meta: LeaseMeta,
        guard: &SubtreeGuard,
    ) -> io::Result<LeaseClaim> {
        check_lease_request(station, duration)?;
        self.write(|tx, revision| {
            let Some(brief) = queued(tx, &self.current_limits().briefs)?
                .into_iter()
                .find(|brief| key.is_none_or(|key| brief.key() == key))
            else {
                return Ok(LeaseClaim::Empty);
            };
            // Counted under the write lock every claim holds, so a racing Station sees this one.
            if !guard.is_empty()
                && let Some(refusal) = guard.refusal(&leases_in(tx)?)
            {
                return Ok(LeaseClaim::Capped(refusal));
            }
            let key = brief.key();
            let previous = tx
                .query_opt("SELECT claims FROM ai6_briefs WHERE key = $1", &[key.as_str().into()])?
                .map_or(Ok(0), |row| row.int(0))?;
            let attempt = u32::try_from(previous)
                .ok()
                .and_then(|previous| previous.checked_add(1))
                .ok_or_else(|| invalid_data("Registry attempt count is exhausted"))?;
            tx.execute(
                "UPDATE ai6_briefs SET state = 'claimed', claims = $2, revision = $3 WHERE key = $1",
                &[key.as_str().into(), attempt.into(), revision.into()],
            )?;
            let lease = Lease {
                key,
                station: station.to_owned(),
                expires: tx.now()? + duration.as_secs_f64(),
                number: attempt,
                meta,
            };
            put_lease(tx, &lease, revision)?;
            Ok(LeaseClaim::Leased(lease))
        })
    }

    fn lease(&self, key: &str) -> io::Result<Option<Lease>> {
        validate_registry_key(key)?;
        self.read(|tx| lease_in(tx, key))
    }

    fn filed_brief(&self, key: &str) -> io::Result<Option<FiledBrief>> {
        validate_registry_key(key)?;
        self.read(|tx| {
            tx.query_opt(
                "SELECT brief, provenance, state, claims, outcome FROM ai6_briefs WHERE key = $1",
                &[key.into()],
            )?
            .map(|row| filed_row(&row))
            .transpose()
        })
    }

    fn refile_lost(&self, key: &str, outcome: &MissionOutcome, ok: bool) -> io::Result<bool> {
        validate_registry_key(key)?;
        self.write(|tx, revision| {
            let Some(row) = tx.query_opt(
                "SELECT brief, provenance, state, claims, outcome FROM ai6_briefs WHERE key = $1",
                &[key.into()],
            )?
            else {
                return Ok(false);
            };
            let filed = filed_row(&row)?;
            if filed.state != "failed"
                || !filed.outcome.as_ref().is_some_and(MissionOutcome::is_lost)
            {
                return Ok(false);
            }
            tx.execute(
                "UPDATE ai6_briefs SET state = $2, outcome = $3, revision = $4 WHERE key = $1",
                &[
                    key.into(),
                    (if ok { "done" } else { "failed" }).into(),
                    to_json(outcome)?.into(),
                    revision.into(),
                ],
            )?;
            Ok(true)
        })
    }

    fn filed_briefs(&self, operation: &str, limit: usize) -> io::Result<Vec<FiledBrief>> {
        // The Operation is inside the record, so every state's newest rows are read to find it.
        let scan = row_limit(self.current_limits().briefs.records).saturating_mul(5);
        let rows = self.read(|tx| {
            tx.query(
                "SELECT brief, provenance, state, claims, outcome FROM ai6_briefs \
                 ORDER BY revision DESC LIMIT $1",
                &[scan.into()],
            )
        })?;
        let found = rows
            .iter()
            .filter_map(|row| filed_row(row).ok())
            .filter(|filed| filed.brief.operation.as_deref() == Some(operation))
            .collect();
        Ok(newest_first(found, limit))
    }

    fn search_briefs(&self, search: &BriefSearch, limit: usize) -> io::Result<Vec<FiledBrief>> {
        let named = match &search.handle {
            Some(handle) => self.resolve_mission(handle)?.map(|found| found.mission_id),
            None => None,
        };
        let scan = row_limit(search.scan);
        // The state is a column, so it narrows the rows read; the rest is inside the record.
        let rows = self.read(|tx| match &search.state {
            Some(state) => tx.query(
                "SELECT brief, provenance, state, claims, outcome FROM ai6_briefs                  WHERE state = $1 ORDER BY revision DESC LIMIT $2",
                &[state.as_str().into(), scan.into()],
            ),
            None => tx.query(
                "SELECT brief, provenance, state, claims, outcome FROM ai6_briefs                  ORDER BY revision DESC LIMIT $1",
                &[scan.into()],
            ),
        })?;
        let found = rows
            .iter()
            .filter_map(|row| filed_row(row).ok())
            .filter(|filed| search.matches(filed, named.as_deref()))
            .collect();
        Ok(newest_first(found, limit))
    }

    fn read_claimed(&self, key: &str) -> io::Result<Option<Brief>> {
        validate_registry_key(key)?;
        self.read(|tx| {
            let Some(row) = tx.query_opt(
                "SELECT brief, provenance FROM ai6_briefs WHERE key = $1 AND state = 'claimed'",
                &[key.into()],
            )?
            else {
                return Ok(None);
            };
            let brief = stored_brief(&row.text(0)?, row.opt_text(1)?)?;
            brief.validate()?;
            Ok(Some(brief))
        })
    }

    fn leases(&self) -> io::Result<Vec<Lease>> {
        self.read(leases_in)
    }

    fn renew(&self, key: &str, station: &str, duration: Duration) -> io::Result<bool> {
        validate_registry_key(key)?;
        check_lease_request(station, duration)?;
        self.write(|tx, revision| {
            let Some(mut lease) = lease_in(tx, key)? else {
                return Ok(false);
            };
            if lease.station != station || !is_claimed(tx, key)? {
                return Ok(false);
            }
            lease.expires = tx.now()? + duration.as_secs_f64();
            put_lease(tx, &lease, revision)?;
            Ok(true)
        })
    }

    fn expired(&self) -> io::Result<Vec<Lease>> {
        self.read(|tx| {
            let now = tx.now()?;
            Ok(leases_in(tx)?
                .into_iter()
                .filter(|lease| lease.expires < now)
                .collect())
        })
    }

    fn recover(&self, lease: &Lease, max_runs: u32, by: &str) -> io::Result<Option<LeaseRecovery>> {
        validate_registry_key(lease.key())?;
        self.write(|tx, revision| {
            if lease_in(tx, lease.key())?.as_ref() != Some(lease) || lease.expires >= tx.now()? {
                return Ok(None);
            }
            if !is_claimed(tx, lease.key())? {
                return Ok(None);
            }
            if lease.number() < max_runs {
                tx.execute(
                    "UPDATE ai6_briefs SET state = 'new', revision = $2 WHERE key = $1",
                    &[lease.key().into(), revision.into()],
                )?;
                tx.execute(
                    "DELETE FROM ai6_brief_leases WHERE key = $1",
                    &[lease.key().into()],
                )?;
                return Ok(Some(LeaseRecovery::Requeued));
            }
            let row = tx
                .query_opt(
                    "SELECT brief FROM ai6_briefs WHERE key = $1",
                    &[lease.key().into()],
                )?
                .ok_or_else(|| invalid_data("claimed brief vanished"))?;
            let brief = match serde_json::from_str::<Brief>(&row.text(0)?) {
                Ok(brief) if brief.validate().is_ok() => brief,
                _ => return Ok(None),
            };
            finish_in(
                tx,
                &brief,
                &lost_outcome(lease, by),
                false,
                None,
                revision,
                &self.current_limits().briefs,
            )?;
            Ok(Some(LeaseRecovery::Failed))
        })
    }

    fn hand_over(
        &self,
        lease: &Lease,
        station: &str,
        duration: Duration,
        meta: LeaseMeta,
    ) -> io::Result<Option<Lease>> {
        validate_registry_key(lease.key())?;
        check_lease_request(station, duration)?;
        self.write(|tx, revision| {
            let now = tx.now()?;
            if lease_in(tx, lease.key())?.as_ref() != Some(lease)
                || lease.expires >= now
                || !is_claimed(tx, lease.key())?
            {
                return Ok(None);
            }
            let mut handed = lease.clone();
            handed.station = station.to_owned();
            handed.expires = now + duration.as_secs_f64();
            handed.meta = handed.meta.merged(meta);
            put_lease(tx, &handed, revision)?;
            Ok(Some(handed))
        })
    }

    fn finish(
        &self,
        brief: &Brief,
        outcome: &MissionOutcome,
        ok: bool,
        transcript: Option<&[u8]>,
        station: Option<&str>,
    ) -> io::Result<bool> {
        self.write(|tx, revision| {
            if let Some(station) = station {
                let key = brief.key();
                let held = lease_in(tx, &key)?.is_some_and(|lease| lease.station() == station);
                if !held || !is_claimed(tx, &key)? {
                    return Ok(false);
                }
            }
            finish_in(
                tx,
                brief,
                outcome,
                ok,
                transcript,
                revision,
                &self.current_limits().briefs,
            )?;
            Ok(true)
        })
    }

    fn request_cancel(&self, key: &str, at: f64) -> io::Result<bool> {
        validate_registry_key(key)?;
        if !at.is_finite() || at < 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a cancel time must be Unix seconds",
            ));
        }
        self.write(|tx, revision| {
            let changed = tx.execute(
                "UPDATE ai6_briefs SET cancel_requested_at = coalesce(cancel_requested_at, $2), \
                 revision = $3 WHERE key = $1 AND state = 'claimed'",
                &[key.into(), at.into(), revision.into()],
            )?;
            Ok(changed > 0)
        })
    }

    fn cancel_requests(&self) -> io::Result<BTreeMap<String, f64>> {
        self.read(|tx| {
            tx.query(
                "SELECT key, cancel_requested_at FROM ai6_briefs \
                 WHERE state = 'claimed' AND cancel_requested_at IS NOT NULL",
                &[],
            )?
            .into_iter()
            .map(|row| Ok((row.text(0)?, row.real(1)?)))
            .collect()
        })
    }
}

impl SourceStore for SqlRegistry {
    fn source_cursor(&self, operation: &str, provider: &str) -> io::Result<Option<String>> {
        self.read(|tx| {
            tx.query_opt(
                "SELECT cursor FROM ai6_source_cursors WHERE operation = $1 AND provider = $2",
                &[operation.into(), provider.into()],
            )?
            .map(|row| row.text(0))
            .transpose()
        })
    }

    fn source_cursor_updated(&self, operation: &str, provider: &str) -> io::Result<Option<f64>> {
        self.read(|tx| {
            tx.query_opt(
                "SELECT updated FROM ai6_source_cursors WHERE operation = $1 AND provider = $2",
                &[operation.into(), provider.into()],
            )?
            .map(|row| row.real(0))
            .transpose()
            // `0` is a cursor stored before its time was kept.
            .map(|updated| updated.filter(|updated| *updated > 0.0))
        })
    }

    fn set_source_cursor(&self, operation: &str, provider: &str, cursor: &str) -> io::Result<()> {
        self.write(|tx, revision| {
            let now = tx.now()?;
            tx.execute(
                "INSERT INTO ai6_source_cursors (operation, provider, cursor, revision, updated) \
                 VALUES ($1, $2, $3, $4, $5) ON CONFLICT (operation, provider) \
                 DO UPDATE SET cursor = excluded.cursor, revision = excluded.revision, \
                 updated = excluded.updated",
                &[
                    operation.into(),
                    provider.into(),
                    cursor.into(),
                    revision.into(),
                    now.into(),
                ],
            )?;
            Ok(())
        })
    }

    fn ingest_source_item_as(
        &self,
        operation: &str,
        provider: &str,
        item: &SourceItem,
        received_by: &str,
        roles: IntakeRoles<'_>,
    ) -> io::Result<Ingest> {
        let mut brief = source_brief(operation, provider, item, &self.current_limits().sources);
        brief.role = roles.first();
        brief.validate()?;
        self.write(|tx, revision| {
            let mut brief = brief.clone();
            brief.enter_as(allot_in(
                tx,
                revision,
                &source_entry(operation, provider, item),
                &self.current_limits().briefs,
            )?);
            brief.provenance = Some(source_provenance(provider, item, &brief, received_by));
            let key = brief.key();
            if super::purge::tombstoned(tx, &key)? {
                return Ok(Ingest::Finished);
            }
            let Some(row) = tx.query_opt(
                "SELECT state, brief FROM ai6_briefs WHERE key = $1",
                &[key.as_str().into()],
            )?
            else {
                insert_brief(tx, &brief, revision, &self.current_limits().briefs)?;
                return Ok(Ingest::Queued);
            };
            match row.text(0)?.as_str() {
                "done" => return Ok(Ingest::Finished),
                "failed" => return Ok(Ingest::Failed),
                "claimed" | "held" => return Ok(Ingest::InFlight),
                _ => {}
            }
            let outcome = refresh_queued(&mut brief, from_json(&row.text(1)?, "brief")?, roles);
            if outcome == Ingest::Updated {
                tx.execute(
                    "UPDATE ai6_briefs SET brief = $2, provenance = $3, revision = $4 WHERE key = $1",
                    &[
                        key.as_str().into(),
                        brief_json(&brief, &self.current_limits().briefs)?.into(),
                        provenance_json(&brief)?.into(),
                        revision.into(),
                    ],
                )?;
            }
            Ok(outcome)
        })
    }

    fn unreported_source_briefs(&self) -> io::Result<Vec<FinishedSourceBrief>> {
        self.read(|tx| {
            let rows = tx.query(
                "SELECT key, state, brief, outcome, finished_provenance FROM ai6_briefs \
                 WHERE state IN ('done', 'failed') AND reported = 0 AND report_attempts < $1 \
                 ORDER BY key LIMIT $2",
                &[
                    row_limit(self.current_limits().sources.report_attempts).into(),
                    row_limit(self.current_limits().briefs.records)
                        .saturating_mul(8)
                        .into(),
                ],
            )?;
            let mut finished = Vec::new();
            for row in rows {
                let Ok(brief) = stored_brief(&row.text(2)?, row.opt_text(4)?) else {
                    continue;
                };
                if !brief.source.starts_with(SOURCE_BRIEF_PREFIX) {
                    continue;
                }
                let ok = row.text(1)? == "done";
                let outcome = match row.opt_text(3)? {
                    Some(text) => from_json(&text, "filed outcome")?,
                    None => MissionOutcome::bare(ok),
                };
                finished.push(FinishedSourceBrief { brief, outcome, ok });
            }
            finished.sort_by_key(|entry| entry.brief.key());
            Ok(finished)
        })
    }

    fn mark_source_reported(
        &self,
        finished: &FinishedSourceBrief,
        reported: bool,
    ) -> io::Result<()> {
        self.write(|tx, revision| {
            tx.execute(
                "UPDATE ai6_briefs SET report_attempts = report_attempts + 1, reported = $2, \
                 revision = $3 WHERE key = $1",
                &[
                    finished.brief.key().into(),
                    reported.into(),
                    revision.into(),
                ],
            )?;
            Ok(())
        })
    }
}

/// A brief's state, stored record, held record and outcome, when the Registry has it.
struct VettedRow {
    state: String,
    brief: Brief,
    held: Option<HeldBrief>,
    outcome: Option<MissionOutcome>,
}

fn vetted_row(tx: &mut Tx<'_>, key: &str) -> io::Result<Option<VettedRow>> {
    let Some(row) = tx.query_opt(
        "SELECT state, brief, held, outcome FROM ai6_briefs WHERE key = $1",
        &[key.into()],
    )?
    else {
        return Ok(None);
    };
    Ok(Some(VettedRow {
        state: row.text(0)?,
        brief: from_json(&row.text(1)?, "brief")?,
        held: row
            .opt_text(2)?
            .map(|text| from_json::<HeldBrief>(&text, "held brief"))
            .transpose()?,
        outcome: row
            .opt_text(3)?
            .map(|text| from_json(&text, "filed outcome"))
            .transpose()?,
    }))
}

fn clearance_in(tx: &mut Tx<'_>, key: &str) -> io::Result<Option<Clearance>> {
    let text = match tx.query_opt(
        "SELECT clearance FROM ai6_briefs WHERE key = $1",
        &[key.into()],
    )? {
        Some(row) => row.opt_text(0)?,
        None => None,
    };
    text.map(|text| from_json(&text, "clearance")).transpose()
}

fn not_held() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "the Operation holds no such brief")
}

/// Whether `row` is held by `operation`.
fn held_by<'a>(row: &'a VettedRow, operation: &str, key: &str) -> Option<&'a HeldBrief> {
    row.held
        .as_ref()
        .filter(|held| held.operation == operation && held.brief.key() == key)
}

impl VettingStore for SqlRegistry {
    fn hold_brief(
        &self,
        operation: &str,
        key: &str,
        vetting: &Vetting,
        at: f64,
    ) -> io::Result<Option<HeldBrief>> {
        validate_registry_key(operation)?;
        validate_registry_key(key)?;
        self.write(|tx, revision| {
            let Some(row) = tx.query_opt(
                "SELECT brief FROM ai6_briefs WHERE key = $1 AND state = 'new'",
                &[key.into()],
            )?
            else {
                return Ok(None);
            };
            let held_here = tx
                .query(
                    "SELECT held FROM ai6_briefs WHERE state = 'held' LIMIT $1",
                    &[row_limit(self.current_limits().held.records)
                        .saturating_add(1)
                        .into()],
                )?
                .iter()
                .filter_map(|row| row.opt_text(0).ok().flatten())
                .filter_map(|text| serde_json::from_str::<HeldBrief>(&text).ok())
                .filter(|held| held.operation == operation)
                .count();
            if !self
                .current_limits()
                .held
                .per_operation
                .allows(held_here + 1)
            {
                return Err(too_many_held(operation, &self.current_limits().held));
            }
            let held = HeldBrief {
                operation: operation.to_owned(),
                brief: from_json(&row.text(0)?, "brief")?,
                vetting: vetting.clone(),
                held_at: at,
            };
            held.validate()?;
            let text = bounded_json(
                &held,
                self.current_limits().held_record_bytes(),
                "held brief",
            )?;
            tx.execute(
                "UPDATE ai6_briefs SET state = 'held', held = $2, revision = $3 WHERE key = $1",
                &[key.into(), text.into(), revision.into()],
            )?;
            Ok(Some(held))
        })
    }

    fn held_briefs(&self, operation: &str, limit: usize) -> io::Result<Vec<HeldBrief>> {
        validate_registry_key(operation)?;
        check_limit(limit, &self.current_limits().held)?;
        self.read(|tx| {
            let rows = tx.query(
                "SELECT held FROM ai6_briefs WHERE state = 'held' ORDER BY key LIMIT $1",
                &[row_limit(self.current_limits().held.records)
                    .saturating_add(1)
                    .into()],
            )?;
            let mut held = Vec::new();
            for row in rows {
                if let Some(text) = row.opt_text(0)?
                    && let Ok(record) = serde_json::from_str::<HeldBrief>(&text)
                    && record.validate().is_ok()
                    && record.operation == operation
                {
                    held.push(record);
                }
            }
            held.sort_by(|left, right| {
                left.held_at
                    .total_cmp(&right.held_at)
                    .then_with(|| left.brief.key().cmp(&right.brief.key()))
            });
            held.truncate(limit);
            Ok(held)
        })
    }

    fn release_held(&self, operation: &str, key: &str, by: &str, at: f64) -> io::Result<Brief> {
        validate_registry_key(operation)?;
        validate_registry_key(key)?;
        check_actor(by, "", &self.current_limits().held)?;
        self.write(|tx, revision| {
            let row = vetted_row(tx, key)?.ok_or_else(not_held)?;
            match row.state.as_str() {
                "held" => {
                    let held = held_by(&row, operation, key).ok_or_else(not_held)?;
                    let kinds = held.vetting.kinds().into_iter().collect::<Vec<_>>();
                    let digest = content_digest(&held.brief);
                    let clearance =
                        merge_clearance(clearance_in(tx, key)?, &digest, &kinds, by, at);
                    tx.execute(
                        "UPDATE ai6_briefs SET state = 'new', held = NULL, clearance = $2, \
                         revision = $3 WHERE key = $1",
                        &[key.into(), to_json(&clearance)?.into(), revision.into()],
                    )?;
                    Ok(held.brief.clone())
                }
                // Released already.
                "new"
                    if clearance_in(tx, key)?
                        .is_some_and(|clearance| !clearance.kinds_for(&row.brief).is_empty()) =>
                {
                    Ok(row.brief)
                }
                "new" => Err(not_held()),
                _ => Err(already_decided()),
            }
        })
    }

    fn refuse_held(
        &self,
        operation: &str,
        key: &str,
        by: &str,
        reason: &str,
        at: f64,
    ) -> io::Result<Brief> {
        validate_registry_key(operation)?;
        validate_registry_key(key)?;
        check_actor(by, reason, &self.current_limits().held)?;
        self.write(|tx, revision| {
            let row = vetted_row(tx, key)?.ok_or_else(not_held)?;
            match row.state.as_str() {
                "held" => {
                    let held = held_by(&row, operation, key).ok_or_else(not_held)?;
                    let outcome = refused_outcome(held, by, reason, at);
                    finish_in(
                        tx,
                        &held.brief,
                        &outcome,
                        false,
                        None,
                        revision,
                        &self.current_limits().briefs,
                    )?;
                    Ok(held.brief.clone())
                }
                "failed" if row.outcome.as_ref().is_some_and(MissionOutcome::is_refused) => {
                    Ok(row.brief)
                }
                "new" => Err(not_held()),
                _ => Err(already_decided()),
            }
        })
    }

    fn withdraw_brief(
        &self,
        operation: &str,
        key: &str,
        by: &str,
        note: &str,
        at: f64,
    ) -> io::Result<Brief> {
        validate_registry_key(operation)?;
        validate_registry_key(key)?;
        check_actor(by, note, &self.current_limits().held)?;
        self.write(|tx, revision| {
            let row = vetted_row(tx, key)?.ok_or_else(not_queued)?;
            let ours = row.brief.operation.as_deref() == Some(operation);
            let brief = match row.state.as_str() {
                "new" if ours => row.brief,
                "held" => held_by(&row, operation, key)
                    .ok_or_else(not_queued)?
                    .brief
                    .clone(),
                "failed"
                    if ours
                        && row
                            .outcome
                            .as_ref()
                            .is_some_and(MissionOutcome::is_withdrawn) =>
                {
                    return Ok(row.brief);
                }
                "new" => return Err(not_queued()),
                _ => return Err(already_decided()),
            };
            finish_in(
                tx,
                &brief,
                &withdrawn_outcome(&brief, by, note, at),
                false,
                None,
                revision,
                &self.current_limits().briefs,
            )?;
            Ok(brief)
        })
    }

    fn requeue_held(&self, operation: &str, key: &str) -> io::Result<bool> {
        validate_registry_key(operation)?;
        validate_registry_key(key)?;
        self.write(|tx, revision| {
            let Some(row) = vetted_row(tx, key)? else {
                return Ok(false);
            };
            if row.state != "held" || held_by(&row, operation, key).is_none() {
                return Ok(false);
            }
            tx.execute(
                "UPDATE ai6_briefs SET state = 'new', held = NULL, revision = $2 WHERE key = $1",
                &[key.into(), revision.into()],
            )?;
            Ok(true)
        })
    }

    fn clearance(&self, key: &str) -> io::Result<Option<Clearance>> {
        validate_registry_key(key)?;
        self.read(|tx| clearance_in(tx, key))
    }

    fn clear_brief(
        &self,
        key: &str,
        digest: &str,
        kinds: &[FindingKind],
        by: &str,
        at: f64,
    ) -> io::Result<Option<Clearance>> {
        validate_registry_key(key)?;
        check_actor(by, "", &self.current_limits().held)?;
        self.write(|tx, revision| {
            let row = vetted_row(tx, key)?
                .filter(|row| row.state == "new")
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "no such brief is queued")
                })?;
            if content_digest(&row.brief) != digest {
                return Ok(None);
            }
            let clearance = merge_clearance(clearance_in(tx, key)?, digest, kinds, by, at);
            tx.execute(
                "UPDATE ai6_briefs SET clearance = $2, revision = $3 WHERE key = $1",
                &[key.into(), to_json(&clearance)?.into(), revision.into()],
            )?;
            Ok(Some(clearance))
        })
    }

    fn promote_cleared(
        &self,
        operation: &str,
        proposal_id: &str,
        received_by: &str,
        kinds: &[FindingKind],
        by: &str,
        at: f64,
    ) -> io::Result<Brief> {
        validate_registry_key(operation)?;
        validate_registry_key(proposal_id)?;
        check_actor(by, "", &self.current_limits().held)?;
        self.write(|tx, revision| {
            let brief = promote_in(
                tx,
                revision,
                operation,
                proposal_id,
                received_by,
                &self.current_limits().briefs,
            )?;
            let key = brief.key();
            if brief_state(tx, &key)?.as_deref() == Some("new") {
                let digest = content_digest(&brief);
                let clearance = merge_clearance(clearance_in(tx, &key)?, &digest, kinds, by, at);
                tx.execute(
                    "UPDATE ai6_briefs SET clearance = $2, revision = $3 WHERE key = $1",
                    &[key.into(), to_json(&clearance)?.into(), revision.into()],
                )?;
            }
            Ok(brief)
        })
    }
}
