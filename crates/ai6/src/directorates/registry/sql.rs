//! The Registry in a SQL database: [`SqlRegistry`], a
//! [`RegistryBackend`](super::backend::RegistryBackend) kept in SQLite (one Station, tests)
//! or PostgreSQL (every Station of an HA deployment, with no shared filesystem).
//!
//! Each record family has its own table, holding the record as JSON text in the shape the
//! file Registry writes, beside the columns a lookup needs. Every write transaction first
//! advances the Registry's clock row, a row lock that serializes writers across Stations as
//! the file Registry's directory lock does; the brief leases, the Headquarters election and
//! Run fencing therefore keep the file Registry's guarantees, terms and fences. Each
//! row carries the revision of the write that last changed it. Leases expire on the
//! database's clock, read in the transaction that writes them, so the Stations' own clocks
//! do not decide who holds a lease.
//!
//! The schema, version 1, is created on first use; a database whose schema version is newer
//! is refused, when it is opened and on every write. Secrets are never stored: access
//! tokens are kept by digest, and credentials stay in Q's secret backends.
//!
//! A PostgreSQL location takes, besides the server's own parameters: `sslmode`
//! (`verify-full`, the default: TLS with the server's certificate checked against the
//! platform's roots, or only `sslrootcert=PATH` when given; `require`: TLS without checking
//! the certificate; `disable`: no TLS). A password not in the location comes from
//! [`SqlOptions::with_password`]. [`weakenings`] names what a location gives up; [`redact`]
//! hides its password for messages.

mod accounts;
mod agent_links;
mod agents;
mod api_keys;
mod approvals;
mod briefs;
mod charges;
mod controls;
pub(crate) mod db;
mod factors;
mod holds;
mod knowledge;
mod ledgers;
mod mission_issues;
mod oo_preferences;
#[cfg(feature = "postgres")]
mod postgres;
mod principals;
mod purge;
mod records;
mod reports;
mod reviews;
mod runs;
mod sealed;
mod stations;
mod steps;
mod transcripts;
mod trials;

use std::fmt;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use zeroize::Zeroizing;

use db::{Clock, Database, Location, Tx};

use super::backend::Limited;
use super::limits::{LiveLimits, RegistryLimits};
use crate::bounds::Limit;

/// How a SQL Registry or roster connects to PostgreSQL: a password kept out of the location,
/// and timeouts derived from the Headquarters lease, so a Station that stalls inside a
/// transaction is cut off well before the others need to take over from it.
///
/// From a lease `L`: a statement, a wait for a lock and an idle open transaction are ended
/// after `L/4` (`statement_timeout`, `lock_timeout`, `idle_in_transaction_session_timeout`,
/// set on each run); connecting gives up and TCP keepalives start after `L/6`
/// (`connect_timeout`, `keepalives_idle`), probe every `L/60` (`keepalives_interval`; both in
/// whole seconds, one at least, as Linux takes no less), and
/// unacknowledged data drops the connection after `L/4` (`tcp_user_timeout`, where the
/// platform has it). A location that sets one of them
/// itself (a parameter, or `-c` in `options`) keeps its own. SQLite ignores these, and waits
/// for another connection's lock for its busy timeout instead.
///
/// The options also carry the [`RegistryLimits`] the opened Registry applies, whichever store
/// the location names.
#[derive(Clone)]
pub struct SqlOptions {
    lease: Duration,
    password: Option<Zeroizing<String>>,
    busy_timeout: Duration,
    limits: RegistryLimits,
}

impl fmt::Debug for SqlOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SqlOptions")
            .field("lease", &self.lease)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("busy_timeout", &self.busy_timeout)
            .field("limits", &self.limits)
            .finish()
    }
}

impl Default for SqlOptions {
    /// Timeouts for the default Headquarters lease, [`DEFAULT_LEASE`](super::store::DEFAULT_LEASE).
    fn default() -> Self {
        Self::for_lease(super::store::DEFAULT_LEASE)
    }
}

#[cfg_attr(
    not(feature = "postgres"),
    allow(dead_code, reason = "only PostgreSQL connections read these")
)]
impl SqlOptions {
    /// Timeouts derived from a Headquarters lease of `lease`.
    pub fn for_lease(lease: Duration) -> Self {
        Self {
            lease,
            password: None,
            busy_timeout: crate::bootstrap::DEFAULT_SQLITE_BUSY_TIMEOUT,
            limits: RegistryLimits::default(),
        }
    }

    /// The limits the opened Registry applies. Default [`RegistryLimits::default`].
    #[must_use]
    pub fn with_limits(mut self, limits: RegistryLimits) -> Self {
        self.limits = limits;
        self
    }

    /// How long a SQLite connection waits for a lock another connection holds. Default 30 s.
    #[must_use]
    pub fn with_busy_timeout(mut self, timeout: Duration) -> Self {
        self.busy_timeout = timeout;
        self
    }

    /// The limits the opened Registry applies.
    pub fn limits(&self) -> &RegistryLimits {
        &self.limits
    }

    pub(crate) fn busy_timeout(&self) -> Duration {
        self.busy_timeout
    }

    /// The password to connect with when the location gives none.
    #[must_use]
    pub fn with_password(mut self, password: impl Into<String>) -> Self {
        self.password = Some(Zeroizing::new(password.into()));
        self
    }

    pub(crate) fn password(&self) -> Option<&str> {
        self.password.as_deref().map(String::as_str)
    }

    fn fraction(&self, divisor: u32) -> Duration {
        self.lease / divisor
    }

    pub(crate) fn statement_timeout(&self) -> Duration {
        self.fraction(4)
    }

    pub(crate) fn lock_timeout(&self) -> Duration {
        self.fraction(4)
    }

    pub(crate) fn idle_in_transaction_timeout(&self) -> Duration {
        self.fraction(4)
    }

    pub(crate) fn connect_timeout(&self) -> Duration {
        self.fraction(6)
    }

    pub(crate) fn keepalives_idle(&self) -> Duration {
        whole_seconds(self.fraction(6))
    }

    pub(crate) fn keepalives_interval(&self) -> Duration {
        whole_seconds(self.fraction(60))
    }

    pub(crate) fn tcp_user_timeout(&self) -> Duration {
        self.fraction(4)
    }
}

/// `duration` rounded up to whole seconds, one at least. A TCP keepalive time is whole seconds
/// on Linux and macOS, and a shorter one is truncated to 0, which `setsockopt` refuses with
/// `EINVAL`: the connection then never opens.
fn whole_seconds(duration: Duration) -> Duration {
    Duration::from_secs(duration.as_secs() + u64::from(duration.subsec_nanos() > 0))
        .max(Duration::from_secs(1))
}

/// What a location asks of TLS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TlsMode {
    /// Encrypted, with the server's certificate verified against the trusted roots and its
    /// name: the default.
    VerifyFull,
    /// Encrypted, with any certificate accepted.
    Require,
    /// Not encrypted.
    Disable,
}

/// One query parameter of a location, decoded, with the pair as written.
pub(crate) struct Parameter<'a> {
    pub(crate) key: String,
    pub(crate) value: String,
    #[cfg_attr(
        not(feature = "postgres"),
        allow(
            dead_code,
            reason = "only a PostgreSQL connection rebuilds its location"
        )
    )]
    pub(crate) written: &'a str,
}

/// A location before its query, and its query parameters.
pub(crate) fn parameters(location: &str) -> io::Result<(&str, Vec<Parameter<'_>>)> {
    let (base, query) = location.split_once('?').unwrap_or((location, ""));
    let mut pairs = Vec::new();
    for written in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = written.split_once('=').unwrap_or((written, ""));
        pairs.push(Parameter {
            key: decode(key)?,
            value: decode(value)?,
            written,
        });
    }
    Ok((base, pairs))
}

fn decode(text: &str) -> io::Result<String> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let byte = text
                .get(index + 1..index + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                .ok_or_else(|| invalid_input("a location has a malformed %-escape"))?;
            decoded.push(byte);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).map_err(|_| invalid_input("a location is not UTF-8"))
}

pub(crate) fn invalid_input(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

/// The TLS a PostgreSQL location asks for.
///
/// # Errors
///
/// `InvalidInput` for an `sslmode` other than `verify-full`, `require` or `disable`.
pub(crate) fn tls_mode(location: &str) -> io::Result<TlsMode> {
    let mut mode = TlsMode::VerifyFull;
    for parameter in parameters(location)?.1 {
        if parameter.key == "sslmode" {
            mode = match parameter.value.as_str() {
                "verify-full" => TlsMode::VerifyFull,
                "require" => TlsMode::Require,
                "disable" => TlsMode::Disable,
                other => {
                    return Err(invalid_input(format!(
                        "sslmode {other:?} is not supported: use verify-full (the default), require or disable"
                    )));
                }
            };
        }
    }
    Ok(mode)
}

fn is_postgres(location: &str) -> bool {
    location.starts_with("postgres://") || location.starts_with("postgresql://")
}

/// `location` with any password it carries replaced by `***`, for messages and logs.
pub fn redact(location: &str) -> String {
    if !is_postgres(location) {
        return location.to_owned();
    }
    let (scheme, rest) = location.split_once("://").unwrap_or(("", location));
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let authority = match authority.rsplit_once('@') {
        Some((userinfo, host)) => match userinfo.split_once(':') {
            Some((user, _)) => format!("{user}:***@{host}"),
            None => authority.to_owned(),
        },
        None => authority.to_owned(),
    };
    let tail = match tail.split_once('?') {
        Some((path, query)) => {
            let query = query
                .split('&')
                .map(|pair| match pair.split_once('=') {
                    Some(("password", _)) => "password=***".to_owned(),
                    _ => pair.to_owned(),
                })
                .collect::<Vec<_>>()
                .join("&");
            format!("{path}?{query}")
        }
        None => tail.to_owned(),
    };
    format!("{scheme}://{authority}{tail}")
}

/// What `location` gives up against the defaults, worded for a log line: a connection that
/// is not encrypted or whose server is not verified, and a password that a process listing
/// shows. Empty for a directory, a SQLite file, or a PostgreSQL location at the defaults.
pub fn weakenings(location: &str) -> Vec<String> {
    if !is_postgres(location) {
        return Vec::new();
    }
    let mut weaker = Vec::new();
    match tls_mode(location) {
        Ok(TlsMode::Disable) => {
            weaker.push("the PostgreSQL connection is not encrypted (sslmode=disable)".to_owned())
        }
        Ok(TlsMode::Require) => weaker.push(
            "the PostgreSQL server's certificate is not verified (sslmode=require)".to_owned(),
        ),
        Ok(TlsMode::VerifyFull) | Err(_) => {}
    }
    if redact(location) != location {
        weaker.push(
            "the PostgreSQL password is in the location, where a process listing shows it; \
             name a password secret in the bootstrap file instead"
                .to_owned(),
        );
    }
    weaker
}

/// Runs `sql` on a run of its own at the PostgreSQL `location`.
#[cfg(all(test, feature = "postgres"))]
pub(crate) fn postgres_admin(location: &str, sql: &str) -> io::Result<()> {
    postgres::admin(location, sql)
}

/// The Registry kept in a SQLite or PostgreSQL database.
///
/// Open one per Station with [`SqlRegistry::open`]; every handle on the same database sees
/// the same records.
#[derive(Debug)]
pub struct SqlRegistry {
    db: Database,
    limits: LiveLimits,
}

impl SqlRegistry {
    /// Opens the Registry at `location` with the default [`SqlOptions`].
    ///
    /// # Errors
    ///
    /// As [`SqlRegistry::open_with`].
    pub fn open(location: &str) -> io::Result<Self> {
        Self::open_with(location, &SqlOptions::default())
    }

    /// Opens the Registry at `location`, creating or upgrading its tables.
    ///
    /// `location` is `sqlite:PATH` (or `sqlite://PATH`) for a SQLite file, or a PostgreSQL
    /// connection URL (`postgres://` or `postgresql://`), whose parameters (such as
    /// `options=-c search_path=…` for a schema) pass to the server, besides those this module
    /// reads (`sslmode`, `sslrootcert`).
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a location that is neither or an unsupported `sslmode`,
    /// `Unsupported` when this build lacks that database's cargo feature (`sqlite`,
    /// `postgres`) or the schema is newer than this build, and the database's own error when
    /// it cannot be reached or its certificate is not trusted.
    pub fn open_with(location: &str, options: &SqlOptions) -> io::Result<Self> {
        let location = Location::parse(location).ok_or_else(|| {
            invalid_input("a SQL Registry location starts with sqlite: or postgres://")
        })?;
        Ok(Self {
            db: Database::open(location, options)?,
            limits: LiveLimits::new(options.limits.clone()),
        })
    }

    /// The transactions this handle has made, and the statements it ran.
    #[cfg(test)]
    pub(crate) fn tally(&self) -> (u64, u64) {
        self.db.tally().totals()
    }

    fn read<T, E: From<io::Error>>(
        &self,
        work: impl FnOnce(&mut Tx<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        self.db.read(work)
    }

    /// One query that writes nothing, without a transaction around it.
    fn read_one(&self, sql: &str, params: &[db::Value]) -> io::Result<Vec<db::Row>> {
        self.db.read_one(sql, params)
    }

    fn write<T, E: From<io::Error>>(
        &self,
        work: impl FnOnce(&mut Tx<'_>, i64) -> Result<T, E>,
    ) -> Result<T, E> {
        self.db.write(Clock::Registry, work)
    }
}

impl SqlRegistry {
    /// The limits in force now.
    fn current_limits(&self) -> Arc<RegistryLimits> {
        self.limits.get()
    }
}

impl Limited for SqlRegistry {
    fn limits(&self) -> Arc<RegistryLimits> {
        self.limits.get()
    }

    fn set_limits(&self, limits: RegistryLimits) {
        self.limits.set(limits);
    }
}

/// A record as stored: compact JSON.
fn to_json(value: &impl Serialize) -> io::Result<String> {
    serde_json::to_string(value).map_err(io::Error::other)
}

/// A record as stored, refused past `limit` bytes as the file Registry refuses it.
fn bounded_json(value: &impl Serialize, limit: Limit, what: &str) -> io::Result<String> {
    let text = to_json(value)?;
    if !limit.allows(text.len()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{what} exceeds the size limit"),
        ));
    }
    Ok(text)
}

/// `limit` as a SQL row count: `i64::MAX` when there is none.
fn row_limit(limit: Limit) -> i64 {
    limit
        .get()
        .and_then(|bound| i64::try_from(bound).ok())
        .unwrap_or(i64::MAX)
}

/// Reads a stored record; a malformed one is `InvalidData`.
fn from_json<T: DeserializeOwned>(text: &str, what: &str) -> io::Result<T> {
    serde_json::from_str(text).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid {what}: {error}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::registry::backend::*;
    use crate::directorates::registry::suite;

    #[test]
    fn a_password_never_reaches_a_message_and_weakenings_are_named() {
        assert_eq!(
            redact("postgres://ai6:s3cret@db.internal:5432/ai6?sslmode=require&password=two"),
            "postgres://ai6:***@db.internal:5432/ai6?sslmode=require&password=***"
        );
        assert_eq!(redact("postgres://ai6@db/ai6"), "postgres://ai6@db/ai6");
        assert_eq!(
            redact("sqlite:C:/state/registry.db"),
            "sqlite:C:/state/registry.db"
        );
        assert!(weakenings("postgres://ai6@db/ai6").is_empty());
        assert!(
            weakenings("postgres://ai6@db/ai6?sslmode=verify-full&sslrootcert=ca.pem").is_empty()
        );
        assert!(weakenings("sqlite:registry.db").is_empty());
        let named = weakenings("postgres://ai6:pw@db/ai6?sslmode=disable");
        assert_eq!(named.len(), 2, "{named:?}");
        assert!(named[0].contains("not encrypted"));
        assert!(named[1].contains("password"));
        assert!(weakenings("postgres://ai6@db/ai6?sslmode=require")[0].contains("not verified"));
        assert_eq!(
            tls_mode("postgres://ai6@db/ai6?sslmode=prefer")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(!format!("{:?}", SqlOptions::default().with_password("s3cret")).contains("s3cret"));
    }

    #[test]
    fn timeouts_follow_the_headquarters_lease() {
        let options = SqlOptions::for_lease(Duration::from_secs(60));
        assert_eq!(options.lock_timeout(), Duration::from_secs(15));
        assert_eq!(
            options.idle_in_transaction_timeout(),
            Duration::from_secs(15)
        );
        assert_eq!(options.connect_timeout(), Duration::from_secs(10));
        assert_eq!(
            SqlOptions::for_lease(Duration::from_secs(2)).lock_timeout(),
            Duration::from_millis(500),
            "a short lease gives short timeouts"
        );
    }

    #[test]
    fn keepalives_are_whole_seconds_whatever_the_lease() {
        for lease in [
            Duration::from_millis(500),
            Duration::from_secs(3),
            Duration::from_secs(30),
            Duration::from_secs(60),
            Duration::from_secs(61),
        ] {
            let options = SqlOptions::for_lease(lease);
            for keepalive in [options.keepalives_idle(), options.keepalives_interval()] {
                assert!(
                    keepalive >= Duration::from_secs(1) && keepalive.subsec_nanos() == 0,
                    "a {lease:?} lease gave a keepalive of {keepalive:?}: Linux refuses 0 seconds"
                );
            }
        }
        let options = SqlOptions::for_lease(Duration::from_secs(60));
        assert_eq!(options.keepalives_idle(), Duration::from_secs(10));
        assert_eq!(options.keepalives_interval(), Duration::from_secs(1));
        assert_eq!(
            SqlOptions::for_lease(Duration::from_secs(3)).keepalives_idle(),
            Duration::from_secs(1),
            "a short lease still probes every second at least"
        );
    }

    /// Runs `case` on SQLite and, when a server is named, on PostgreSQL, with the location.
    fn on_each_database(case: fn(&str)) {
        #[cfg(feature = "sqlite")]
        case(&suite::SqliteStore::new().location());
        #[cfg(feature = "postgres")]
        match suite::PostgresStore::new() {
            Some(store) => case(&store.location()),
            None => eprintln!("skipped the PostgreSQL run: {}", suite::POSTGRES_URL_ENV),
        }
    }

    #[test]
    fn a_station_older_than_the_schema_stops_writing() {
        on_each_database(|location| {
            let station = SqlRegistry::open(location).unwrap();
            station.check_in("station-a", Default::default()).unwrap();
            // A newer ai6 migrates the database while this Station keeps running.
            station
                .db
                .write(Clock::Registry, |tx, _| {
                    tx.execute(
                        "INSERT INTO ai6_schema (version) VALUES ($1)",
                        &[Value::Int(2)],
                    )
                })
                .unwrap();
            let refused = station
                .check_in("station-a", Default::default())
                .unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::Unsupported, "{refused}");
            assert!(
                station.stations(Duration::from_secs(60)).is_ok(),
                "reading goes on"
            );
            assert_eq!(
                SqlRegistry::open(location).unwrap_err().kind(),
                io::ErrorKind::Unsupported
            );
        });
    }

    fn table_answers(registry: &SqlRegistry, table: &str) -> bool {
        registry
            .db
            .read(|tx| tx.query_opt(&format!("SELECT count(*) FROM {table}"), &[]))
            .is_ok()
    }

    /// Takes away one table and one index, as a database a newer build first opens lacks them.
    fn lose_a_table_and_an_index(registry: &SqlRegistry) {
        registry
            .db
            .write(Clock::Registry, |tx, _| {
                tx.execute("DROP TABLE ai6_issue_proposals", &[])?;
                tx.execute("DROP INDEX ai6_timeline_order", &[])
            })
            .unwrap();
    }

    fn clock_revision(registry: &SqlRegistry) -> i64 {
        registry
            .db
            .read(|tx| {
                tx.query_opt(
                    "SELECT revision FROM ai6_clock WHERE name = $1",
                    &["registry".into()],
                )?
                .ok_or_else(|| io::Error::other("no clock row"))?
                .int(0)
            })
            .unwrap()
    }

    #[test]
    fn a_factor_read_leaves_the_registry_clock_alone_and_a_change_does_not() {
        use crate::directorates::registry::factors::{FactorChange, FactorStore};
        on_each_database(|location| {
            let registry = SqlRegistry::open(location).unwrap();
            registry
                .factor_update("pending", "k", &mut |_| {
                    Ok(FactorChange::Put("v".to_owned()))
                })
                .unwrap();
            let revision = clock_revision(&registry);
            for key in ["k", "nobody"] {
                registry.factor_get("pending", key).unwrap();
            }
            assert_eq!(clock_revision(&registry), revision, "reads write nothing");
            registry
                .factor_update("pending", "nobody", &mut |_| Ok(FactorChange::Keep))
                .unwrap();
            assert!(
                clock_revision(&registry) > revision,
                "a change that keeps what is held is still a write"
            );
        });
    }

    #[test]
    fn what_a_database_lacks_is_made_when_it_is_opened_and_nothing_else_changes() {
        on_each_database(|location| {
            let station = SqlRegistry::open(location).unwrap();
            station.check_in("station-a", Default::default()).unwrap();
            lose_a_table_and_an_index(&station);
            assert!(!table_answers(&station, "ai6_issue_proposals"));
            let revision = clock_revision(&station);

            let again = SqlRegistry::open(location).unwrap();
            assert!(table_answers(&again, "ai6_issue_proposals"));
            let objects = again.db.read(db::schema_objects).unwrap();
            assert!(objects.contains("ai6_timeline_order"), "{objects:?}");
            assert_eq!(clock_revision(&again), revision, "the clock keeps counting");
            assert_eq!(again.stations(Duration::from_secs(60)).unwrap().len(), 1);
            let (rows, version) = again
                .db
                .read(|tx| {
                    let row = tx
                        .query_opt("SELECT count(*), max(version) FROM ai6_schema", &[])?
                        .ok_or_else(|| io::Error::other("no row"))?;
                    Ok::<_, io::Error>((row.int(0)?, row.int(1)?))
                })
                .unwrap();
            assert_eq!((rows, version), (1, 1), "still one row of version 1");
        });
    }

    #[test]
    fn a_database_from_before_tombstones_gains_the_table_when_opened() {
        use crate::directorates::registry::purge::PurgeStore;
        on_each_database(|location| {
            let station = SqlRegistry::open(location).unwrap();
            station.check_in("station-a", Default::default()).unwrap();
            station
                .db
                .write(Clock::Registry, |tx, _| {
                    tx.execute("DROP TABLE ai6_mission_tombstones", &[])
                })
                .unwrap();
            assert!(!table_answers(&station, "ai6_mission_tombstones"));

            let again = SqlRegistry::open(location).unwrap();
            assert!(table_answers(&again, "ai6_mission_tombstones"));
            assert!(!again.mission_deleted("no-such-mission").unwrap());
            assert_eq!(again.stations(Duration::from_secs(60)).unwrap().len(), 1);
        });
    }

    #[test]
    fn stations_opening_together_each_find_the_schema_whole() {
        on_each_database(|location| {
            let open_together = || {
                std::thread::scope(|scope| {
                    let opening: Vec<_> = (0..6)
                        .map(|_| scope.spawn(|| SqlRegistry::open(location).map(|_| ())))
                        .collect();
                    for one in opening {
                        one.join().unwrap().unwrap();
                    }
                });
            };
            open_together();
            let station = SqlRegistry::open(location).unwrap();
            lose_a_table_and_an_index(&station);
            back_before_the_run_rename(&station);
            open_together();
            assert!(table_answers(&station, "ai6_issue_proposals"));
            assert_eq!(step_names(&station), every_step());
        });
    }

    fn alter(registry: &SqlRegistry, sql: &str) {
        registry
            .db
            .write(Clock::Registry, |tx, _| tx.execute(sql, &[]))
            .unwrap();
    }

    /// The recorded steps, by name, with when each was recorded.
    fn step_records(registry: &SqlRegistry) -> Vec<(String, i64)> {
        registry
            .db
            .read(|tx| {
                tx.query(
                    "SELECT name, applied_micros FROM ai6_schema_steps ORDER BY name",
                    &[],
                )?
                .into_iter()
                .map(|row| Ok((row.text(0)?, row.int(1)?)))
                .collect::<io::Result<Vec<_>>>()
            })
            .unwrap()
    }

    fn step_names(registry: &SqlRegistry) -> Vec<String> {
        step_records(registry)
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    }

    /// Every step's name, in the order `step_records` lists them.
    fn every_step() -> Vec<String> {
        let mut names: Vec<String> = steps::STEPS
            .iter()
            .map(|step| step.name.to_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_registry_from_before_agent_link_codes_gains_the_table() {
        use crate::bounds::Limit;
        use crate::directorates::registry::agent_links::{
            AgentLinkRecord, AgentLinkStore, CodeBind,
        };

        on_each_database(|location| {
            let old = SqlRegistry::open(location).unwrap();
            old.check_in("worker", Default::default()).unwrap();
            old.bind_agent_link(
                &AgentLinkRecord::new("l1", "alice", "laptop", "sha256:aa", 10.0),
                Limit::at(4),
            )
            .unwrap();
            alter(&old, "DROP TABLE ai6_agent_link_codes");

            let upgraded = SqlRegistry::open(location).unwrap();
            assert_eq!(upgraded.agent_links(None).unwrap().len(), 1, "links kept");
            upgraded
                .put_agent_link_code("d1", "alice", 1_000.0, 10.0)
                .unwrap();
            let reopened = SqlRegistry::open(location).unwrap();
            assert!(matches!(
                reopened
                    .bind_agent_link_by_code("d1", "l2", "x", "sha256:bb", 20.0, Limit::at(4))
                    .unwrap(),
                CodeBind::Bound(_)
            ));
            assert_eq!(step_records(&upgraded), step_records(&reopened));
        });
    }

    #[test]
    fn a_wrong_agent_link_code_moves_no_clock_and_writes_nothing() {
        use crate::bounds::Limit;
        use crate::directorates::registry::agent_links::{AgentLinkStore, CodeBind};

        fn clocks(registry: &SqlRegistry) -> Vec<i64> {
            registry
                .db
                .read(|tx| tx.query("SELECT revision FROM ai6_clock ORDER BY name", &[]))
                .unwrap()
                .iter()
                .map(|row| row.int(0).unwrap())
                .collect()
        }

        on_each_database(|location| {
            let registry = SqlRegistry::open(location).unwrap();
            registry
                .put_agent_link_code("held", "alice", 1_000.0, 10.0)
                .unwrap();
            let before = clocks(&registry);
            for guess in 0..20 {
                assert_eq!(
                    registry
                        .bind_agent_link_by_code(
                            &format!("guess{guess}"),
                            "l1",
                            "x",
                            "sha256:aa",
                            20.0,
                            Limit::at(4),
                        )
                        .unwrap(),
                    CodeBind::UnknownCode
                );
            }
            assert_eq!(clocks(&registry), before, "a wrong code is not a write");
            assert_eq!(
                registry.agent_link_code_person("held", 20.0).unwrap(),
                Some("alice".to_owned())
            );
        });
    }

    #[test]
    fn an_unreadable_agent_link_row_still_counts_as_standing_for_its_key_and_person() {
        use crate::bounds::Limit;
        use crate::directorates::registry::agent_links::{
            AgentLinkBind, AgentLinkRecord, AgentLinkStore,
        };

        on_each_database(|location| {
            let registry = SqlRegistry::open(location).unwrap();
            alter(
                &registry,
                "INSERT INTO ai6_agent_links (link_id, person, peer, record, revision) \
                 VALUES ('broken', 'alice', 'sha256:aa', 'not json', 1)",
            );
            let bind = |id: &str, person: &str, peer: &str, per_person: u64| {
                registry
                    .bind_agent_link(
                        &AgentLinkRecord::new(id, person, "laptop", peer, 10.0),
                        Limit::at(per_person),
                    )
                    .unwrap()
            };
            assert_eq!(
                bind("l1", "bob", "sha256:aa", 4),
                AgentLinkBind::PeerTaken,
                "its key is taken"
            );
            assert_eq!(
                bind("l2", "alice", "sha256:bb", 1),
                AgentLinkBind::PersonFull,
                "and it counts against its person"
            );
            assert_eq!(bind("l3", "bob", "sha256:cc", 1), AgentLinkBind::Bound);
        });
    }

    #[test]
    fn a_registry_from_before_agent_links_gains_the_table() {
        use crate::bounds::Limit;
        use crate::directorates::registry::agent_links::{
            AgentLinkBind, AgentLinkRecord, AgentLinkStore,
        };

        on_each_database(|location| {
            let old = SqlRegistry::open(location).unwrap();
            old.check_in("worker", Default::default()).unwrap();
            alter(&old, "DROP TABLE ai6_agent_links");

            let upgraded = SqlRegistry::open(location).unwrap();
            assert_eq!(upgraded.stations(Duration::from_secs(60)).unwrap().len(), 1);
            assert!(upgraded.agent_links(None).unwrap().is_empty());
            let link = AgentLinkRecord::new("l1", "alice", "laptop", "sha256:aa", 10.0);
            assert_eq!(
                upgraded.bind_agent_link(&link, Limit::at(4)).unwrap(),
                AgentLinkBind::Bound
            );
            let reopened = SqlRegistry::open(location).unwrap();
            assert_eq!(reopened.agent_link("l1").unwrap(), Some(link));
            assert_eq!(step_records(&upgraded), step_records(&reopened));
        });
    }

    #[test]
    fn a_registry_from_before_trials_gains_the_suite_table() {
        use crate::directorates::registry::trials::{TrialStore, example_suite};

        on_each_database(|location| {
            let old = SqlRegistry::open(location).unwrap();
            old.check_in("worker", Default::default()).unwrap();
            alter(&old, "DROP TABLE ai6_trial_suites");

            let upgraded = SqlRegistry::open(location).unwrap();
            assert_eq!(upgraded.stations(Duration::from_secs(60)).unwrap().len(), 1);
            let suite = example_suite();
            upgraded.put_trial_suite("G", &suite).unwrap();
            let reopened = SqlRegistry::open(location).unwrap();
            assert_eq!(reopened.trial_suite("G", &suite.id).unwrap(), Some(suite));
        });
    }

    #[test]
    fn a_registry_from_before_oo_preferences_gains_the_table() {
        use crate::directorates::registry::oo_preferences::{OoPreferenceStore, OoPreferences};

        on_each_database(|location| {
            let old = SqlRegistry::open(location).unwrap();
            old.check_in("worker", Default::default()).unwrap();
            alter(&old, "DROP TABLE ai6_oo_preferences");

            let upgraded = SqlRegistry::open(location).unwrap();
            assert_eq!(upgraded.stations(Duration::from_secs(60)).unwrap().len(), 1);
            assert!(upgraded.oo_preferences("viewer").unwrap().is_none());
            let preferences = OoPreferences::from_json(serde_json::json!({})).unwrap();
            upgraded.put_oo_preferences("viewer", &preferences).unwrap();
            let reopened = SqlRegistry::open(location).unwrap();
            assert_eq!(
                reopened.oo_preferences("viewer").unwrap(),
                Some(preferences)
            );
            assert_eq!(step_records(&upgraded), step_records(&reopened));
        });
    }

    #[test]
    fn a_database_from_before_run_ledgers_gains_their_tables_and_keeps_its_rows() {
        on_each_database(|location| {
            let old = SqlRegistry::open(location).unwrap();
            old.set_source_cursor("G", "github", "2026-01-01").unwrap();
            let header = r#"{"format":"coqui-acp-history","version":1,"id":"5f0f6d6e-3f3c-4f1a-8a52-1c1e6f0b9a77","origin":{"harness":"ai6"}}"#;
            let prompt =
                r#"{"method":"session/prompt","params":{"prompt":[{"text":"q","type":"text"}]}}"#;
            let lines = [prompt.to_owned()];
            let write = crate::LedgerWrite::new("m", "G", header, &lines, 1.0);
            old.append_run_ledger(&write).unwrap();
            alter(&old, "DROP TABLE ai6_run_ledger_lines");
            alter(&old, "DROP TABLE ai6_run_ledgers");

            // A database without the tables opens, makes them, and keeps what it held.
            let again = SqlRegistry::open(location).unwrap();
            assert!(again.run_ledger("m").unwrap().is_none());
            assert_eq!(
                again.source_cursor("G", "github").unwrap().as_deref(),
                Some("2026-01-01")
            );
            again.append_run_ledger(&write).unwrap();
            assert_eq!(again.run_ledger("m").unwrap().unwrap().lines, [prompt]);
        });
    }

    /// Puts the four tables the Session-to-Run rename changed back as that release found them,
    /// each with one row holding its old column.
    fn back_before_the_run_rename(registry: &SqlRegistry) {
        for sql in [
            "INSERT INTO ai6_briefs (key, state, brief, revision) VALUES ('b', 'new', '{}', 1)",
            "ALTER TABLE ai6_briefs DROP COLUMN claims",
            "ALTER TABLE ai6_briefs ADD COLUMN attempts BIGINT NOT NULL DEFAULT 0",
            "UPDATE ai6_briefs SET attempts = 4",
            "INSERT INTO ai6_brief_leases (key, station, expires, number, meta, revision) \
             VALUES ('b', 's', 10, 3, '{}', 1)",
            "ALTER TABLE ai6_brief_leases DROP COLUMN number",
            "ALTER TABLE ai6_brief_leases ADD COLUMN attempt BIGINT NOT NULL DEFAULT 0",
            "UPDATE ai6_brief_leases SET attempt = 3",
            "INSERT INTO ai6_reports (id, scope, state, kind, run_id, source_key, priority, \
             created, updated, record, revision) \
             VALUES ('r', 'x', 'new', 'k', 'run-1', 's', '', 1, 1, '{}', 1)",
            "ALTER TABLE ai6_reports DROP COLUMN run_id",
            "ALTER TABLE ai6_reports ADD COLUMN session_id TEXT NOT NULL DEFAULT ''",
            "UPDATE ai6_reports SET session_id = 'run-1'",
            "DROP TABLE ai6_final_reports",
            "CREATE TABLE ai6_final_reports (session_id TEXT PRIMARY KEY, \
             mission_id TEXT NOT NULL, record TEXT NOT NULL, revision BIGINT NOT NULL)",
            "INSERT INTO ai6_final_reports VALUES ('run-1', 'm', '{}', 1)",
            "DELETE FROM ai6_schema_steps",
        ] {
            alter(registry, sql);
        }
    }

    fn one_int(registry: &SqlRegistry, sql: &str) -> i64 {
        registry
            .db
            .read(|tx| {
                tx.query_opt(sql, &[])?
                    .ok_or_else(|| io::Error::other("no row"))?
                    .int(0)
            })
            .unwrap()
    }

    fn one_text(registry: &SqlRegistry, sql: &str) -> String {
        registry
            .db
            .read(|tx| {
                tx.query_opt(sql, &[])?
                    .ok_or_else(|| io::Error::other("no row"))?
                    .text(0)
            })
            .unwrap()
    }

    fn answers(registry: &SqlRegistry, sql: &str) -> bool {
        registry.db.read(|tx| tx.query_opt(sql, &[])).is_ok()
    }

    #[test]
    fn a_database_with_the_session_columns_rolls_forward_filled_and_takes_a_claim() {
        on_each_database(|location| {
            let old = SqlRegistry::open(location).unwrap();
            back_before_the_run_rename(&old);

            let again = SqlRegistry::open(location).expect("no hand ALTER is needed");
            assert_eq!(step_names(&again), every_step());
            assert_eq!(
                one_int(&again, "SELECT claims FROM ai6_briefs WHERE key = 'b'"),
                4
            );
            assert_eq!(
                one_int(
                    &again,
                    "SELECT number FROM ai6_brief_leases WHERE key = 'b'"
                ),
                3
            );
            assert_eq!(
                one_text(&again, "SELECT run_id FROM ai6_reports WHERE id = 'r'"),
                "run-1"
            );
            assert_eq!(
                one_text(
                    &again,
                    "SELECT run_id FROM ai6_final_reports WHERE mission_id = 'm'"
                ),
                "run-1"
            );
            for legacy in [
                "SELECT attempts FROM ai6_briefs",
                "SELECT attempt FROM ai6_brief_leases",
                "SELECT session_id FROM ai6_reports",
                "SELECT session_id FROM ai6_final_reports",
            ] {
                assert!(!answers(&again, legacy), "{legacy} is gone");
            }
            // A legacy NOT NULL column with no default would refuse a new lease or report.
            alter(
                &again,
                "INSERT INTO ai6_brief_leases (key, station, expires, number, meta, revision) \
                 VALUES ('c', 's', 10, 1, '{}', 2)",
            );
            let third = SqlRegistry::open(location).unwrap();
            assert_eq!(step_names(&third), every_step(), "nothing more runs");
        });
    }

    #[test]
    fn a_database_altered_by_hand_keeps_its_data_and_still_loses_the_old_columns() {
        on_each_database(|location| {
            let old = SqlRegistry::open(location).unwrap();
            back_before_the_run_rename(&old);
            // The operator's ALTER: the new columns, filled, with the legacy ones left behind.
            alter(
                &old,
                "ALTER TABLE ai6_briefs ADD COLUMN claims BIGINT NOT NULL DEFAULT 0",
            );
            alter(&old, "UPDATE ai6_briefs SET claims = 9");
            alter(
                &old,
                "ALTER TABLE ai6_reports ADD COLUMN run_id TEXT NOT NULL DEFAULT 'by-hand'",
            );

            let again = SqlRegistry::open(location).unwrap();
            assert_eq!(
                one_int(&again, "SELECT claims FROM ai6_briefs WHERE key = 'b'"),
                9
            );
            assert_eq!(
                one_text(&again, "SELECT run_id FROM ai6_reports WHERE id = 'r'"),
                "by-hand"
            );
            assert!(!answers(&again, "SELECT attempts FROM ai6_briefs"));
            assert!(!answers(&again, "SELECT session_id FROM ai6_reports"));
        });
    }

    /// Gives the database the three tables the Session-to-Run and watch-to-charge release
    /// renamed, each with a row, beside the new ones, which are empty.
    fn back_before_the_table_renames(registry: &SqlRegistry) {
        for sql in [
            "CREATE TABLE ai6_sessions (session_id TEXT PRIMARY KEY, mission_id TEXT NOT NULL, \
             record TEXT NOT NULL, revision BIGINT NOT NULL)",
            "INSERT INTO ai6_sessions VALUES ('run-1', 'm', '{}', 1)",
            "CREATE TABLE ai6_session_contexts (session TEXT PRIMARY KEY, \
             conversation TEXT NOT NULL, operation TEXT NOT NULL, filed_micros BIGINT NOT NULL, \
             record TEXT NOT NULL, content TEXT NOT NULL, revision BIGINT NOT NULL)",
            "INSERT INTO ai6_session_contexts VALUES ('run-1', 'c', 'G', 5, '{}', 'text', 1)",
            "CREATE TABLE ai6_watches (scope TEXT PRIMARY KEY, record TEXT NOT NULL, \
             revision BIGINT NOT NULL)",
            "INSERT INTO ai6_watches VALUES ('operation:G', '{}', 1)",
            "DELETE FROM ai6_schema_steps",
        ] {
            alter(registry, sql);
        }
    }

    #[test]
    fn a_database_copied_with_old_run_payloads_is_readable() {
        on_each_database(|location| {
            let registry = SqlRegistry::open(location).unwrap();
            let old = r#"{"session_id":"run-9","mission_id":"m","provider_session_id":"p-1","station":"station-a","theater":null,"attempt":2,"predecessor":null,"status":"active","parked_until":null,"lease_expires":1900000000.0,"fence":1,"exposure":[]}"#;
            alter(
                &registry,
                &format!("INSERT INTO ai6_runs VALUES ('run-9', 'm', '{old}', 1)"),
            );
            let runs = registry.runs().unwrap();
            let run = runs.iter().find(|run| run.id == "run-9").unwrap();
            assert_eq!((run.number, run.provider_id.as_deref()), (2, Some("p-1")));
        });
    }

    #[test]
    fn rows_in_the_tables_a_release_renamed_move_to_the_new_ones_and_the_old_go() {
        on_each_database(|location| {
            let old = SqlRegistry::open(location).unwrap();
            back_before_the_table_renames(&old);
            let again = SqlRegistry::open(location).expect("no hand copy is needed");
            assert_eq!(step_names(&again), every_step());
            assert_eq!(
                one_text(
                    &again,
                    "SELECT mission_id FROM ai6_runs WHERE run_id = 'run-1'"
                ),
                "m"
            );
            assert_eq!(
                one_text(
                    &again,
                    "SELECT content FROM ai6_run_contexts WHERE run = 'run-1'"
                ),
                "text"
            );
            assert_eq!(
                one_text(&again, "SELECT scope FROM ai6_charges"),
                "operation:G"
            );
            for gone in ["ai6_sessions", "ai6_session_contexts", "ai6_watches"] {
                assert!(!answers(&again, &format!("SELECT 1 FROM {gone}")), "{gone}");
            }
            SqlRegistry::open(location).expect("and nothing more runs");
        });
    }

    #[test]
    fn rows_in_both_a_renamed_table_and_its_replacement_are_refused_naming_both() {
        on_each_database(|location| {
            let old = SqlRegistry::open(location).unwrap();
            back_before_the_table_renames(&old);
            alter(&old, "INSERT INTO ai6_runs VALUES ('run-2', 'm', '{}', 1)");
            let refused = SqlRegistry::open(location).unwrap_err().to_string();
            assert!(
                refused.contains("ai6_sessions") && refused.contains("ai6_runs"),
                "{refused}"
            );
            assert_eq!(
                one_int(&old, "SELECT count(*) FROM ai6_sessions"),
                1,
                "nothing was dropped"
            );
            assert_eq!(one_int(&old, "SELECT count(*) FROM ai6_runs"), 1);
        });
    }

    #[test]
    fn a_database_from_before_the_run_rename_records_each_step_once() {
        on_each_database(|location| {
            let old = SqlRegistry::open(location).unwrap();
            back_before_the_run_rename(&old);
            alter(&old, "DROP TABLE ai6_schema_steps");

            let first = SqlRegistry::open(location).unwrap();
            let recorded = step_records(&first);
            assert_eq!(step_names(&first), every_step());
            assert_eq!(
                one_int(&first, "SELECT claims FROM ai6_briefs WHERE key = 'b'"),
                4
            );

            let second = SqlRegistry::open(location).unwrap();
            assert_eq!(step_records(&second), recorded, "recorded once");
        });
    }

    #[test]
    fn a_step_that_cannot_run_stops_the_open_by_name_and_records_nothing() {
        on_each_database(|location| {
            let old = SqlRegistry::open(location).unwrap();
            back_before_the_run_rename(&old);
            // The column the first step fills `claims` from is gone, so the step cannot run.
            alter(&old, "ALTER TABLE ai6_briefs DROP COLUMN attempts");
            let refused = SqlRegistry::open(location).unwrap_err();
            assert!(refused.to_string().contains("briefs.claims"), "{refused}");
            assert!(step_records(&old).is_empty(), "nothing is recorded");
        });
    }

    /// A table's columns as the catalog has them: name, type, whether it is NOT NULL and its
    /// default's text, in the order the table has them.
    fn column_facts(
        registry: &SqlRegistry,
        table: &str,
    ) -> Vec<(String, String, bool, Option<String>)> {
        let sql = match registry.db.dialect() {
            #[cfg(feature = "sqlite")]
            db::Dialect::Sqlite => format!(
                "SELECT name, type, \"notnull\", dflt_value FROM pragma_table_xinfo('{table}') \
                 WHERE hidden <> 1"
            ),
            #[cfg(feature = "postgres")]
            db::Dialect::Postgres => format!(
                "SELECT column_name::text, data_type::text, \
                 (CASE WHEN is_nullable = 'NO' THEN 1 ELSE 0 END)::bigint, column_default::text \
                 FROM information_schema.columns \
                 WHERE table_schema = current_schema() AND table_name = '{table}' \
                 ORDER BY ordinal_position"
            ),
        };
        registry
            .db
            .read(|tx| {
                tx.query(&sql, &[])?
                    .into_iter()
                    .map(|row| {
                        Ok((
                            row.text(0)?,
                            row.text(1)?,
                            row.int(2)? != 0,
                            row.opt_text(3)?,
                        ))
                    })
                    .collect::<io::Result<Vec<_>>>()
            })
            .unwrap()
    }

    /// Each column and table a schema step used to add to a database that lacked it, as a
    /// database this build makes holds it: what a database that ran the step has, and what
    /// `\d TABLE` shows of it on PostgreSQL.
    #[test]
    fn a_fresh_database_holds_what_the_folded_steps_added() {
        // (table, column, SQLite type, PostgreSQL type, NOT NULL, has a default)
        const COLUMNS: &[(&str, &str, &str, &str, bool, bool)] = &[
            ("ai6_mission_ids", "handle", "TEXT", "text", true, false),
            ("ai6_reports", "words", "TEXT", "text", true, true),
            (
                "ai6_briefs",
                "cancel_requested_at",
                "REAL",
                "double precision",
                false,
                false,
            ),
            (
                "ai6_source_cursors",
                "updated",
                "REAL",
                "double precision",
                true,
                false,
            ),
            ("ai6_oo_preferences", "person", "TEXT", "text", true, false),
            ("ai6_oo_preferences", "record", "TEXT", "text", true, false),
            (
                "ai6_oo_preferences",
                "revision",
                "INTEGER",
                "bigint",
                true,
                false,
            ),
            ("ai6_agent_links", "link_id", "TEXT", "text", true, false),
            ("ai6_agent_links", "person", "TEXT", "text", true, false),
            ("ai6_agent_links", "peer", "TEXT", "text", true, false),
            ("ai6_agent_links", "record", "TEXT", "text", true, false),
            (
                "ai6_agent_links",
                "revision",
                "INTEGER",
                "bigint",
                true,
                false,
            ),
            (
                "ai6_agent_link_codes",
                "digest",
                "TEXT",
                "text",
                true,
                false,
            ),
            (
                "ai6_agent_link_codes",
                "person",
                "TEXT",
                "text",
                true,
                false,
            ),
            (
                "ai6_agent_link_codes",
                "expires",
                "REAL",
                "double precision",
                true,
                false,
            ),
            (
                "ai6_agent_link_codes",
                "revision",
                "INTEGER",
                "bigint",
                true,
                false,
            ),
            ("ai6_trial_suites", "operation", "TEXT", "text", true, false),
            ("ai6_trial_suites", "id", "TEXT", "text", true, false),
            ("ai6_trial_suites", "record", "TEXT", "text", true, false),
        ];
        // Tables a step made whole: how many columns each has.
        const WHOLE: &[(&str, usize)] = &[
            ("ai6_oo_preferences", 3),
            ("ai6_agent_links", 5),
            ("ai6_agent_link_codes", 4),
            ("ai6_trial_suites", 3),
        ];
        on_each_database(|location| {
            let registry = SqlRegistry::open(location).unwrap();
            let postgres = location.starts_with("postgres");
            for &(table, column, sqlite, pg, not_null, has_default) in COLUMNS {
                let facts = column_facts(&registry, table);
                let found = facts.iter().find(|fact| fact.0 == column);
                let found = found.unwrap_or_else(|| panic!("{table} lacks {column}: {facts:?}"));
                let wanted = if postgres { pg } else { sqlite };
                assert!(
                    found.1.eq_ignore_ascii_case(wanted),
                    "{table}.{column} is {}, not {wanted}",
                    found.1
                );
                assert_eq!(found.2, not_null, "{table}.{column} NOT NULL");
                assert_eq!(found.3.is_some(), has_default, "{table}.{column} default");
            }
            for &(table, count) in WHOLE {
                assert_eq!(column_facts(&registry, table).len(), count, "{table}");
            }
            let words = column_facts(&registry, "ai6_reports");
            let words = words.iter().find(|fact| fact.0 == "words").unwrap();
            assert!(
                words
                    .3
                    .as_deref()
                    .is_some_and(|text| text.starts_with("''")),
                "{words:?}"
            );
            if postgres {
                let reports = column_facts(&registry, "ai6_reports");
                let search = reports.iter().find(|fact| fact.0 == "search").unwrap();
                assert_eq!(search.1, "tsvector");
            }
            let objects = registry.db.read(db::schema_objects).unwrap();
            for index in [
                "ai6_agent_links_person",
                "ai6_agent_links_peer",
                "ai6_reports_scope",
            ] {
                assert!(objects.contains(index), "{index}: {objects:?}");
            }
            if postgres {
                assert!(objects.contains("ai6_reports_search"), "{objects:?}");
            }
        });
    }

    /// A table that lacks a column its schema file makes it with, as one that never ran a step
    /// for it would, is refused by name; no step is left to add it.
    #[test]
    fn a_table_without_a_folded_column_is_refused_by_name_and_left_as_it_is() {
        on_each_database(|location| {
            let old = SqlRegistry::open(location).unwrap();
            alter(
                &old,
                "ALTER TABLE ai6_briefs DROP COLUMN cancel_requested_at",
            );
            alter(&old, "ALTER TABLE ai6_source_cursors DROP COLUMN updated");
            // A database from before the columns holds no record of the steps that used to add them.
            alter(
                &old,
                "DELETE FROM ai6_schema_steps \
                 WHERE name IN ('briefs.cancel_requested_at', 'source_cursors.updated')",
            );
            let refused = SqlRegistry::open(location).unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::InvalidData, "{refused}");
            let said = refused.to_string();
            for lacking in [
                "table ai6_briefs lacks column cancel_requested_at",
                "table ai6_source_cursors lacks column updated",
            ] {
                assert!(said.contains(lacking), "{said}");
            }
            assert!(said.contains("no schema step left to run"), "{said}");
            assert!(
                column_facts(&old, "ai6_briefs")
                    .iter()
                    .all(|fact| fact.0 != "cancel_requested_at"),
                "nothing was added"
            );
        });
    }

    #[test]
    fn a_column_dropped_by_hand_is_refused_by_name_and_an_extra_one_is_not() {
        on_each_database(|location| {
            let station = SqlRegistry::open(location).unwrap();
            alter(
                &station,
                "ALTER TABLE ai6_stations ADD COLUMN added_later TEXT",
            );
            let again = SqlRegistry::open(location).expect("an extra column opens");
            again.check_in("station-a", Default::default()).unwrap();

            alter(&station, "ALTER TABLE ai6_mission_ids DROP COLUMN handle");
            let refused = SqlRegistry::open(location).unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::InvalidData, "{refused}");
            assert!(
                refused
                    .to_string()
                    .contains("table ai6_mission_ids lacks column handle"),
                "{refused}"
            );
        });
    }

    #[test]
    fn a_step_runs_once_however_often_the_database_is_opened() {
        // Counts its runs on the roster's clock row.
        const COUNTED: steps::Step = steps::Step {
            name: "test.counted",
            table: "ai6_stations",
            column: "counted",
            retires: false,
            into: "",
            #[cfg(feature = "sqlite")]
            sqlite: "ALTER TABLE ai6_stations ADD COLUMN counted TEXT; \
                     UPDATE ai6_clock SET revision = revision + 1 WHERE name = 'config'",
            #[cfg(feature = "postgres")]
            postgres: "ALTER TABLE ai6_stations ADD COLUMN counted TEXT; \
                       UPDATE ai6_clock SET revision = revision + 1 WHERE name = 'config'",
        };
        on_each_database(|location| {
            let open = || {
                Database::open_with_steps(
                    Location::parse(location).unwrap(),
                    &SqlOptions::default(),
                    &[COUNTED],
                )
                .unwrap()
            };
            let runs = |db: &Database| {
                db.read(|tx| {
                    tx.query_opt("SELECT revision FROM ai6_clock WHERE name = 'config'", &[])?
                        .ok_or_else(|| io::Error::other("no clock row"))?
                        .int(0)
                })
                .unwrap()
            };
            let first = open();
            assert_eq!(runs(&first), 1);
            // Without its column, an unrecorded step would run again.
            first
                .write(Clock::Registry, |tx, _| {
                    tx.execute("ALTER TABLE ai6_stations DROP COLUMN counted", &[])
                })
                .unwrap();
            let second = open();
            assert_eq!(runs(&second), 1, "the step ran once");
        });
    }

    /// The server role a deployment runs under when someone else owns the schema: it may read
    /// and write every table and create nothing. Dropped with the value.
    #[cfg(feature = "postgres")]
    struct UnprivilegedRole<'a> {
        store: &'a suite::PostgresStore,
        name: String,
    }

    #[cfg(feature = "postgres")]
    impl<'a> UnprivilegedRole<'a> {
        /// `None` when the server's user may not make roles.
        fn new(store: &'a suite::PostgresStore) -> Option<Self> {
            let name = format!("ai6_role_{}", uuid::Uuid::new_v4().simple());
            match store.admin(&format!("CREATE ROLE {name} LOGIN PASSWORD 'unprivileged'")) {
                Ok(()) => Some(Self { store, name }),
                Err(error) => {
                    eprintln!("skipped: the server's user cannot create a role: {error}");
                    None
                }
            }
        }

        fn grant(&self) {
            let (schema, name) = (self.store.schema(), &self.name);
            self.store
                .admin(&format!(
                    "GRANT USAGE ON SCHEMA {schema} TO {name}; \
                     GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA {schema} TO {name}"
                ))
                .unwrap();
        }

        fn location(&self) -> String {
            self.store.location_as(&self.name, "unprivileged")
        }
    }

    #[cfg(feature = "postgres")]
    impl Drop for UnprivilegedRole<'_> {
        fn drop(&mut self) {
            let name = &self.name;
            let _ = self
                .store
                .admin(&format!("DROP OWNED BY {name} CASCADE; DROP ROLE {name}"));
        }
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn a_role_that_cannot_create_starts_on_a_whole_database_and_is_told_what_is_missing() {
        let Some(store) = suite::PostgresStore::new() else {
            eprintln!("skipped a PostgreSQL test: {}", suite::POSTGRES_URL_ENV);
            return;
        };
        let owner = SqlRegistry::open(&store.location()).unwrap();
        let Some(role) = UnprivilegedRole::new(&store) else {
            return;
        };
        role.grant();

        let station = SqlRegistry::open(&role.location())
            .expect("nothing is missing, so no DDL right is needed");
        station.check_in("station-a", Default::default()).unwrap();
        crate::directorates::m::config::SqlProvider::open(&role.location())
            .expect("the roster on the same database too");

        lose_a_table_and_an_index(&owner);
        let refused = SqlRegistry::open(&role.location()).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied, "{refused}");
        let said = refused.to_string();
        assert!(said.contains(&role.name), "names the role: {said}");
        assert!(
            said.contains("ai6_issue_proposals"),
            "names the table: {said}"
        );
        assert!(
            said.contains("ai6_timeline_order"),
            "names the index: {said}"
        );
        assert!(said.contains(store.schema()), "names the schema: {said}");

        // The owner makes them; the role then only needs its grants on what is new.
        let again = SqlRegistry::open(&store.location()).unwrap();
        assert!(table_answers(&again, "ai6_issue_proposals"));
        role.grant();
        SqlRegistry::open(&role.location()).unwrap();

        // A step alters a table, which only its owner may: the role is told which step.
        back_before_the_run_rename(&owner);
        role.grant();
        let refused = SqlRegistry::open(&role.location()).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied, "{refused}");
        let said = refused.to_string();
        assert!(said.contains("briefs.claims"), "names the step: {said}");
        assert!(said.contains(&role.name), "names the role: {said}");
        SqlRegistry::open(&store.location()).unwrap();
        SqlRegistry::open(&role.location()).unwrap();
    }

    #[test]
    fn every_step_names_a_column_both_schemas_make_or_a_retired_one_they_do_not() {
        let names: std::collections::BTreeSet<_> = steps::STEPS.iter().map(|s| s.name).collect();
        assert_eq!(names.len(), steps::STEPS.len(), "each name once");
        for schema in [
            include_str!("sql/schema/postgres.sql"),
            include_str!("sql/schema/sqlite.sql"),
        ] {
            let statements = db::statements(schema).unwrap();
            for step in steps::STEPS {
                let made = statements
                    .iter()
                    .find(|s| s.creates.as_deref() == Some(step.table))
                    .and_then(|s| s.columns.as_ref());
                let made = made.is_some_and(|columns| columns.iter().any(|c| c == step.column));
                assert_eq!(
                    made, !step.retires,
                    "{}: a column its table is made with, or a retired one it is not",
                    step.name
                );
            }
        }
    }

    #[test]
    fn the_two_schemas_name_the_same_tables_and_indexes() {
        let names = |schema: &str| -> std::collections::BTreeSet<String> {
            db::statements(schema)
                .unwrap()
                .iter()
                .filter_map(|statement| statement.creates.clone())
                .collect()
        };
        let postgres = names(include_str!("sql/schema/postgres.sql"));
        assert_eq!(postgres, names(include_str!("sql/schema/sqlite.sql")));
        assert!(postgres.contains("ai6_schema"), "{postgres:?}");
        assert!(postgres.contains("ai6_timeline_order"), "{postgres:?}");
        for schema in [
            include_str!("sql/schema/postgres.sql"),
            include_str!("sql/schema/sqlite.sql"),
        ] {
            let statements = db::statements(schema).unwrap();
            let seeds = statements.iter().filter(|s| s.creates.is_none()).count();
            assert_eq!(seeds, 1, "one statement fills the clock");
            assert_eq!(statements[0].creates.as_deref(), Some("ai6_schema"));
            let columns = |table: &str| {
                statements
                    .iter()
                    .find(|s| s.creates.as_deref() == Some(table))
                    .and_then(|s| s.columns.clone())
                    .unwrap()
            };
            assert_eq!(
                columns("ai6_mission_proposals"),
                [
                    "operation",
                    "id",
                    "state",
                    "proposal",
                    "created_at",
                    "revision"
                ],
                "table constraints are not columns"
            );
            assert!(
                statements
                    .iter()
                    .filter(|s| s.creates.as_deref() == Some("ai6_timeline_order"))
                    .all(|s| s.columns.is_none()),
                "an index has no columns of its own"
            );
        }
        assert_eq!(
            db::statements(include_str!("sql/schema/sqlite.sql"))
                .unwrap()
                .iter()
                .find(|s| s.creates.as_deref() == Some("ai6_reports_search"))
                .and_then(|s| s.columns.clone())
                .unwrap(),
            ["id", "words"]
        );
    }

    use db::Value;
}
