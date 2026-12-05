//! Two Stations sharing one PostgreSQL database: they elect one Headquarters, read one
//! roster, and the survivor takes over when the Headquarters goes dark. Two Stations sharing
//! one SQLite or PostgreSQL roster take up an edit without a restart and refuse a bad one.
//!
//! The PostgreSQL cases run when `AI6_TEST_POSTGRES_URL` names a `postgres://` server whose
//! user may create schemas; otherwise they say why they skipped and pass.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cabuya::auth::{self, Identity, Method, Proof, Sealed, Trust};
use cabuya::link::{self, Host, Options, Services};
use cabuya::mux::{Limits as MuxLimits, Side};
use cabuya::peers::{NoEvents, PeerRecord, PeerStore};
use coqui_transport_web::websocket::{Frames, Listener, ServerTls};
use coqui_transport_web::{Channel as _, Limits as TransportLimits};

use ai6::directorates::m::config::{ConfigProvider, ConfigRecord, ConfigScope, SqlProvider};
use ai6::directorates::registry::sql::SqlRegistry;
use ai6::wire::link::{DIPTEL, Enrolment, Hello, Offer, Reply, Welcome};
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

/// The gateway end of the Stations' link, enough for it: it enrols the key a Station names,
/// welcomes the link that proves that key and says which Stations are linked, and it answers the
/// Stations' other requests as a gateway with nothing to say does.
struct Gateway {
    origin: String,
    enrolments: Arc<Mutex<BTreeMap<String, String>>>,
    linked: Arc<Mutex<BTreeSet<String>>>,
    stop: Arc<AtomicBool>,
    threads: Vec<thread::JoinHandle<()>>,
}

/// A link's life on the gateway: the Station it welcomed is linked until the link ends.
struct Grants(String);

impl PeerStore for Grants {
    fn get(&self, peer: &str) -> Result<Option<PeerRecord>, cabuya::Error> {
        Ok((peer == self.0).then(|| PeerRecord::new(peer).granting(DIPTEL)))
    }

    fn put(&self, _: &PeerRecord) -> Result<(), cabuya::Error> {
        Ok(())
    }

    fn remove(&self, _: &str) -> Result<(), cabuya::Error> {
        Ok(())
    }
}

impl Gateway {
    fn start() -> Self {
        let identity = Identity::generate(Method::Noise).unwrap();
        let mut transport = TransportLimits::default();
        transport.max_message = auth::MAX_PROOF_MESSAGE;
        let links = Listener::builder("127.0.0.1:0".parse().unwrap(), ServerTls::Plain)
            .limits(transport)
            .frames(Frames::Binary)
            .build()
            .unwrap();
        let link_address = links.local_addr().unwrap();
        let http = TcpListener::bind("127.0.0.1:0").unwrap();
        http.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", http.local_addr().unwrap());
        let enrolments: Arc<Mutex<BTreeMap<String, String>>> = Arc::default();
        let linked: Arc<Mutex<BTreeSet<String>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let peer_id = identity.peer_id().to_string();
        let serving_http = {
            let (stop, enrolments) = (stop.clone(), enrolments.clone());
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    match http.accept() {
                        Ok((stream, _)) => {
                            let (enrolments, peer_id) = (enrolments.clone(), peer_id.clone());
                            thread::spawn(move || {
                                answer(stream, &enrolments, &peer_id, link_address)
                            });
                        }
                        Err(_) => thread::sleep(Duration::from_millis(20)),
                    }
                }
            })
        };
        let serving_links = {
            let (stop, enrolments, linked) = (stop.clone(), enrolments.clone(), linked.clone());
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let Ok(pending) = links.next(Some(Duration::from_millis(50))) else {
                        continue;
                    };
                    let (identity, enrolments, linked, stop) = (
                        identity.clone(),
                        enrolments.clone(),
                        linked.clone(),
                        stop.clone(),
                    );
                    thread::spawn(move || {
                        if let Ok(channel) = pending.handshake() {
                            serve_link(&channel, &identity, &enrolments, &linked, &stop);
                            channel.close();
                        }
                    });
                }
            })
        };
        Self {
            origin,
            enrolments,
            linked,
            stop,
            threads: vec![serving_http, serving_links],
        }
    }

    fn linked(&self) -> BTreeSet<String> {
        self.linked.lock().unwrap().clone()
    }

    fn enrolled(&self) -> usize {
        self.enrolments.lock().unwrap().len()
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// Answers one HTTP request of a Station: the enrolment of its link key, and an empty answer to
/// the polls it makes while it has no link.
fn answer(
    stream: std::net::TcpStream,
    enrolments: &Mutex<BTreeMap<String, String>>,
    peer_id: &str,
    link: SocketAddr,
) {
    stream.set_nonblocking(false).unwrap();
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    if reader.read_line(&mut request).is_err() {
        return;
    }
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() {
            return;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap_or(0);
        }
        if line == "\r\n" || line.is_empty() {
            break;
        }
    }
    let mut body = vec![0; length];
    if reader.read_exact(&mut body).is_err() {
        return;
    }
    let (status, answer) = if request.contains(" /v1/station/link ") {
        let enrolment: Enrolment = serde_json::from_slice(&body).unwrap();
        enrolments
            .lock()
            .unwrap()
            .insert(enrolment.station, enrolment.peer);
        let offer = Offer {
            peer: peer_id.to_owned(),
            // An address, not a path: the Station dials what its origin joined with this gives.
            path: format!("ws://{link}/link"),
            max_message: 1 << 20,
        };
        ("200 OK", serde_json::to_string(&offer).unwrap())
    } else {
        ("204 No Content", String::new())
    };
    let _ = write!(
        writer,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
        answer.len()
    );
}

/// Serves one link: welcomes it when its key is the one the Station it names enrolled, answers
/// what the Station publishes on `diptel/1` as a gateway that holds no Run does, and counts the
/// Station as linked until the link ends.
fn serve_link<C: coqui_transport_web::Channel>(
    channel: &C,
    identity: &Identity,
    enrolments: &Mutex<BTreeMap<String, String>>,
    linked: &Mutex<BTreeSet<String>>,
    stop: &AtomicBool,
) {
    let proof = Proof::builder(identity.clone())
        .initiators(Trust::asked(|_, _, _| true))
        .build()
        .unwrap();
    let limits = MuxLimits::default();
    let Ok(established) = auth::prove(
        &proof,
        channel,
        Duration::from_secs(10),
        limits.max_frame + limits.max_metadata,
    ) else {
        return;
    };
    let peer = established.peer.to_string();
    let sealed = Sealed::new(channel, established.session)
        .with_check(|| !stop.load(Ordering::SeqCst))
        .with_check_every(Duration::from_millis(100));
    let Ok(Some(hello)) = sealed.receive(Some(Duration::from_secs(10))) else {
        return;
    };
    let Ok(hello) = serde_json::from_slice::<Hello>(&hello) else {
        return;
    };
    let enrolled = enrolments.lock().unwrap().get(&hello.station).cloned();
    if enrolled.as_deref() != Some(peer.as_str()) {
        return;
    }
    let welcome = serde_json::to_vec(&Welcome {
        max_message: 1 << 20,
    })
    .unwrap();
    if sealed.send(&welcome).is_err() {
        return;
    }
    linked.lock().unwrap().insert(hello.station.clone());
    let services = Services::default().with(
        DIPTEL,
        Box::new(|stream, _| {
            let none = serde_json::to_vec(&Reply {
                status: 404,
                registered: None,
            })
            .unwrap();
            while let Ok(Some(_)) = stream.receive(None) {
                if stream.send(&none).is_err() {
                    break;
                }
            }
            stream.close();
        }),
    );
    let store = Grants(peer.clone());
    let host = Host {
        store: &store,
        services: &services,
        events: &NoEvents,
    };
    let mut options = Options::default();
    options.limits.max_message = 1 << 20;
    options.recheck = Duration::from_millis(100);
    link::serve(&sealed, Side::Answered, options, None, &peer, &host);
    linked.lock().unwrap().remove(&hello.station);
    sealed.close();
}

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
        Self::start_publishing(name, location, root, poll, None)
    }

    /// As [`start`](Self::start); with `gateway_link` the Station publishes to the Universal
    /// Exports at `origin`, and its `station` record says `[publisher] gateway_link` is that
    /// value: how it holds or gives up the link is all that differs.
    fn start_publishing(
        name: &'static str,
        location: &str,
        root: &Path,
        poll: Option<&str>,
        gateway_link: Option<(&str, &str)>,
    ) -> Self {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let poll = poll.map_or(String::new(), |seconds| {
            format!(
                "poll = {seconds}
"
            )
        });
        let bootstrap = dir.join("ai6.cfg");
        let unex = gateway_link.map_or(String::new(), |(_, origin)| {
            format!(
                "[unex]
url = '{origin}'
station_token = {{ provider = 'inline', value = 'ha-test-station-token-long-enough-to-publish' }}
"
            )
        });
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
{unex}"
            ),
        )
        .unwrap();
        let record = match gateway_link {
            Some((link, _)) => {
                json!({"roles": ["control"], "publisher": {"gateway_link": link}})
            }
            None => json!({"roles": ["control"]}),
        };
        // Both Stations only stand for Headquarters: a Station record every Station reads.
        SqlProvider::open(location)
            .unwrap()
            .put(
                ConfigRecord::Station,
                &ConfigScope::Global,
                ConfigRecord::SINGLETON_KEY,
                &record,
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
    two_stations_elect_share_and_fail_over(None);
}

/// The same, with each Station linked to a gateway (`[publisher] gateway_link = "auto"`): both
/// links are up while they elect, and the survivor's is up after the Headquarters goes dark.
#[test]
fn the_same_two_stations_on_the_link() {
    two_stations_elect_share_and_fail_over(Some(("auto", true)));
}

/// The same, with each Station publishing over HTTP only (`"off"`): none enrols a key.
#[test]
fn the_same_two_stations_publishing_over_http_only() {
    two_stations_elect_share_and_fail_over(Some(("off", true)));
}

/// The same, with each Station insisting on a link to a gateway that does not answer (`"on"`):
/// it says so and carries on, and election, the roster and failover do not wait on it.
#[test]
fn the_same_two_stations_insisting_on_a_link_they_cannot_hold() {
    two_stations_elect_share_and_fail_over(Some(("on", false)));
}

/// `publishing` is the `gateway_link` the Stations are set to, and whether a gateway answers.
fn two_stations_elect_share_and_fail_over(publishing: Option<(&str, bool)>) {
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
    let gateway = publishing
        .filter(|(_, answering)| *answering)
        .map(|_| Gateway::start());
    let origin = gateway.as_ref().map_or_else(
        || "http://127.0.0.1:1".to_owned(),
        |gateway| gateway.origin.clone(),
    );
    let towards = publishing.map(|(link, _)| (link, origin.as_str()));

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
        Station::start_publishing("station-a", &location, root.path(), None, towards),
        Station::start_publishing("station-b", &location, root.path(), None, towards),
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

    // On the link, each Station's is up while they elect.
    if let (Some(gateway), Some(("auto", _))) = (&gateway, publishing) {
        until(root.path(), "both Stations to hold a link", || {
            (gateway.linked().len() == 2).then_some(())
        });
    }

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
    if let Some((link, _)) = publishing {
        // The setting reached the Station: insisting on a link it cannot hold is said; holding
        // one or giving it up is not.
        let said = std::fs::read_to_string(root.path().join("station-a.log"))
            .unwrap_or_default()
            .contains("gateway_link is on")
            || std::fs::read_to_string(root.path().join("station-b.log"))
                .unwrap_or_default()
                .contains("gateway_link is on");
        assert_eq!(said, link == "on");
    }
    if let Some(gateway) = &gateway {
        if publishing.is_some_and(|(link, _)| link == "auto") {
            // The Headquarters' link ended with it; the survivor's holds.
            let survivor = stations[survivor].name.to_owned();
            until(root.path(), "only the survivor to hold a link", || {
                (gateway.linked() == BTreeSet::from([survivor.clone()])).then_some(())
            });
        } else {
            assert_eq!(
                gateway.enrolled(),
                0,
                "a Station set to HTTP only enrols no key"
            );
            assert!(gateway.linked().is_empty());
        }
    }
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
