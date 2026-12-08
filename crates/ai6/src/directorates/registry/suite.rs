//! The Registry test suite's backends: each case is written once against [`Store`] and
//! [`backend_tests!`] runs it on the file Registry, on SQLite (feature `sqlite`) and on
//! PostgreSQL (feature `postgres`, when `AI6_TEST_POSTGRES_URL` names a server).
//!
//! A PostgreSQL case runs in a schema of its own, dropped afterwards. Without the variable
//! the cases pass without running, and `postgres_cases_skipped` in each test module prints
//! how many were skipped and why (`cargo test -- --nocapture` shows it).

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use super::backend::RegistryBackend;
use super::limits::RegistryLimits;
use super::runs::{NewRun, RunError, RunRecord, RunUpdate};
use super::store::{Brief, FileRegistry, Lease};

/// Names the PostgreSQL server the suite runs against: a `postgres://` URL whose user may
/// create schemas in its database.
pub(crate) const POSTGRES_URL_ENV: &str = "AI6_TEST_POSTGRES_URL";

/// A Registry with the clock-explicit Run hooks the Run cases drive.
pub(crate) trait TestRegistry: RegistryBackend {
    fn open_run_at(&self, new: NewRun, ttl: Duration, now: f64) -> Result<RunRecord, RunError>;

    fn take_run_at(
        &self,
        id: &str,
        station: &str,
        ttl: Duration,
        now: f64,
    ) -> Result<RunRecord, RunError>;

    fn write_fenced(
        &self,
        id: &str,
        station: &str,
        fence: u64,
        now: f64,
        renew: Option<Duration>,
        update: RunUpdate,
    ) -> Result<RunRecord, RunError>;

    fn lose_run_at(&self, id: &str, reason: &str, now: f64) -> Result<RunRecord, RunError>;

    /// Puts `record` into the queue under `key` the way an integration with write access
    /// does: a file in `new/`, or a row, without going through the Registry's API.
    fn drop_brief(&self, key: &str, record: &str);

    /// Files `brief` and `outcome` as stored texts in `state` (`done` or `failed`), as an older
    /// Station left them.
    fn drop_filed(&self, key: &str, state: &str, brief: &str, outcome: &str);

    /// The stored text of the outcome filed under `key`.
    fn stored_outcome(&self, key: &str) -> Option<String>;

    /// The stored text of the brief under `key`, in whatever state it is.
    fn stored_brief(&self, key: &str) -> Option<String>;

    /// The stored text of the lease metadata of `key`.
    fn stored_lease_meta(&self, key: &str) -> Option<String>;

    /// Inserts a historical Station row without going through check-in.
    fn drop_station_row(&self, station: &str, record: &str);

    /// Whether records are stored as indented JSON (the file Registry) or compact (SQL).
    fn stores_indented_json(&self) -> bool;

    /// Writes a raw stored `Report` JSON record directly to the backend, bypassing `ReportStore`.
    fn drop_report(&self, report: &super::reports::Report, raw_json: &str);

    /// Reads the raw stored `Report` JSON record for `id` in `scope`, if present.
    fn raw_report(&self, id: &str, scope: &super::reports::ReportScope) -> Option<String>;
}

macro_rules! clocked_runs {
    ($registry:ty) => {
        impl TestRegistry for $registry {
            fn open_run_at(
                &self,
                new: NewRun,
                ttl: Duration,
                now: f64,
            ) -> Result<RunRecord, RunError> {
                <$registry>::open_run_at(self, new, ttl, now)
            }

            fn take_run_at(
                &self,
                id: &str,
                station: &str,
                ttl: Duration,
                now: f64,
            ) -> Result<RunRecord, RunError> {
                <$registry>::take_run_at(self, id, station, ttl, now)
            }

            fn write_fenced(
                &self,
                id: &str,
                station: &str,
                fence: u64,
                now: f64,
                renew: Option<Duration>,
                update: RunUpdate,
            ) -> Result<RunRecord, RunError> {
                <$registry>::write_fenced(self, id, station, fence, now, renew, update)
            }

            fn lose_run_at(&self, id: &str, reason: &str, now: f64) -> Result<RunRecord, RunError> {
                <$registry>::lose_run_at(self, id, reason, now)
            }

            fn drop_brief(&self, key: &str, record: &str) {
                <$registry>::drop_brief(self, key, record)
            }

            fn drop_filed(&self, key: &str, state: &str, brief: &str, outcome: &str) {
                <$registry>::drop_filed(self, key, state, brief, outcome)
            }

            fn stored_outcome(&self, key: &str) -> Option<String> {
                <$registry>::stored_outcome(self, key)
            }

            fn stored_brief(&self, key: &str) -> Option<String> {
                <$registry>::stored_brief(self, key)
            }

            fn stored_lease_meta(&self, key: &str) -> Option<String> {
                <$registry>::stored_lease_meta(self, key)
            }

            fn drop_station_row(&self, station: &str, record: &str) {
                <$registry>::drop_station_row(self, station, record)
            }

            fn stores_indented_json(&self) -> bool {
                std::any::type_name::<$registry>().ends_with("FileRegistry")
            }

            fn drop_report(&self, report: &super::reports::Report, raw_json: &str) {
                <$registry>::drop_report(self, report, raw_json)
            }

            fn raw_report(&self, id: &str, scope: &super::reports::ReportScope) -> Option<String> {
                <$registry>::raw_report(self, id, scope)
            }
        }
    };
}

clocked_runs!(FileRegistry);
#[cfg(any(feature = "sqlite", feature = "postgres"))]
clocked_runs!(super::sql::SqlRegistry);

/// One test's Registry.
pub(crate) trait Store {
    /// A new handle on the Registry, as another Station would open it.
    fn handle(&self) -> Arc<dyn TestRegistry>;

    /// As [`handle`](Self::handle), applying `limits`.
    fn handle_with(&self, limits: RegistryLimits) -> Arc<dyn TestRegistry>;
}

/// A file Registry in a temporary directory.
pub(crate) struct FileStore(tempfile::TempDir);

impl FileStore {
    pub(crate) fn new() -> Self {
        Self(tempfile::tempdir().expect("a temporary directory"))
    }
}

impl Store for FileStore {
    fn handle(&self) -> Arc<dyn TestRegistry> {
        Arc::new(FileRegistry::open(self.0.path()))
    }

    fn handle_with(&self, limits: RegistryLimits) -> Arc<dyn TestRegistry> {
        Arc::new(FileRegistry::builder(self.0.path()).limits(limits).build())
    }
}

/// A SQLite Registry in a temporary directory.
#[cfg(feature = "sqlite")]
pub(crate) struct SqliteStore(tempfile::TempDir);

#[cfg(feature = "sqlite")]
impl SqliteStore {
    pub(crate) fn new() -> Self {
        Self(tempfile::tempdir().expect("a temporary directory"))
    }

    pub(crate) fn location(&self) -> String {
        format!("sqlite:{}", self.0.path().join("registry.db").display())
    }
}

#[cfg(feature = "sqlite")]
impl Store for SqliteStore {
    fn handle(&self) -> Arc<dyn TestRegistry> {
        Arc::new(super::sql::SqlRegistry::open(&self.location()).expect("a SQLite Registry"))
    }

    fn handle_with(&self, limits: RegistryLimits) -> Arc<dyn TestRegistry> {
        let options = super::sql::SqlOptions::default()
            .into_builder()
            .limits(limits)
            .build();
        Arc::new(
            options
                .open_sql_registry(&self.location())
                .expect("a SQLite Registry"),
        )
    }
}

/// A PostgreSQL Registry in a schema of its own on the server `AI6_TEST_POSTGRES_URL`
/// names; the schema is dropped with the store.
#[cfg(feature = "postgres")]
pub(crate) struct PostgresStore {
    server: String,
    schema: String,
}

#[cfg(feature = "postgres")]
impl PostgresStore {
    /// A new schema, or `None` when no server is named.
    pub(crate) fn new() -> Option<Self> {
        let server = postgres_server()?;
        let schema = format!("ai6_test_{}", uuid::Uuid::new_v4().simple());
        super::sql::postgres_admin(&server, &format!("CREATE SCHEMA {schema}"))
            .unwrap_or_else(|error| panic!("{POSTGRES_URL_ENV} cannot be reached: {error}"));
        Some(Self { server, schema })
    }

    /// The location of the Registry: the server, with this store's schema first on the
    /// search path.
    pub(crate) fn location(&self) -> String {
        self.location_with(&[])
    }

    /// Runs `sql` as the server's own user.
    pub(crate) fn admin(&self, sql: &str) -> std::io::Result<()> {
        super::sql::postgres_admin(&self.server, sql)
    }

    /// This store's schema.
    pub(crate) fn schema(&self) -> &str {
        &self.schema
    }

    /// [`location`](Self::location), signing in as `role` with `password`.
    pub(crate) fn location_as(&self, role: &str, password: &str) -> String {
        let location = self.location();
        let (scheme, rest) = location.split_once("://").expect("a URL");
        let rest = rest.split_once('@').map_or(rest, |(_, host)| host);
        format!("{scheme}://{role}:{password}@{rest}")
    }

    /// [`location`](Self::location) with more server settings for each run.
    pub(crate) fn location_with(&self, settings: &[(&str, &str)]) -> String {
        let separator = if self.server.contains('?') { '&' } else { '?' };
        let mut options = format!("-c%20search_path%3D{}", self.schema);
        for (name, value) in settings {
            options.push_str(&format!(
                "%20-c%20{name}%3D{}",
                value.replace(' ', "%5C%20")
            ));
        }
        format!("{}{separator}options={options}", self.server)
    }
}

#[cfg(feature = "postgres")]
impl Store for PostgresStore {
    fn handle(&self) -> Arc<dyn TestRegistry> {
        Arc::new(super::sql::SqlRegistry::open(&self.location()).expect("a PostgreSQL Registry"))
    }

    fn handle_with(&self, limits: RegistryLimits) -> Arc<dyn TestRegistry> {
        let options = super::sql::SqlOptions::default()
            .into_builder()
            .limits(limits)
            .build();
        Arc::new(
            options
                .open_sql_registry(&self.location())
                .expect("a PostgreSQL Registry"),
        )
    }
}

#[cfg(feature = "postgres")]
impl Drop for PostgresStore {
    fn drop(&mut self) {
        let _ = super::sql::postgres_admin(
            &self.server,
            &format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema),
        );
    }
}

/// The server `AI6_TEST_POSTGRES_URL` names, if any.
#[cfg(feature = "postgres")]
pub(crate) fn postgres_server() -> Option<String> {
    std::env::var(POSTGRES_URL_ENV)
        .ok()
        .filter(|url| !url.trim().is_empty())
}

/// Prints how many PostgreSQL cases of `module` did not run, when none could.
#[cfg(feature = "postgres")]
pub(crate) fn report_skips(module: &str, cases: usize) {
    if postgres_server().is_none() {
        eprintln!(
            "skipped {cases} PostgreSQL Registry cases in {module}: {POSTGRES_URL_ENV} is not set"
        );
    }
}

/// A brief with this ID from the `manual` source: its key is `manual--ID`.
pub(crate) fn brief(id: &str) -> Brief {
    serde_json::from_value(serde_json::json!({"title": "Inspect", "id": id})).expect("a brief")
}

/// Lets the lease on `key` lapse: its holder renews it for a nanosecond, then the backend's
/// own clock passes that. SQL backends judge expiry by the database's clock, which SQLite
/// keeps in milliseconds, so the test process's clock is not the one to wait on.
pub(crate) fn lapse(registry: &dyn TestRegistry, key: &str, station: &str) -> Lease {
    assert!(
        registry
            .renew(key, station, Duration::from_nanos(1))
            .unwrap()
    );
    until(|| {
        registry
            .expired()
            .unwrap()
            .into_iter()
            .find(|lease| lease.key() == key)
    })
}

/// Waits for `ready` to return a value; generous, since CI clocks and disks are slow.
pub(crate) fn until<T>(mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting");
        thread::sleep(Duration::from_millis(2));
    }
}

/// Runs each case, a function taking `&dyn Store`, once per Registry backend.
macro_rules! backend_tests {
    ($($case:ident),+ $(,)?) => {
        mod on_file {
            $(
                #[test]
                fn $case() {
                    super::$case(&$crate::directorates::registry::suite::FileStore::new());
                }
            )+
        }

        #[cfg(feature = "sqlite")]
        mod on_sqlite {
            $(
                #[test]
                fn $case() {
                    super::$case(&$crate::directorates::registry::suite::SqliteStore::new());
                }
            )+
        }

        #[cfg(feature = "postgres")]
        mod on_postgres {
            $(
                #[test]
                fn $case() {
                    if let Some(store) = $crate::directorates::registry::suite::PostgresStore::new() {
                        super::$case(&store);
                    }
                }
            )+

            #[test]
            fn postgres_cases_skipped() {
                $crate::directorates::registry::suite::report_skips(
                    module_path!(),
                    [$(stringify!($case)),+].len(),
                );
            }
        }
    };
}

pub(crate) use backend_tests;
