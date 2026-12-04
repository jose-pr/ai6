//! `ai6ctl agent dial` and `ai6ctl agent pair` against the bridge's own accept side, in this
//! process: `serve` for an agent that echoes lines, and a pairing desk for the PIN.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use cabuya::auth::{self, Identity, Method};
use cabuya::pairing;
use clap::Parser as _;
use coqui_acp_bridge::serve::{self, Serve};
use coqui_peer_webcrypto::{PeerId, TrustStore};
use coqui_transport_web::websocket::{Frames, Listener, ServerTls};
use coqui_transport_web::{Channel as _, Limits};

const WAIT: Duration = Duration::from_secs(60);

fn free_addr() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
}

fn identity(dir: &Path, name: &str) -> (std::path::PathBuf, String) {
    let path = dir.join(name);
    let made = Identity::open_or_create(&path, Method::Noise).unwrap();
    (path, made.peer_id().to_string())
}

#[derive(clap::Parser)]
struct Wrapped {
    #[command(flatten)]
    serve: Serve,
}

/// The bridge's `serve` on `address`, giving the one peer `allow` an agent that echoes every
/// line back, until the test process ends.
#[cfg(unix)]
fn serve_echo(identity: &Path, allow: &str, address: SocketAddr) {
    let wrapped = Wrapped::try_parse_from([
        "serve",
        "--listen",
        &address.to_string(),
        "--identity",
        identity.to_str().unwrap(),
        "--allow",
        allow,
        "--",
        "cat",
    ])
    .unwrap();
    thread::spawn(move || {
        let _ = serve::run(&wrapped.serve);
    });
    let until = Instant::now() + WAIT;
    while TcpStream::connect(address).is_err() {
        assert!(Instant::now() < until, "serve listened");
        thread::sleep(Duration::from_millis(50));
    }
}

/// Stops the command however the test ends.
struct Running {
    child: Child,
    lines: Receiver<String>,
    errors: Receiver<String>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(args: &[&str]) -> Running {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ai6ctl"))
        .arg("agent")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (out, lines) = mpsc::channel();
    let stdout = child.stdout.take().unwrap();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = out.send(line);
        }
    });
    let (err, errors) = mpsc::channel();
    let stderr = child.stderr.take().unwrap();
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let _ = err.send(line);
        }
    });
    Running {
        child,
        lines,
        errors,
    }
}

impl Running {
    fn say(&mut self, line: &str) {
        let stdin = self.child.stdin.as_mut().unwrap();
        // A command that already ended has nothing to read it.
        let _ = writeln!(stdin, "{line}").and_then(|()| stdin.flush());
    }

    fn finish(mut self) -> (std::process::ExitStatus, Vec<String>, Vec<String>) {
        drop(self.child.stdin.take());
        let until = Instant::now() + WAIT;
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < until, "the command ended");
            thread::sleep(Duration::from_millis(50));
        };
        // The readers end with the pipes.
        thread::sleep(Duration::from_millis(200));
        let out = self.lines.try_iter().collect();
        let err = self.errors.try_iter().collect();
        (status, out, err)
    }
}

const INITIALIZE: &str =
    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}"#;

#[cfg(unix)]
#[test]
fn an_agent_whose_key_is_pinned_carries_acp_lines_both_ways() {
    let keys = tempfile::tempdir().unwrap();
    let (server_path, server_id) = identity(keys.path(), "server");
    let (client_path, client_id) = identity(keys.path(), "client");
    let address = free_addr();
    serve_echo(&server_path, &client_id, address);

    let mut dial = start(&[
        "dial",
        &format!("ws://{address}/"),
        "--identity",
        client_path.to_str().unwrap(),
        "--peer",
        &server_id,
    ]);
    dial.say(INITIALIZE);
    let echoed = dial.lines.recv_timeout(WAIT).expect("the agent answered");
    assert_eq!(echoed, INITIALIZE);
    dial.say("{\"jsonrpc\":\"2.0\",\"method\":\"session/cancel\"}");
    assert_eq!(
        dial.lines.recv_timeout(WAIT).unwrap(),
        "{\"jsonrpc\":\"2.0\",\"method\":\"session/cancel\"}"
    );
    let (status, _, said) = dial.finish();
    assert!(status.success(), "{said:?}");
    assert!(
        said.iter().any(|line| line.starts_with("connected to ")),
        "{said:?}"
    );
}

#[cfg(unix)]
#[test]
fn an_agent_proving_another_key_than_the_pinned_one_is_refused_and_nothing_reaches_it() {
    let keys = tempfile::tempdir().unwrap();
    let (server_path, _server_id) = identity(keys.path(), "server");
    let (client_path, client_id) = identity(keys.path(), "client");
    let (_other_path, other_id) = identity(keys.path(), "other");
    let address = free_addr();
    serve_echo(&server_path, &client_id, address);

    let mut dial = start(&[
        "dial",
        &format!("ws://{address}/"),
        "--identity",
        client_path.to_str().unwrap(),
        "--peer",
        &other_id,
    ]);
    dial.say(INITIALIZE);
    let (status, out, said) = dial.finish();
    assert!(!status.success(), "refused: {said:?}");
    assert!(out.is_empty(), "nothing of the agent was passed: {out:?}");
    assert!(
        said.iter()
            .any(|line| line.contains("did not prove itself")),
        "{said:?}"
    );
    assert!(!said.iter().any(|line| line.starts_with("connected to ")));
}

#[test]
fn an_agent_with_no_key_named_is_not_dialed() {
    let output = Command::new(env!("CARGO_BIN_EXE_ai6ctl"))
        .args(["agent", "dial", "ws://127.0.0.1:1/"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("--peer"), "{said}");
}

/// A pairing desk on a loopback address, answering every attempt with `identity`, and the PIN it
/// shows. The paired keys go to `store`.
fn pairing_desk(identity: Identity, store: &Path) -> (SocketAddr, String) {
    let mut limits = Limits::default();
    limits.max_message = auth::MAX_PROOF_MESSAGE;
    let listener = Listener::builder("127.0.0.1:0".parse().unwrap(), ServerTls::Plain)
        .limits(limits)
        .frames(Frames::Binary)
        .build()
        .unwrap();
    let address = listener.local_addr().unwrap();
    let desk = pairing::desk().unwrap();
    let pin = desk.show_pin().unwrap().pin.as_str().to_owned();
    let store = TrustStore::open(store).unwrap();
    thread::spawn(move || {
        loop {
            let Ok(pending) = listener.next(Some(Duration::from_millis(50))) else {
                continue;
            };
            let Ok(channel) = pending.handshake() else {
                continue;
            };
            let _ = pairing::respond(&channel, &identity, &store, &desk, None, WAIT);
            channel.close();
        }
    });
    (address, pin)
}

/// Every file under `dir`, read as text, with its path.
fn files_under(dir: &Path) -> Vec<(std::path::PathBuf, String)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_under(&path));
        } else {
            let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
            found.push((path, text));
        }
    }
    found
}

fn pair_and_check(by_file: bool) -> (tempfile::TempDir, String, String) {
    let keys = tempfile::tempdir().unwrap();
    let (server_path, server_id) = identity(keys.path(), "server");
    let (client_path, _client_id) = identity(keys.path(), "client");
    let server_identity = Identity::open_or_create(&server_path, Method::Noise).unwrap();
    let desk_store = keys.path().join("desk-peers");
    let (address, pin) = pairing_desk(server_identity, &desk_store);
    let store = keys.path().join("peers");
    let url = format!("ws://{address}/");
    let pin_file = keys.path().join("pin.txt");
    let mut args = vec![
        "pair",
        &url,
        "--identity",
        client_path.to_str().unwrap(),
        "--store",
        store.to_str().unwrap(),
    ];
    if by_file {
        std::fs::write(&pin_file, format!("{pin}\n")).unwrap();
        args.extend(["--pin-file", pin_file.to_str().unwrap()]);
    }
    let mut pairing = start(&args);
    if !by_file {
        pairing.say(&pin);
    }
    let (status, out, said) = pairing.finish();
    assert!(status.success(), "{said:?}");
    assert_eq!(
        out,
        std::slice::from_ref(&server_id),
        "the agent's key is printed"
    );

    // The key is kept, and the PIN is in no file the command wrote nor anything it said.
    let kept = TrustStore::open(&store).unwrap();
    assert!(kept.is_accepted(&server_id.parse::<PeerId>().unwrap()));
    // The one file with the PIN is the test's own, which hands it to the command.
    for (path, text) in files_under(keys.path()) {
        if path != pin_file {
            assert!(!text.contains(&pin), "the PIN is in {}", path.display());
        }
    }
    assert!(
        !said.iter().chain(&out).any(|line| line.contains(&pin)),
        "the PIN was said: {said:?}"
    );
    (keys, server_id, pin)
}

#[test]
fn pairing_with_the_pin_in_a_file_keeps_the_key_and_never_writes_the_pin() {
    let _ = pair_and_check(true);
}

#[test]
fn pairing_with_the_pin_on_standard_input_keeps_the_key_and_never_writes_the_pin() {
    let _ = pair_and_check(false);
}

#[cfg(unix)]
#[test]
fn a_key_that_pairing_kept_is_the_one_a_later_dial_may_name_by_the_store() {
    let (keys, server_id, _pin) = pair_and_check(true);
    // The same agent key, now served by the bridge to the client that paired.
    let (server_path, same_id) = (keys.path().join("server"), server_id.clone());
    let client_id = Identity::open_or_create(&keys.path().join("client"), Method::Noise)
        .unwrap()
        .peer_id()
        .to_string();
    assert_eq!(same_id, server_id);
    let address = free_addr();
    serve_echo(&server_path, &client_id, address);
    let mut dial = start(&[
        "dial",
        &format!("ws://{address}/"),
        "--identity",
        keys.path().join("client").to_str().unwrap(),
        "--trust-store",
        keys.path().join("peers").to_str().unwrap(),
    ]);
    dial.say(INITIALIZE);
    assert_eq!(dial.lines.recv_timeout(WAIT).unwrap(), INITIALIZE);
    let (status, _, said) = dial.finish();
    assert!(status.success(), "{said:?}");
}

#[cfg(unix)]
#[test]
fn a_trust_store_that_does_not_hold_the_agent_refuses_it() {
    let keys = tempfile::tempdir().unwrap();
    let (server_path, _server_id) = identity(keys.path(), "server");
    let (client_path, client_id) = identity(keys.path(), "client");
    let address = free_addr();
    serve_echo(&server_path, &client_id, address);
    let empty = keys.path().join("empty-peers");
    drop(TrustStore::open(&empty).unwrap());
    let dial = start(&[
        "dial",
        &format!("ws://{address}/"),
        "--identity",
        client_path.to_str().unwrap(),
        "--trust-store",
        empty.to_str().unwrap(),
    ]);
    let (status, out, said) = dial.finish();
    assert!(!status.success(), "{said:?}");
    assert!(out.is_empty());
}
