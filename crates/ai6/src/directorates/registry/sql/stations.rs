//! Station check-ins and settings, and the Headquarters lease.

use std::io;
use std::time::Duration;

use super::db::{Row, Tx};
use super::{SqlRegistry, row_limit};
use crate::directorates::m::placement::ResourceLimits;
use crate::directorates::registry::store::{
    HeadquartersLease, StationRecord, StationSettings, StationStore, check_election,
    check_in_record, check_settings, elected, invalid_data, validate_station_id,
};

/// The Headquarters lease, read in the transaction that may replace it.
const HEADQUARTERS: &str = "SELECT station, expires, term FROM ai6_headquarters WHERE id = 1";

pub(super) fn headquarters_in(tx: &mut Tx<'_>) -> io::Result<Option<HeadquartersLease>> {
    tx.query_opt(HEADQUARTERS, &[])?
        .map(|row| headquarters_row(&row))
        .transpose()
}

fn headquarters_row(row: &Row) -> io::Result<HeadquartersLease> {
    let station = row.text(0)?;
    let expires = row.real(1)?;
    validate_station_id(&station)?;
    if !expires.is_finite() {
        return Err(invalid_data("invalid Headquarters lease expiry"));
    }
    Ok(HeadquartersLease {
        station,
        expires,
        term: u64::try_from(row.int(2)?).map_err(|_| invalid_data("invalid Headquarters term"))?,
    })
}

#[cfg(test)]
impl SqlRegistry {
    pub(crate) fn drop_station_row(&self, station: &str, record: &str) {
        self.write(|tx, revision| {
            tx.execute(
                "INSERT INTO ai6_stations (station, record, revision) VALUES ($1, $2, $3) \
                 ON CONFLICT (station) DO UPDATE SET record = excluded.record, \
                 revision = excluded.revision",
                &[station.into(), record.into(), revision.into()],
            )?;
            Ok::<_, io::Error>(())
        })
        .unwrap();
    }
}

impl StationStore for SqlRegistry {
    fn check_in(&self, station: &str, check_in: crate::wire::CheckIn) -> io::Result<()> {
        validate_station_id(station)?;
        self.write(|tx, revision| {
            let record = String::from_utf8(check_in_record(
                station,
                check_in,
                tx.now()?,
                &self.current_limits().stations,
            )?)
            .map_err(|_| invalid_data("station record is not UTF-8"))?;
            tx.execute(
                "INSERT INTO ai6_stations (station, record, revision) VALUES ($1, $2, $3) \
                 ON CONFLICT (station) DO UPDATE SET record = excluded.record, \
                 revision = excluded.revision",
                &[station.into(), record.into(), revision.into()],
            )?;
            Ok(())
        })
    }

    fn stations(&self, within: Duration) -> io::Result<Vec<StationRecord>> {
        let (rows, now) = self.read(|tx| {
            let rows = tx.query(
                "SELECT record FROM ai6_stations ORDER BY station LIMIT $1",
                &[row_limit(self.current_limits().stations.records)
                    .saturating_add(1)
                    .into()],
            )?;
            Ok::<_, io::Error>((rows, tx.now()?))
        })?;
        if !self.current_limits().stations.records.allows(rows.len()) {
            return Err(invalid_data(format!(
                "Registry has more than {} station records",
                self.current_limits().stations.records
            )));
        }
        let window = within.as_secs_f64();
        let mut stations = Vec::with_capacity(rows.len());
        for row in rows {
            let text = row.text(0)?;
            if !self
                .current_limits()
                .stations
                .record_bytes
                .allows(text.len())
            {
                continue;
            }
            let Ok(record) = serde_json::from_str::<StationRecord>(&text) else {
                continue;
            };
            if now - record.seen() <= window {
                stations.push(record);
            }
        }
        Ok(stations)
    }

    fn station_settings(&self, station: &str) -> io::Result<Option<StationSettings>> {
        validate_station_id(station)?;
        let rows = self.read_one(
            "SELECT max_concurrent_missions, min_free_memory_mb, max_cpu_percent \
             FROM ai6_station_settings WHERE station = $1",
            &[station.into()],
        )?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let memory = u64::try_from(row.int(1)?).ok();
        let cpu = u32::try_from(row.int(2)?).ok();
        usize::try_from(row.int(0)?)
            .ok()
            .zip(memory.zip(cpu))
            .and_then(|(capacity, (memory, cpu))| {
                StationSettings::try_new(station, capacity)
                    .and_then(|settings| {
                        settings
                            .into_builder()
                            .resource_limits(ResourceLimits::new(memory, cpu))
                            .map(|builder| builder.build())
                    })
                    .ok()
            })
            .map(Some)
            .ok_or_else(|| invalid_data("Station settings are invalid"))
    }

    fn set_station_settings(&self, station: &str, settings: &StationSettings) -> io::Result<()> {
        check_settings(station, settings, &self.current_limits().stations)?;
        let limits = settings.resource_limits();
        self.write(|tx, revision| {
            tx.execute(
                "INSERT INTO ai6_station_settings \
                 (station, max_concurrent_missions, min_free_memory_mb, max_cpu_percent, revision) \
                 VALUES ($1, $2, $3, $4, $5) ON CONFLICT (station) DO UPDATE SET \
                 max_concurrent_missions = excluded.max_concurrent_missions, \
                 min_free_memory_mb = excluded.min_free_memory_mb, \
                 max_cpu_percent = excluded.max_cpu_percent, \
                 revision = excluded.revision",
                &[
                    station.into(),
                    settings.max_concurrent_missions().into(),
                    i64::try_from(limits.min_free_memory_mb)
                        .map_err(|_| invalid_data("minimum free memory is too large"))?
                        .into(),
                    limits.max_cpu_percent.into(),
                    revision.into(),
                ],
            )?;
            Ok(())
        })
    }

    fn elect(&self, station: &str, ttl: Duration) -> io::Result<bool> {
        check_election(station, ttl)?;
        self.write(|tx, revision| {
            let current = headquarters_in(tx)?;
            let Some(lease) = elected(current.as_ref(), station, ttl, tx.now()?) else {
                return Ok(false);
            };
            tx.execute(
                "INSERT INTO ai6_headquarters (id, station, expires, term, revision) \
                 VALUES (1, $1, $2, $3, $4) ON CONFLICT (id) DO UPDATE SET \
                 station = excluded.station, expires = excluded.expires, term = excluded.term, \
                 revision = excluded.revision",
                &[
                    lease.station().into(),
                    lease.expires().into(),
                    i64::try_from(lease.term())
                        .map_err(|_| invalid_data("Headquarters term overflow"))?
                        .into(),
                    revision.into(),
                ],
            )?;
            Ok(true)
        })
    }

    fn headquarters(&self) -> io::Result<Option<HeadquartersLease>> {
        self.read_one(HEADQUARTERS, &[])?
            .first()
            .map(headquarters_row)
            .transpose()
    }
}
