//! Two Stations sharing one PostgreSQL database: they elect one Headquarters, read one
//! roster, and the survivor takes over when the Headquarters goes dark. Two Stations sharing
//! one SQLite or PostgreSQL roster take up an edit without a restart and refuse a bad one.
//!
//! The PostgreSQL cases run when `AI6_TEST_POSTGRES_URL` names a `postgres://` server whose
//! user may create schemas; otherwise they say why they skipped and pass.

use std::fs::File;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use ai6::directorates::m::config::{ConfigProvider, ConfigRecord, ConfigScope, SqlProvider};
use ai6::directorates::registry::sql::SqlRegistry;
use ai6::{AuditStore, HeadquartersLease, Limited, RosterErrorKind, StationStore};
/// A record from a JSON literal.
macro_rules! json {
    ($($json:tt)+) => {
        ai6::StoredRecord::from_serde(&serde_json::json!($($json)+)).unwrap()
    };
}

const POSTGRES_URL_ENV: &str = "AI6_TEST_POSTGRES_URL";
/// Short, so the takeover comes quickly, and still several scheduler ticks long.
const HEADQUARTERS_LEASE_SECS: &str = "3";
/// Generous: two Stations start and settle on a slow CI runner.
const PATIENCE: Duration = Duration::from_secs(120);

/// A schema of its own on the test server, dropped afterwards.
struct Schema {
    server: String,
    name: String,
}

/// Runs `sql` on the test server, which takes a connection without TLS.
fn admin(server: &str, sql: &str) -> Result<(), tokio_postgres::Error> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    runtime.block_on(async {
        let (client, connection) = tokio_postgres::connect(server, tokio_postgres::NoTls).await?;
        let driver = tokio::spawn(connection);
        let result = client.batch_execute(sql).await;
        drop(client);
        let _ = driver.await;
        result
    })
}

impl Schema {
    fn new(server: &str) -> Self {
        let name = format!("ai6_ha_{}", uuid::Uuid::new_v4().simple());
        admin(server, &format!("CREATE SCHEMA {name}"))
            .unwrap_or_else(|error| panic!("{POSTGRES_URL_ENV}: {error}"));
        Self {
            server: server.to_owned(),
            name,
        }
    }

    fn location(&self) -> String {
        let separator = if self.server.contains('?') { '&' } else { '?' };
        format!(
            "{}{separator}options=-c%20search_path%3D{}",
            self.server, self.name
        )
    }
}

impl Drop for Schema {
    fn drop(&mut self) {
        let _ = admin(
            &self.server,
            &format!("DROP SCHEMA IF EXISTS {} CASCADE", self.name),
        );
    }
}

/// A running `ai6 serve`, stopped when dropped.
struct Station {
    name: &'static str,
    process: Child,
}

impl Station {
    /// Starts `name` with its own `ai6.cfg`: its state in its own directory, the shared
    /// `location` as configuration provider and Registry, and the provider polled every
    /// `poll` seconds when given.
    fn start(name: &'static str, location: &str, root: &Path, poll: Option<&str>) -> Self {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let poll = poll.map_or(String::new(), |seconds| {
            format!(
                "poll = {seconds}
"
            )
        });
        let bootstrap = dir.join("ai6.cfg");
        std::fs::write(
            &bootstrap,
            format!(
                "[station]
id = '{name}'
state_dir = '.'
                 [provider]
location = '{location}'
{poll}                 [registry]
headquarters_lease = {HEADQUARTERS_LEASE_SECS}
"
            ),
        )
        .unwrap();
        // Both Stations only stand for Headquarters: a Station record every Station reads.
        SqlProvider::open(location)
            .unwrap()
            .put(
                ConfigRecord::Station,
                &ConfigScope::Global,
                ConfigRecord::SINGLETON_KEY,
                &json!({"roles": ["control"]}),
            )
            .unwrap();
        let log = File::create(root.join(format!("{name}.log"))).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_ai6"));
        command
            .args(["serve", "--listen", "127.0.0.1:0"])
            .arg("--config")
            .arg(&bootstrap)
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log);
        command.env_remove("AI6_CONFIG");
        Self {
            name,
            process: command.spawn().expect("ai6 serve starts"),
        }
    }

    /// Stops the Station as a crash would: no shutdown, no last write.
    fn kill(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Drop for Station {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Waits for `ready`, failing with the Stations' logs after [`PATIENCE`].
fn until<T>(root: &Path, what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(value) = ready() {
            return value;
        }
        if Instant::now() > deadline {
            let logs = ["station-a", "station-b"]
                .map(|name| {
                    let log = std::fs::read_to_string(root.join(format!("{name}.log")));
                    format!("--- {name}\n{}", log.unwrap_or_default())
                })
                .join("\n");
            panic!("timed out waiting for {what}\n{logs}");
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn live_headquarters(registry: &SqlRegistry) -> Option<HeadquartersLease> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    registry
        .headquarters()
        .unwrap()
        .filter(|lease| lease.expires() >= now)
}

#[test]
fn two_stations_on_one_database_elect_one_headquarters_share_the_roster_and_fail_over() {
    let Some(server) = std::env::var(POSTGRES_URL_ENV)
        .ok()
        .filter(|url| !url.trim().is_empty())
    else {
        eprintln!("skipped the two-Station PostgreSQL test: {POSTGRES_URL_ENV} is not set");
        return;
    };
    let schema = Schema::new(&server);
    let location = schema.location();
    let root = tempfile::tempdir().unwrap();

    // The roster lives only in the database.
    let roster = SqlProvider::open(&location).unwrap();
    roster
        .put(
            ConfigRecord::Operation,
            &ConfigScope::Global,
            "G",
            &json!({"description": "Shared through PostgreSQL", "roster": ["007"]}),
        )
        .unwrap();
    roster
        .put(
            ConfigRecord::Role,
            &ConfigScope::Global,
            "case-officer",
            &json!({"purpose": "Runs a Mission end to end.", "policy": "Report to M."}),
        )
        .unwrap();
    roster
        .put(
            ConfigRecord::Agent,
            &ConfigScope::Global,
            "007",
            &json!({"handler": "mock-agent", "roles": ["case-officer"]}),
        )
        .unwrap();

    let mut stations = [
        Station::start("station-a", &location, root.path(), None),
        Station::start("station-b", &location, root.path(), None),
    ];
    let registry = SqlRegistry::open(&location).unwrap();

    // Both Stations check in with the roster they read from the database.
    until(
        root.path(),
        "both Stations to check in with the shared roster",
        || {
            let records = registry
                .stations(registry.limits().stations.gone_dark_after.0)
                .unwrap();
            let shared = |name: &str| {
                records.iter().any(|record| {
                    record.station() == name
                        && record
                            .check_in()
                            .agent_roles
                            .as_ref()
                            .and_then(|roles| roles.first())
                            .is_some_and(|role| role.id == "case-officer")
                        && record.check_in().operation_policy("G").is_some()
                })
            };
            (shared("station-a") && shared("station-b")).then_some(())
        },
    );

    // One of them holds the Headquarters lease, and keeps it while it renews.
    let elected = until(root.path(), "a Headquarters", || {
        live_headquarters(&registry)
    });
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        let current = until(root.path(), "the live Headquarters lease", || {
            live_headquarters(&registry)
        });
        assert_eq!(
            (current.station(), current.term()),
            (elected.station(), elected.term()),
            "one Headquarters while it renews"
        );
        thread::sleep(Duration::from_millis(250));
    }

    // The Headquarters goes dark; the other Station takes over in the next term.
    let (dark, survivor) = if elected.station() == "station-a" {
        (0, 1)
    } else {
        (1, 0)
    };
    stations[dark].kill();
    let taken = until(root.path(), "the survivor to take over", || {
        live_headquarters(&registry).filter(|lease| lease.station() == stations[survivor].name)
    });
    assert!(taken.term() > elected.term());
}

/// The priority Agent 007 has in what a Station published at check-in.
fn published_priority(check_in: &ai6::wire::CheckIn) -> Option<i64> {
    check_in
        .operation_policy("G")?
        .agents
        .iter()
        .find(|agent| agent.id == "007")
        .map(|agent| agent.priority)
}

/// Whether both Stations' latest check-ins pass `check`.
fn both(registry: &SqlRegistry, check: impl Fn(&ai6::wire::CheckIn) -> bool) -> bool {
    let records = registry
        .stations(registry.limits().stations.gone_dark_after.0)
        .unwrap();
    ["station-a", "station-b"].iter().all(|name| {
        records
            .iter()
            .any(|record| record.station() == *name && check(record.check_in()))
    })
}

/// An Agent edited in the shared roster reaches both running Stations; an unacceptable
/// revision written past the source's checks is refused and audited by both, which keep
/// running the last good roster.
fn an_agent_edit_reaches_both_stations(location: &str, write_past_the_checks: &dyn Fn()) {
    let root = tempfile::tempdir().unwrap();
    let roster = SqlProvider::open(location).unwrap();
    roster
        .put(
            ConfigRecord::Operation,
            &ConfigScope::Global,
            "G",
            &json!({"roster": ["007"]}),
        )
        .unwrap();
    let agent = |priority: i64| json!({"handler": "mock-agent", "priority": priority});
    roster
        .put(ConfigRecord::Agent, &ConfigScope::Global, "007", &agent(1))
        .unwrap();

    let mut stations = [
        Station::start("station-a", location, root.path(), Some("1")),
        Station::start("station-b", location, root.path(), Some("1")),
    ];
    let registry = SqlRegistry::open(location).unwrap();
    until(root.path(), "both Stations to check in", || {
        both(&registry, |info| published_priority(info) == Some(1)).then_some(())
    });

    let edited = roster
        .put(ConfigRecord::Agent, &ConfigScope::Global, "007", &agent(9))
        .unwrap()
        .get()
        .to_string();
    until(root.path(), "the edit to reach both Stations", || {
        both(&registry, |check_in| {
            published_priority(check_in) == Some(9)
                && check_in
                    .config
                    .as_ref()
                    .and_then(|config| config.revision.as_deref())
                    == Some(edited.as_str())
        })
        .then_some(())
    });

    let refused = roster
        .put(
            ConfigRecord::Agent,
            &ConfigScope::Global,
            "009",
            &json!({"clearance": "root"}),
        )
        .unwrap_err();
    assert_eq!(refused.kind(), RosterErrorKind::Invalid, "{refused}");

    write_past_the_checks();
    until(
        root.path(),
        "both Stations to refuse the bad revision",
        || {
            both(&registry, |check_in| {
                check_in
                    .config
                    .as_ref()
                    .is_some_and(|config| !config.refused.is_empty())
            })
            .then_some(())
        },
    );
    let mut audited = registry
        .list_audit(100)
        .unwrap()
        .into_iter()
        .filter(|record| record.action == "config.refused")
        .map(|record| record.actor)
        .collect::<Vec<_>>();
    audited.sort_unstable();
    audited.dedup();
    assert_eq!(audited, ["station:station-a", "station:station-b"]);
    assert!(
        both(&registry, |info| published_priority(info) == Some(9)),
        "the last good roster keeps running"
    );
    for station in &mut stations {
        assert!(
            station.process.try_wait().unwrap().is_none(),
            "{} keeps running",
            station.name
        );
    }
}

/// Adds Agent 009 with a clearance no roster accepts, advancing the roster's revision in the
/// same transaction, as a writer outside AI6 is told to.
const PAST_THE_CHECKS: &str = "UPDATE ai6_clock SET revision = revision + 1 WHERE name = 'config'; \
     INSERT INTO ai6_config_agent (key, definition, revision) \
     SELECT '009', '{\"clearance\": \"root\"}', revision FROM ai6_clock WHERE name = 'config';";

#[test]
fn an_agent_edit_reaches_two_stations_on_sqlite_without_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ai6.db");
    let location = format!("sqlite:{}", path.display());
    an_agent_edit_reaches_both_stations(&location, &|| {
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection
            .execute_batch(&format!("BEGIN IMMEDIATE; {PAST_THE_CHECKS} COMMIT;"))
            .unwrap();
    });
}

#[test]
fn an_agent_edit_reaches_two_stations_on_postgres_without_a_restart() {
    let Some(server) = std::env::var(POSTGRES_URL_ENV)
        .ok()
        .filter(|url| !url.trim().is_empty())
    else {
        eprintln!("skipped the two-Station PostgreSQL reload test: {POSTGRES_URL_ENV} is not set");
        return;
    };
    let schema = Schema::new(&server);
    an_agent_edit_reaches_both_stations(&schema.location(), &|| {
        admin(
            &server,
            &format!(
                "SET search_path TO {}; BEGIN; {PAST_THE_CHECKS} COMMIT;",
                schema.name
            ),
        )
        .unwrap();
    });
}
