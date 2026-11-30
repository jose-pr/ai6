//! `ai6ctl stations pair` end-to-end against a real Universal Exports gateway and Stations.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use ai6::directorates::registry::backend::*;
use ai6::station::identity::{Policy, open_identity, open_peers};
use ai6::station::limits::PeerLimits;
use ai6::station::pairing::{JoinLink, PeerService, greet, join};
use ai6::station::publisher::Config as PublisherConfig;
use ai6::station::server::{ServeConfig, StationConfig, StationRole, serve_with_options};
use ai6::{
    Attempt, Authenticator, AuthorizationDecision, AuthorizationRequest, Authorizer, Directory,
    FileRegistry, Lookup, MemoryProvider, Person, Verdict, guatiao::library::ProviderError,
};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use universal_exports::{
    AccessProviders, Gateway, GatewayConfig, GatewayLimits, SharedStationToken,
};

const TOKEN: &str = "exports-test-credential-with-more-than-32-bytes";

struct PolicyAuth;

impl Authenticator for PolicyAuth {
    fn authenticate(&self, attempt: Attempt) -> Result<Verdict, ProviderError> {
        let name = if attempt.name.as_deref() == Some("viewer") {
            "viewer"
        } else {
            "m"
        };
        Ok(Verdict::Valid(Lookup {
            by: "name".to_owned(),
            value: name.to_owned(),
            ..Default::default()
        }))
    }
}

impl Directory for PolicyAuth {
    fn lookup(&self, lookup: Lookup) -> Result<Option<Person>, ProviderError> {
        let (id, name) = if lookup.value == "viewer" || lookup.value == "person-viewer" {
            ("person-viewer", "viewer")
        } else {
            ("person-m", "m")
        };
        Ok(Some(Person {
            id: id.to_owned(),
            name: name.to_owned(),
            ..Person::default()
        }))
    }
}

impl Authorizer for PolicyAuth {
    fn authorize(
        &self,
        request: AuthorizationRequest,
    ) -> Result<AuthorizationDecision, ProviderError> {
        let allowed = !(request.person.name == "viewer" && request.action == "station.enroll");
        Ok(AuthorizationDecision {
            allowed,
            limits: BTreeMap::new(),
        })
    }
}

async fn login_token(server: &str, secret: &str) -> String {
    let login: Value = reqwest::Client::new()
        .post(format!("{server}/v1/auth/login"))
        .header("origin", "https://exports.example")
        .header("x-forwarded-proto", "https")
        .json(&json!({"name": secret, "secret": secret}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    login["token"].as_str().unwrap().to_owned()
}

async fn start_gateway(
    registry: Arc<FileRegistry>,
) -> (String, String, String, oneshot::Sender<()>) {
    let roster = ai6::Roster::builder().build().unwrap();
    let gateway = Gateway::with_access(
        GatewayConfig::new(
            "https://exports.example",
            TOKEN,
            GatewayLimits::default(),
            Duration::from_secs(60),
            Duration::from_secs(30),
        )
        .unwrap(),
        registry,
        AccessProviders::new(
            Arc::new(PolicyAuth),
            Arc::new(PolicyAuth),
            Arc::new(PolicyAuth),
        ),
    )
    .with_roster(Arc::new(MemoryProvider::new(roster)))
    .with_station_auth(SharedStationToken::Allowed, 1_000);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown, stopped) = oneshot::channel();
    tokio::spawn(async move {
        let _ = axum::serve(listener, gateway.router())
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await;
    });
    let server = format!("http://{address}");
    let operator = login_token(&server, "m").await;
    let viewer = login_token(&server, "viewer").await;
    (server, operator, viewer, shutdown)
}

async fn run_ai6ctl(server: &str, token: &str, args: &[&str]) -> std::process::Output {
    let (server, token) = (server.to_owned(), token.to_owned());
    let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_ai6ctl"))
            .arg("--timeout")
            .arg("30")
            .arg("--server")
            .arg(server)
            .args(args)
            .env("UNEX_ACCESS_TOKEN", token)
            .output()
            .unwrap()
    })
    .await
    .unwrap()
}

fn free_addr() -> SocketAddr {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap()
}

async fn start_station(
    station_id: &str,
    roles: Vec<StationRole>,
    registry: Arc<FileRegistry>,
    server: &str,
    extra_toml: &str,
) -> (tempfile::TempDir, Arc<PeerService>, oneshot::Sender<()>) {
    let dir = tempfile::tempdir().unwrap();
    let config_dir = dir.path().join("config");
    let state_dir = dir.path().join("state");
    let secrets_dir = dir.path().join("secrets");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::create_dir_all(&state_dir).unwrap();
    std::fs::create_dir_all(&secrets_dir).unwrap();
    if !extra_toml.is_empty() {
        std::fs::write(config_dir.join("station.toml"), extra_toml).unwrap();
    }
    let peer_addr = free_addr();
    let policy = Policy::default();
    let peers = PeerService::open(&state_dir, Some(peer_addr), &policy, &PeerLimits::default())
        .unwrap()
        .unwrap();
    let station = StationConfig::default()
        .with_state_dir(state_dir)
        .with_roles(roles);
    let config = ServeConfig::new(free_addr())
        .with_station_id(station_id)
        .with_config_dir(&config_dir)
        .with_secrets_dir(&secrets_dir)
        .with_registry(registry)
        .with_station_config(station)
        .with_peers(peers.clone())
        .with_publisher(PublisherConfig::try_new(server, TOKEN).unwrap());
    let (stop, stopped) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = serve_with_options(config, async {
            let _ = stopped.await;
        })
        .await;
    });
    (dir, peers, stop)
}

#[tokio::test]
async fn stations_pair_invite_joins_second_station_and_shows_both_in_stations_list() {
    let reg_dir = tempfile::tempdir().unwrap();
    let registry = Arc::new(FileRegistry::open(reg_dir.path()));
    let (server, operator, viewer, _stop_gw) = start_gateway(registry.clone()).await;

    let (_hq_dir, hq_peers, _stop_hq) = start_station(
        "hq",
        vec![StationRole::Control, StationRole::Execution],
        registry.clone(),
        &server,
        "[peers]\npin = true\n",
    )
    .await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        let is_hq = registry
            .headquarters()
            .ok()
            .flatten()
            .is_some_and(|lease| lease.station() == "hq");
        if is_hq {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Viewer without station.enroll is refused cleanly.
    let denied = run_ai6ctl(&server, &viewer, &["stations", "pair", "invite"]).await;
    assert!(!denied.status.success());

    // Operator mints an invitation link through `ai6ctl stations pair invite`.
    let invited = run_ai6ctl(
        &server,
        &operator,
        &["stations", "pair", "invite", "--label", "worker-2"],
    )
    .await;
    let invite_stdout = String::from_utf8_lossy(&invited.stdout);
    assert!(
        invited.status.success(),
        "stdout={invite_stdout} stderr={}",
        String::from_utf8_lossy(&invited.stderr)
    );
    let link_str = invite_stdout
        .lines()
        .find(|line| line.starts_with("ai6-join:"))
        .unwrap_or_else(|| panic!("expected ai6-join link in output:\n{invite_stdout}"))
        .trim()
        .to_owned();
    let link = JoinLink::parse(&link_str).unwrap();

    // Non-secret status works and PIN toggle works through `ai6ctl`.
    let pending = run_ai6ctl(&server, &operator, &["stations", "pair", "pending"]).await;
    let pending_out = String::from_utf8_lossy(&pending.stdout);
    assert!(
        pending.status.success(),
        "{}",
        String::from_utf8_lossy(&pending.stderr)
    );
    assert!(pending_out.contains("invitation on"), "{pending_out}");
    assert!(pending_out.contains("PIN on"), "{pending_out}");

    let shown_pin = run_ai6ctl(&server, &operator, &["stations", "pair", "pin"]).await;
    assert!(shown_pin.status.success());
    let pin_out = String::from_utf8_lossy(&shown_pin.stdout);
    assert!(pin_out.contains("PIN "), "{pin_out}");
    let cleared = run_ai6ctl(&server, &operator, &["stations", "pair", "pin", "--clear"]).await;
    assert!(cleared.status.success());

    // Second Station starts, joins HQ via the invitation link, speaks ai6-station/1, and checks in.
    let (worker_dir, worker_peers, _stop_worker) = start_station(
        "worker",
        vec![StationRole::Execution],
        registry.clone(),
        &server,
        "",
    )
    .await;
    let worker_state = worker_dir.path().join("state");
    let worker_id = open_identity(&worker_state).unwrap();
    let worker_store = open_peers(&worker_state, &Policy::default()).unwrap();
    let joined = join(
        &worker_id,
        &worker_store,
        &Policy::default(),
        &link,
        link.address.as_deref().unwrap(),
        "worker",
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(joined.peer, hq_peers.id());
    assert_eq!(
        greet(
            &worker_id,
            &hq_peers.id(),
            &Policy::default(),
            link.address.as_deref().unwrap(),
        )
        .await
        .unwrap(),
        "ai6-station/1"
    );
    assert!(hq_peers.store().is_accepted(&worker_peers.id()));

    // Both Stations appear in `ai6ctl stations`, along with HQ's `[peers]` weakening.
    let mut listed = String::new();
    let list_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < list_deadline {
        let out = run_ai6ctl(&server, &operator, &["stations"]).await;
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            if text.contains("hq\t") && text.contains("worker\t") {
                listed = text;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        listed.contains("hq\t") && listed.contains("worker\t"),
        "expected both Stations in `ai6ctl stations` output:\n{listed}"
    );
    assert!(listed.contains("weakened (peers):"), "{listed}");

    // Device-flow lookup, approval, and denial through `ai6ctl stations pair` work too.
    let open_link = JoinLink {
        inviter: hq_peers.id(),
        secret: None,
        address: link.address.clone(),
    };
    let (code_tx, code_rx) = oneshot::channel::<String>();
    let third_dir = tempfile::tempdir().unwrap();
    let third_id = open_identity(third_dir.path()).unwrap();
    let third_store = open_peers(third_dir.path(), &Policy::default()).unwrap();
    let third_handle = tokio::spawn(async move {
        let mut sender = Some(code_tx);
        join(
            &third_id,
            &third_store,
            &Policy::default(),
            &open_link,
            open_link.address.as_deref().unwrap(),
            "third-device",
            |code| {
                if let Some(tx) = sender.take() {
                    let _ = tx.send(code.to_owned());
                }
            },
        )
        .await
    });
    let code = tokio::time::timeout(Duration::from_secs(5), code_rx)
        .await
        .unwrap()
        .unwrap();
    let inspected = run_ai6ctl(&server, &operator, &["stations", "pair", "pending", &code]).await;
    let inspected_out = String::from_utf8_lossy(&inspected.stdout);
    assert!(inspected.status.success(), "{inspected_out}");
    assert!(inspected_out.contains("third-device"), "{inspected_out}");

    let wrong_peer = run_ai6ctl(
        &server,
        &operator,
        &[
            "stations",
            "pair",
            "approve",
            &code,
            "--peer-id",
            "sha256:0000000000000000000000000000000000000000000000000000000000000000",
        ],
    )
    .await;
    assert!(!wrong_peer.status.success());

    let peer_line = inspected_out
        .lines()
        .find_map(|line| line.trim().strip_prefix("Station"))
        .map(str::trim)
        .expect("inspected output should include Station peer id");
    let approved = run_ai6ctl(
        &server,
        &operator,
        &["stations", "pair", "approve", &code, "--peer-id", peer_line],
    )
    .await;
    assert!(
        approved.status.success(),
        "{}",
        String::from_utf8_lossy(&approved.stderr)
    );
    let device_joined = tokio::time::timeout(Duration::from_secs(5), third_handle)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(device_joined.mode, "device flow");
}

#[tokio::test]
async fn submit_reads_pin_from_stdin_and_refuses_pin_on_argv() {
    use std::io::Write as _;
    use std::process::Stdio;

    let (tx, rx) = oneshot::channel::<Value>();
    let captured = Arc::new(tokio::sync::Mutex::new(Some(tx)));
    let app = axum::Router::new().route(
        "/v1/user/stations/pairing/submit",
        axum::routing::post({
            let captured = captured.clone();
            move |axum::Json(body): axum::Json<Value>| {
                let captured = captured.clone();
                async move {
                    if let Some(sender) = captured.lock().await.take() {
                        let _ = sender.send(body);
                    }
                    axum::Json(json!({"station_id": "hq", "submitted": true}))
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let server = format!("http://{addr}");

    // Passing a PIN in argv must be refused before any network request is made.
    let argv_refused = run_ai6ctl(
        &server,
        "unused-token",
        &["stations", "pair", "submit", "654321"],
    )
    .await;
    assert!(!argv_refused.status.success());

    // Piping the PIN on stdin submits it without putting the secret in argv.
    let out = tokio::task::spawn_blocking(move || {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ai6ctl"))
            .args([
                "--timeout",
                "10",
                "--server",
                &server,
                "stations",
                "pair",
                "submit",
                "--slot",
                "2",
            ])
            .env("UNEX_ACCESS_TOKEN", "unused-token")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"654321\n").unwrap();
        child.wait_with_output().unwrap()
    })
    .await
    .unwrap();
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let received = tokio::time::timeout(Duration::from_secs(5), rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(received["slot"], 2);
    assert_eq!(received["pin"], "654321");
}
