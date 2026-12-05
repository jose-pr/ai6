//! The link to a person's own agent: a code binds a relay's key once, the key alone admits it
//! after, and a revoke or a lost action ends it. A real relay's side is played with the same
//! cabuya link and WebSocket driver the relay program is built on.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cabuya::auth::{Identity, Method, Proof, Sealed, Trust, prove_out};
use cabuya::mux::{Limits, LinkState, Mux, Side};
use coqui_transport_web::websocket::{Dialer, Frames};
use coqui_transport_web::{Channel as _, Dialer as _, Kind};

use super::*;

/// A gateway's settings with `[assistant.own_agent]` as `table` says, over the defaults.
pub(super) fn own_agent_config(table: Value) -> AssistantConfig {
    let limits: ai6::AssistantOwnAgentLimits = ai6::read_definition(&table).unwrap();
    AssistantConfig::default()
        .with_own_agent_limits(limits)
        .unwrap()
}

/// What a relay's thread has seen of its link.
#[derive(Default)]
struct Seen {
    /// The proof held and the link was up.
    up: AtomicBool,
    /// The link ended, however it did.
    ended: AtomicBool,
    /// The stream the relay opened ended, and how.
    stream_ended: Mutex<Option<String>>,
    /// Told to leave.
    leave: AtomicBool,
}

/// A relay: a key, and the thread that holds its link to the gateway.
pub(super) struct Relay {
    pub(super) identity: Identity,
    seen: Arc<Seen>,
    thread: Option<tokio::task::JoinHandle<()>>,
    /// How long it waits after connecting before it proves its key.
    delay: Duration,
    /// Echo each message received on `acp/1` back on `acp/1`.
    echo: bool,
    /// Spawn `ai6-acp-fake-agent` with these env vars and bridge its stdio over `acp/1`.
    pub(super) agent_env: Option<Vec<(String, String)>>,
}

impl Relay {
    /// A relay with a key of its own.
    pub(super) fn new() -> Self {
        Self::with(Identity::generate(Method::DEFAULT).unwrap())
    }

    pub(super) fn with(identity: Identity) -> Self {
        Self {
            identity,
            seen: Arc::default(),
            thread: None,
            delay: Duration::ZERO,
            echo: false,
            agent_env: None,
        }
    }

    pub(super) fn with_fake_agent(identity: Identity, env: Vec<(String, String)>) -> Self {
        let mut relay = Self::with(identity);
        relay.agent_env = Some(env);
        relay
    }

    pub(super) fn peer_id(&self) -> String {
        self.identity.peer_id().to_string()
    }

    /// Dials the gateway of `served`, proves the relay's key against `gateway` (the gateway's
    /// own peer id) and opens `acp/1` with `metadata`, when there is some. The link is held until
    /// [`leave`](Self::leave) or the gateway ends it.
    pub(super) fn dial(&mut self, served: &Served, gateway: &str, metadata: Option<Vec<u8>>) {
        self.dial_at(&served.base, gateway, metadata);
    }

    /// As [`dial`](Self::dial), at the gateway served at `base`.
    fn dial_at(&mut self, base: &str, gateway: &str, metadata: Option<Vec<u8>>) {
        let url = format!("{}/v1/assistant/agent-link", base.replacen("http", "ws", 1));
        let (identity, gateway, seen) =
            (self.identity.clone(), gateway.to_owned(), self.seen.clone());
        let delay = self.delay;
        let echo = self.echo;
        let agent_env = self.agent_env.clone();
        *seen.stream_ended.lock().unwrap() = None;
        seen.up.store(false, Ordering::SeqCst);
        seen.ended.store(false, Ordering::SeqCst);
        seen.leave.store(false, Ordering::SeqCst);
        self.thread = Some(tokio::task::spawn_blocking(move || {
            hold(
                &url,
                &identity,
                &gateway,
                metadata.as_deref(),
                delay,
                echo,
                agent_env.as_deref(),
                &seen,
            );
            seen.ended.store(true, Ordering::SeqCst);
        }));
    }

    pub(super) fn leave(&self) {
        self.seen.leave.store(true, Ordering::SeqCst);
    }

    pub(super) fn up(&self) -> bool {
        self.seen.up.load(Ordering::SeqCst)
    }

    pub(super) fn ended(&self) -> bool {
        self.seen.ended.load(Ordering::SeqCst)
    }

    /// How the stream it opened ended, if it has.
    fn stream_end(&self) -> Option<String> {
        self.seen.stream_ended.lock().unwrap().clone()
    }

    pub(super) async fn finished(&mut self) {
        self.leave();
        if let Some(thread) = self.thread.take() {
            thread.await.unwrap();
        }
    }
}

pub(super) fn fake_agent_bin() -> std::path::PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    BUILT.call_once(|| {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let status = std::process::Command::new(cargo)
            .args([
                "build",
                "--offline",
                "-p",
                "ai6-agent-acp",
                "--bin",
                "ai6-acp-fake-agent",
            ])
            .status()
            .expect("cargo build ai6-acp-fake-agent");
        assert!(status.success(), "cargo build ai6-acp-fake-agent failed");
    });
    let name = format!("ai6-acp-fake-agent{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .skip(1)
        .take(3)
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("{name} not found beside {exe:?}"))
}

/// The relay's side of one link, on a blocking thread.
#[allow(clippy::too_many_arguments)]
fn hold(
    url: &str,
    identity: &Identity,
    gateway: &str,
    metadata: Option<&[u8]>,
    delay: Duration,
    echo: bool,
    agent_env: Option<&[(String, String)]>,
    seen: &Seen,
) {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::process::{Command, Stdio};

    let agent_bin = agent_env.map(|envs| (fake_agent_bin(), envs));
    let proof = Proof::builder(identity.clone())
        .responders(Trust::pinned([gateway.parse().unwrap()]))
        .build()
        .unwrap();
    let mut dialer = Dialer::builder().frames(Frames::Binary).build().unwrap();
    let Ok(channel) = dialer.dial(
        Kind::WebSocket,
        &url.parse().unwrap(),
        Duration::from_secs(10),
    ) else {
        return;
    };
    std::thread::sleep(delay);
    let limits = Limits::default();
    let Ok(established) = prove_out(
        &proof,
        &channel,
        Duration::from_secs(10),
        proof.method().record_length(limits.max_message),
    ) else {
        return;
    };
    let sealed = Sealed::new(&channel, established.session);
    let mut child = agent_bin.map(|(bin, envs)| {
        let mut cmd = Command::new(bin);
        cmd.envs(envs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        cmd.spawn().expect("spawn ai6-acp-fake-agent")
    });
    let mut child_stdin = child.as_mut().and_then(|c| c.stdin.take());
    let stdout_rx = child.as_mut().and_then(|c| c.stdout.take()).map(|stdout| {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if !line.trim().is_empty() && tx.send(line).is_err() {
                    break;
                }
            }
        });
        rx
    });
    Mux::run(&sealed, Side::Dialed, limits, None, |mux| {
        seen.up.store(true, Ordering::SeqCst);
        let stream = metadata.map(|metadata| mux.open_with("acp/1", metadata).unwrap());
        while !seen.leave.load(Ordering::SeqCst) && matches!(mux.link_state(), LinkState::Up) {
            if let Some(end) = stream.as_ref().and_then(|stream| stream.end()) {
                *seen.stream_ended.lock().unwrap() = Some(format!("{end:?}"));
                // The link may go on with no stream; a test that wants it ended leaves.
                std::thread::sleep(Duration::from_millis(20));
            } else if let Some(stream) = stream.as_ref()
                && (echo || child_stdin.is_some())
            {
                if let Some(rx) = &stdout_rx {
                    while let Ok(line) = rx.try_recv() {
                        let _ = stream.send(line.as_bytes());
                    }
                }
                if let Ok(Some(msg)) = stream.receive(Some(Duration::from_millis(10))) {
                    if let Some(stdin) = child_stdin.as_mut() {
                        let _ = stdin.write_all(&msg);
                        if !msg.ends_with(b"\n") {
                            let _ = stdin.write_all(b"\n");
                        }
                        let _ = stdin.flush();
                    } else if echo {
                        let req: Value = serde_json::from_slice(&msg).unwrap_or(Value::Null);
                        let result = if req["method"] == "initialize" {
                            json!({"protocolVersion": 1, "agentCapabilities": {"mcpCapabilities": {"http": true}}})
                        } else {
                            json!({"echo": req["method"]})
                        };
                        let reply = json!({"jsonrpc": "2.0", "id": req["id"], "result": result});
                        let _ = stream.send(reply.to_string().as_bytes());
                    }
                }
            } else {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        if let Some(end) = stream.as_ref().and_then(|stream| stream.end()) {
            seen.stream_ended
                .lock()
                .unwrap()
                .get_or_insert(format!("{end:?}"));
        }
    });
    drop(child_stdin);
    if let Some(mut c) = child {
        let _ = c.kill();
        let _ = c.wait();
    }
    sealed.close();
    channel.close();
}

/// Waits up to ten seconds for `condition`.
pub(super) async fn until(what: &str, mut condition: impl FnMut() -> bool) {
    for _ in 0..500 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("gave up waiting for {what}");
}

/// What `POST /v1/user/assistant/agent-links` answers `bearer`.
async fn ask(served: &Served, bearer: &str) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("{}/v1/user/assistant/agent-links", served.base))
        .bearer_auth(bearer)
        .send()
        .await
        .unwrap()
}

/// A code of `bearer`'s, and the gateway's peer id.
pub(super) async fn new_code(served: &Served, bearer: &str) -> (String, String) {
    let answered = ask(served, bearer).await;
    assert_eq!(answered.status(), 200);
    let body: Value = answered.json().await.unwrap();
    (
        body["code"].as_str().unwrap().to_owned(),
        body["gateway_peer_id"].as_str().unwrap().to_owned(),
    )
}

pub(super) fn hello(code: &str, label: &str) -> Option<Vec<u8>> {
    Some(
        json!({"code": code, "label": label})
            .to_string()
            .into_bytes(),
    )
}

pub(super) fn links_of(served: &Served, person: &str) -> Vec<ai6::AgentLinkRecord> {
    served.registry.agent_links(Some(person)).unwrap()
}

#[tokio::test]
async fn a_good_code_binds_a_peer_once() {
    let served = served(AssistantConfig::default()).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    // The Registry holds the code's digest, in a file named by it, and not the code.
    let kept: Vec<_> = std::fs::read_dir(served._directory.path().join("agent-link-codes"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(kept.len(), 1);
    assert!(!kept[0].to_string_lossy().contains(&code));
    assert!(!std::fs::read_to_string(&kept[0]).unwrap().contains(&code));
    // The code is held as a digest: it is in no Registry file and no audit record.
    assert_eq!(
        audits(&served, "moneypenny.own_agent.code_created").len(),
        1
    );

    let mut relay = Relay::new();
    relay.dial(&served, &gateway, hello(&code, "laptop"));
    until("the link to bind", || {
        !links_of(&served, "operator-007").is_empty()
    })
    .await;
    let bound = links_of(&served, "operator-007");
    assert_eq!(bound.len(), 1);
    assert_eq!(bound[0].label, "laptop");
    assert_eq!(bound[0].peer_id, relay.peer_id());
    assert!(bound[0].revoked_at.is_none());
    let linked = audits(&served, "moneypenny.own_agent.linked");
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0].actor, "operator-007");
    assert_eq!(linked[0].resource.as_deref(), Some("config:assistant"));
    assert!(relay.stream_end().is_none(), "the stream stays open");

    // The same code does not bind a second key: the first use spent it.
    let mut other = Relay::new();
    other.dial(&served, &gateway, hello(&code, "second"));
    until("the second relay to be refused", || {
        other.stream_end().is_some()
    })
    .await;
    assert!(
        other.stream_end().unwrap().contains("Refused"),
        "{:?}",
        other.stream_end()
    );
    assert_eq!(links_of(&served, "operator-007").len(), 1);
    let refused = audits(&served, "moneypenny.own_agent.refused");
    assert_eq!(refused.len(), 1);
    assert!(refused[0].target.contains("unknown, used or expired code"));

    // Nothing reversible was stored of the code.
    for audit in served.registry.list_audit(500).unwrap() {
        assert!(!audit.target.contains(&code), "{audit:?}");
    }
    let stored = std::fs::read_to_string(
        served
            ._directory
            .path()
            .join("agent-links")
            .join(format!("{}.json", bound[0].link_id)),
    )
    .unwrap();
    assert!(!stored.contains(&code), "{stored}");

    relay.finished().await;
    other.finished().await;
}

#[tokio::test]
async fn a_key_the_code_bound_is_recognised_without_one() {
    let served = served(AssistantConfig::default()).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    let mut relay = Relay::new();
    relay.dial(&served, &gateway, hello(&code, "laptop"));
    until("the link to bind", || {
        !links_of(&served, "operator-007").is_empty()
    })
    .await;
    relay.finished().await;

    // It dials again with its key alone, and opens its stream with no code.
    let mut again = Relay::with(relay.identity.clone());
    again.dial(&served, &gateway, Some(Vec::new()));
    until("the link to be seen again", || {
        !audits(&served, "moneypenny.own_agent.connected").is_empty()
    })
    .await;
    assert!(again.stream_end().is_none(), "{:?}", again.stream_end());
    assert_eq!(links_of(&served, "operator-007").len(), 1);
    let link = &links_of(&served, "operator-007")[0];
    assert!(link.last_seen.is_some());
    again.finished().await;
    until("the disconnect to be audited", || {
        !audits(&served, "moneypenny.own_agent.disconnected").is_empty()
    })
    .await;
}

#[tokio::test]
async fn an_expired_code_is_refused() {
    let served = served(own_agent_config(json!({"code_ttl": 0.3}))).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    let mut relay = Relay::new();
    relay.dial(&served, &gateway, hello(&code, "late"));
    until("the late code to be refused", || {
        relay.stream_end().is_some()
    })
    .await;
    assert!(relay.stream_end().unwrap().contains("Refused"));
    assert!(links_of(&served, "operator-007").is_empty());
    let refused = audits(&served, "moneypenny.own_agent.refused");
    assert_eq!(refused.len(), 1);
    assert!(refused[0].target.contains("expired code"), "{refused:?}");
    relay.finished().await;
}

#[tokio::test]
async fn an_unknown_peer_without_a_code_is_refused() {
    let served = served(own_agent_config(json!({"hello_timeout": 1}))).await;
    let (_, gateway) = new_code(&served, &served.operator).await;

    // A stream with no code, and one with something that is not one.
    for metadata in [
        Vec::new(),
        b"not json".to_vec(),
        br#"{"label":"x"}"#.to_vec(),
    ] {
        let mut relay = Relay::new();
        relay.dial(&served, &gateway, Some(metadata));
        until("the stream to be refused", || {
            relay.stream_end().is_some() || relay.ended()
        })
        .await;
        if let Some(end) = relay.stream_end() {
            assert!(end.contains("Refused"), "{end}");
        }
        relay.finished().await;
    }

    // A key that opens nothing is closed when it has not said hello in time.
    let mut silent = Relay::new();
    silent.dial(&served, &gateway, None);
    until("the link to be up", || silent.up()).await;
    until("the silent link to be closed", || silent.ended()).await;
    assert!(
        served.registry.agent_links(None).unwrap().is_empty(),
        "no link was recorded for any of them"
    );
}

#[tokio::test]
async fn a_code_binds_nothing_for_a_person_who_lost_the_action_meanwhile() {
    let served = served(AssistantConfig::default()).await;
    let (code, gateway) = new_code(&served, &served.admin).await;
    // The person asked for it while they held the action; they lose it before the relay uses it.
    served
        .denied
        .lock()
        .unwrap()
        .push("assistant.own_agent@admin-007".to_owned());
    let mut relay = Relay::new();
    relay.dial(&served, &gateway, hello(&code, "late"));
    until("the code to be refused", || relay.stream_end().is_some()).await;
    assert!(relay.stream_end().unwrap().contains("Refused"));
    assert!(served.registry.agent_links(None).unwrap().is_empty());
    let refused = audits(&served, "moneypenny.own_agent.refused");
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].actor, "admin-007");
    assert!(refused[0].target.contains("no longer holds"), "{refused:?}");
    relay.finished().await;
}

#[tokio::test]
async fn a_revoked_link_is_closed_and_its_tokens_withdrawn() {
    let served = served(AssistantConfig::default()).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    let mut relay = Relay::new();
    relay.dial(&served, &gateway, hello(&code, "laptop"));
    until("the link to bind", || {
        !links_of(&served, "operator-007").is_empty()
    })
    .await;
    let link = links_of(&served, "operator-007")[0].clone();
    // A tool token of an agent on this link, as the conversation will give one, and one of a
    // Station's harness, which a revoke leaves alone.
    {
        let mut desk = served.assistant.desk();
        for (token, station) in [
            ("t-link", format!("link:{}", link.link_id)),
            ("t-pool", "hq".to_owned()),
        ] {
            desk.tokens.insert(
                digest(token),
                Grant {
                    conversation_id: "c1".to_owned(),
                    person_id: "operator-007".to_owned(),
                    station,
                    expires_at: now() + 600.0,
                },
            );
        }
    }

    // Another person may not revoke it, and does not learn that it exists.
    let theirs = reqwest::Client::new()
        .delete(format!(
            "{}/v1/user/assistant/agent-links/{}",
            served.base, link.link_id
        ))
        .bearer_auth(&served.viewer)
        .send()
        .await
        .unwrap();
    assert_eq!(theirs.status(), 404);
    assert!(!relay.ended());

    let revoked = reqwest::Client::new()
        .delete(format!(
            "{}/v1/user/assistant/agent-links/{}",
            served.base, link.link_id
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert_eq!(revoked.status(), 200);
    let body: Value = revoked.json().await.unwrap();
    assert_eq!(body["tokens_withdrawn"], 1, "{body}");
    // Withdrawn before the answer came back, and the other harness's token stands.
    {
        let desk = served.assistant.desk();
        assert!(!desk.tokens.contains_key(&digest("t-link")));
        assert!(desk.tokens.contains_key(&digest("t-pool")));
    }
    assert!(links_of(&served, "operator-007")[0].revoked_at.is_some());
    until("the link to close", || relay.ended()).await;
    assert_eq!(audits(&served, "moneypenny.own_agent.revoked").len(), 1);
    relay.finished().await;

    // Its key no longer admits it: it may only present a code again.
    let mut again = Relay::with(relay.identity.clone());
    again.dial(&served, &gateway, Some(Vec::new()));
    until("the revoked key to be refused", || {
        again.stream_end().is_some() || again.ended()
    })
    .await;
    assert!(
        audits(&served, "moneypenny.own_agent.connected").is_empty(),
        "a revoked key is not connected"
    );
    again.finished().await;
}

#[tokio::test]
async fn a_person_who_loses_the_action_is_refused_on_the_next_connect() {
    let served = served(AssistantConfig::default()).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    let mut relay = Relay::new();
    relay.dial(&served, &gateway, hello(&code, "laptop"));
    until("the link to bind", || {
        !links_of(&served, "operator-007").is_empty()
    })
    .await;
    relay.finished().await;

    served
        .denied
        .lock()
        .unwrap()
        .push("assistant.own_agent@operator-007".to_owned());
    let mut again = Relay::with(relay.identity.clone());
    again.dial(&served, &gateway, Some(Vec::new()));
    until("the connect to be refused", || {
        !audits(&served, "moneypenny.own_agent.refused").is_empty()
    })
    .await;
    until("the link to close", || again.ended()).await;
    assert!(
        audits(&served, "moneypenny.own_agent.connected").is_empty(),
        "the person no longer holds the action"
    );
    assert_eq!(
        ask(&served, &served.operator).await.status(),
        403,
        "and asks for no code"
    );
    again.finished().await;

    // The action back, the same key is admitted again without a code.
    served.denied.lock().unwrap().clear();
    let mut back = Relay::with(relay.identity.clone());
    back.dial(&served, &gateway, Some(Vec::new()));
    until("the key to connect", || {
        !audits(&served, "moneypenny.own_agent.connected").is_empty()
    })
    .await;
    back.finished().await;

    // Lose it again: cutting off needs no action, so they still see their link and revoke it.
    served
        .denied
        .lock()
        .unwrap()
        .push("assistant.own_agent@operator-007".to_owned());
    // Cutting off needs no action: they still see their link and revoke it.
    let listed: Value = reqwest::Client::new()
        .get(format!("{}/v1/user/assistant/agent-links", served.base))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed["links"][0]["peer_id"], relay.peer_id());
    let link = links_of(&served, "operator-007")[0].link_id.clone();
    let cut = reqwest::Client::new()
        .delete(format!(
            "{}/v1/user/assistant/agent-links/{link}",
            served.base
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert_eq!(cut.status(), 200);
    assert!(links_of(&served, "operator-007")[0].revoked());
}

#[tokio::test]
async fn the_routes_are_refused_without_the_action() {
    let served = served(AssistantConfig::default()).await;
    let client = reqwest::Client::new();
    let links = format!("{}/v1/user/assistant/agent-links", served.base);
    // The viewer is signed in and holds no `assistant.own_agent`: linking is refused, cutting off
    // and looking at their own is not.
    assert_eq!(ask(&served, &served.viewer).await.status(), 403);
    assert_eq!(
        client
            .post(format!("{links}/anything/confirm"))
            .bearer_auth(&served.viewer)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let theirs: Value = client
        .get(&links)
        .bearer_auth(&served.viewer)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(theirs["links"], json!([]));
    assert_eq!(
        client
            .delete(format!("{links}/anything"))
            .bearer_auth(&served.viewer)
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    // Nobody signed in is refused outright.
    assert_eq!(client.post(&links).send().await.unwrap().status(), 401);
    assert_eq!(client.get(&links).send().await.unwrap().status(), 401);
    assert!(audits(&served, "moneypenny.own_agent.code_created").is_empty());
    // The person who holds it is served.
    assert_eq!(
        client
            .get(&links)
            .bearer_auth(&served.operator)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
}

#[tokio::test]
async fn past_links_per_person_the_code_is_refused_naming_the_setting() {
    let served = served(own_agent_config(json!({"links_per_person": 1}))).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    let mut relay = Relay::new();
    relay.dial(&served, &gateway, hello(&code, "laptop"));
    until("the link to bind", || {
        !links_of(&served, "operator-007").is_empty()
    })
    .await;
    let answered = ask(&served, &served.operator).await;
    assert_eq!(answered.status(), 409);
    let text = answered.text().await.unwrap();
    assert!(text.contains("links_per_person"), "{text}");

    // Revoking frees the place.
    let link = links_of(&served, "operator-007")[0].link_id.clone();
    let revoked = reqwest::Client::new()
        .delete(format!(
            "{}/v1/user/assistant/agent-links/{link}",
            served.base
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert_eq!(revoked.status(), 200);
    assert_eq!(ask(&served, &served.operator).await.status(), 200);
    relay.finished().await;
}

/// `url` of a route of the gateway at `served`.
pub(super) fn route(served: &Served, path: &str) -> String {
    format!("{}{path}", served.base)
}

/// A person's link record by its peer, once bound.
pub(super) async fn bound_link(
    served: &Served,
    relay: &Relay,
    person: &str,
) -> ai6::AgentLinkRecord {
    until("the link to bind", || {
        links_of(served, person)
            .iter()
            .any(|link| link.peer_id == relay.peer_id())
    })
    .await;
    links_of(served, person)
        .into_iter()
        .find(|link| link.peer_id == relay.peer_id())
        .unwrap()
}

#[tokio::test]
async fn eight_idle_sockets_from_one_address_do_not_stop_a_linked_relay() {
    let served = served(AssistantConfig::default()).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    let mut relay = Relay::new();
    relay.dial(&served, &gateway, hello(&code, "laptop"));
    bound_link(&served, &relay, "operator-007").await;
    relay.finished().await;

    // Eight sockets that open and say nothing, as many as the places for keys without a link.
    let url = format!(
        "{}/v1/assistant/agent-link",
        served.base.replacen("http", "ws", 1)
    );
    let mut idle = Vec::new();
    for _ in 0..8 {
        idle.push(tokio_tungstenite::connect_async(url.clone()).await.unwrap());
    }
    let mut again = Relay::with(relay.identity.clone());
    again.dial(&served, &gateway, Some(Vec::new()));
    until("the linked relay to connect", || {
        !audits(&served, "moneypenny.own_agent.connected").is_empty()
    })
    .await;
    assert!(again.stream_end().is_none());
    again.finished().await;
    drop(idle);
}

#[tokio::test]
async fn a_second_connection_for_a_link_replaces_the_first() {
    let served = served(AssistantConfig::default()).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    let mut first = Relay::new();
    first.dial(&served, &gateway, hello(&code, "laptop"));
    bound_link(&served, &first, "operator-007").await;
    until("the first to be up", || first.up()).await;

    let mut second = Relay::with(first.identity.clone());
    second.dial(&served, &gateway, Some(Vec::new()));
    until("the first to be replaced", || first.ended()).await;
    until("the second to be recognised", || {
        !audits(&served, "moneypenny.own_agent.connected").is_empty()
    })
    .await;
    assert!(!second.ended(), "the newer connection stands");
    assert_eq!(links_of(&served, "operator-007").len(), 1);
    first.finished().await;
    second.finished().await;
}

#[tokio::test]
async fn the_person_cap_refuses_a_live_connection_past_it() {
    let served = served(own_agent_config(json!({"connections_per_person": 1}))).await;
    let (first_code, gateway) = new_code(&served, &served.operator).await;
    let mut first = Relay::new();
    first.dial(&served, &gateway, hello(&first_code, "laptop"));
    bound_link(&served, &first, "operator-007").await;

    let (second_code, _) = new_code(&served, &served.operator).await;
    let mut second = Relay::new();
    second.dial(&served, &gateway, hello(&second_code, "desktop"));
    until("the second to be refused", || second.ended()).await;
    assert!(!first.ended(), "the first link is untouched");
    let refused = audits(&served, "moneypenny.own_agent.refused");
    assert!(
        refused
            .iter()
            .any(|record| record.target.contains("connections_per_person")),
        "{refused:?}"
    );
    first.finished().await;
    second.finished().await;
}

#[tokio::test]
async fn twenty_wrong_codes_from_one_address_write_at_most_two_audit_records() {
    let served = served(AssistantConfig::default()).await;
    let (_, gateway) = new_code(&served, &served.operator).await;
    let mut first_refused = None;
    for attempt in 0..20 {
        let mut relay = Relay::new();
        relay.dial(&served, &gateway, hello(&format!("wrong-{attempt}"), "x"));
        until("the attempt to end", || relay.ended()).await;
        if attempt == 0 {
            // A refused connection is closed, not left open.
            first_refused = relay.stream_end();
        }
        relay.finished().await;
    }
    assert!(first_refused.unwrap().contains("Refused"));
    let refused = audits(&served, "moneypenny.own_agent.refused");
    assert!(
        refused.len() <= 2,
        "{} records for twenty wrong codes: {refused:?}",
        refused.len()
    );
    assert!(!refused.is_empty(), "the first is audited");
    assert!(served.registry.agent_links(None).unwrap().is_empty());
}

#[tokio::test]
async fn a_new_link_is_pending_until_the_person_confirms_it() {
    let served = served(AssistantConfig::default()).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    let mut relay = Relay::new();
    relay.dial(&served, &gateway, hello(&code, "laptop"));
    let link = bound_link(&served, &relay, "operator-007").await;
    assert!(link.pending());
    let client = reqwest::Client::new();
    let listed: Value = client
        .get(route(&served, "/v1/user/assistant/agent-links"))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // The page and the API show the peer ID to check against what the relay printed.
    assert_eq!(listed["links"][0]["peer_id"], relay.peer_id());
    assert_eq!(listed["links"][0]["pending"], true);

    let confirm = format!("/v1/user/assistant/agent-links/{}/confirm", link.link_id);
    let other = client
        .post(route(&served, &confirm))
        .bearer_auth(&served.admin)
        .send()
        .await
        .unwrap();
    assert_eq!(other.status(), 404, "another person's link");
    assert!(
        links_of(&served, "operator-007")[0].pending(),
        "nothing was confirmed"
    );
    let mine = client
        .post(route(&served, &confirm))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert_eq!(mine.status(), 200);
    let body: Value = mine.json().await.unwrap();
    assert_eq!(body["pending"], false);
    assert!(!links_of(&served, "operator-007")[0].pending());
    assert_eq!(audits(&served, "moneypenny.own_agent.confirmed").len(), 1);

    // A revoked link is not confirmed.
    client
        .delete(route(
            &served,
            &format!("/v1/user/assistant/agent-links/{}", link.link_id),
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    let late = client
        .post(route(&served, &confirm))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert_eq!(late.status(), 409);
    relay.finished().await;
}

#[tokio::test]
async fn a_revoke_stands_when_its_audit_cannot_be_written() {
    let served = served(AssistantConfig::default()).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    let mut relay = Relay::new();
    relay.dial(&served, &gateway, hello(&code, "laptop"));
    let link = bound_link(&served, &relay, "operator-007").await;
    until("the link to be up", || relay.up()).await;
    // Nothing can be audited from here on: a file stands where the audit directory was.
    let audit_dir = served._directory.path().join("audit");
    let moved = served._directory.path().join("audit-moved");
    std::fs::rename(&audit_dir, &moved).unwrap();
    std::fs::write(&audit_dir, "not a directory").unwrap();

    let revoked = reqwest::Client::new()
        .delete(route(
            &served,
            &format!("/v1/user/assistant/agent-links/{}", link.link_id),
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert_eq!(revoked.status(), 200, "the revoke is not undone by it");
    let body: Value = revoked.json().await.unwrap();
    assert_eq!(body["audited"], false, "and says so");
    assert!(links_of(&served, "operator-007")[0].revoked());
    until("the link to close", || relay.ended()).await;
    std::fs::remove_file(&audit_dir).unwrap();
    std::fs::rename(&moved, &audit_dir).unwrap();
    relay.finished().await;
}

#[tokio::test]
async fn an_account_manager_lists_and_revokes_another_persons_links() {
    let served = served(AssistantConfig::default()).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    let mut relay = Relay::new();
    relay.dial(&served, &gateway, hello(&code, "laptop"));
    let link = bound_link(&served, &relay, "operator-007").await;
    until("the link to be up", || relay.up()).await;
    let client = reqwest::Client::new();
    let others = route(
        &served,
        "/v1/user/assistant/agent-links?person_id=operator-007",
    );
    // The operator manages no accounts, so another person's links are not theirs to list.
    let refused = client
        .get(route(
            &served,
            "/v1/user/assistant/agent-links?person_id=admin-007",
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), 403);
    let seen: Value = client
        .get(&others)
        .bearer_auth(&served.admin)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(seen["links"][0]["link_id"], link.link_id);
    let all: Value = client
        .get(route(&served, "/v1/user/assistant/agent-links?all=true"))
        .bearer_auth(&served.admin)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(all["links"].as_array().unwrap().len(), 1);
    assert_eq!(audits(&served, "moneypenny.own_agent.listed").len(), 2);

    let revoked = client
        .delete(route(
            &served,
            &format!("/v1/user/assistant/agent-links/{}", link.link_id),
        ))
        .bearer_auth(&served.admin)
        .send()
        .await
        .unwrap();
    assert_eq!(revoked.status(), 200);
    until("the link to close", || relay.ended()).await;
    let record = audits(&served, "moneypenny.own_agent.revoked");
    assert_eq!(record.len(), 1);
    assert_eq!(record[0].actor, "admin-007");
    assert!(record[0].target.contains("of operator-007"));
    relay.finished().await;
}

#[tokio::test]
async fn a_code_asked_on_one_gateway_binds_on_another_and_a_revoke_reaches_it() {
    let served = served(AssistantConfig::default()).await;
    let (other, serving) = serve_gateway(
        &served.registry,
        &served.pages_dir,
        &served.denied,
        &served.setup,
    )
    .await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    // The key is shared by path, so the second gateway is the same peer to the relay.
    let mut relay = Relay::new();
    relay.dial_at(&serving.base, &gateway, hello(&code, "laptop"));
    let link = bound_link(&served, &relay, "operator-007").await;
    until("the link to be up", || relay.up()).await;
    assert_eq!(
        audits(&served, "moneypenny.own_agent.linked").len(),
        1,
        "bound once, by the gateway the relay dialed"
    );

    // Revoked on the first gateway, which holds none of the connection: the second sees it.
    let revoked = reqwest::Client::new()
        .delete(route(
            &served,
            &format!("/v1/user/assistant/agent-links/{}", link.link_id),
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert_eq!(revoked.status(), 200);
    until("the other gateway to close the link", || relay.ended()).await;
    relay.finished().await;
    serving.server.abort();
    drop(other);
}

#[tokio::test]
async fn a_key_without_a_link_has_hello_timeout_in_all_from_the_socket_opening() {
    let served = served(own_agent_config(
        json!({"hello_timeout": 2, "proof_timeout": 2}),
    ))
    .await;
    let (_, gateway) = new_code(&served, &served.operator).await;
    // It connects, waits a second, proves, and then says nothing: two seconds in all, not two
    // seconds more after the proof.
    let mut slow = Relay::new();
    slow.delay = Duration::from_millis(1_000);
    let started = std::time::Instant::now();
    slow.dial(&served, &gateway, None);
    until("the idle key to be closed", || slow.ended()).await;
    let lived = started.elapsed();
    assert!(
        lived < Duration::from_millis(2_700),
        "closed after {lived:?}, past hello_timeout of 2 s from the socket opening"
    );
    slow.finished().await;
}

/// A roster that counts how often it is read.
struct Counting {
    inner: ai6::MemoryProvider,
    loads: std::sync::atomic::AtomicUsize,
}

impl ai6::ConfigProvider for Counting {
    fn load(&self, station: &str) -> Result<ai6::ConfigSnapshot, ai6::RosterError> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        self.inner.load(station)
    }
}

#[tokio::test]
async fn an_upgrade_is_counted_before_anything_is_read_from_the_roster() {
    let counting = Arc::new(Counting {
        inner: ai6::MemoryProvider::new(ai6::Roster::builder().build().unwrap()),
        loads: std::sync::atomic::AtomicUsize::new(0),
    });
    let served = served_with(
        own_agent_config(json!({"sockets_per_address": 1})),
        Some(counting.clone()),
    )
    .await;
    let url = format!(
        "{}/v1/assistant/agent-link",
        served.base.replacen("http", "ws", 1)
    );
    // The first holds the one place; the rest are turned away at the upgrade.
    let before = counting.loads.load(Ordering::SeqCst);
    let held = tokio_tungstenite::connect_async(url.clone()).await.unwrap();
    for _ in 0..5 {
        assert!(tokio_tungstenite::connect_async(url.clone()).await.is_err());
    }
    assert_eq!(
        counting.loads.load(Ordering::SeqCst),
        before,
        "six upgrades read the roster not at all"
    );
    drop(held);
}

#[tokio::test]
async fn wrong_codes_from_one_address_do_not_stop_a_linked_relay_from_it() {
    let served = served(AssistantConfig::default()).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    let mut relay = Relay::new();
    relay.dial(&served, &gateway, hello(&code, "laptop"));
    bound_link(&served, &relay, "operator-007").await;
    relay.finished().await;

    // Guesses from this address until it is held off: the sixth is past the gateway's count.
    for attempt in 0..8 {
        let mut guesser = Relay::new();
        guesser.dial(&served, &gateway, hello(&format!("wrong-{attempt}"), "x"));
        until("the guess to end", || guesser.ended()).await;
        guesser.finished().await;
    }
    // A key without a link is not heard from a held-off address, whatever its code.
    let (good, _) = new_code(&served, &served.operator).await;
    let mut stranger = Relay::new();
    stranger.dial(&served, &gateway, hello(&good, "stranger"));
    until("the held-off stranger to be closed", || stranger.ended()).await;
    assert_eq!(
        links_of(&served, "operator-007").len(),
        1,
        "no link was made"
    );
    stranger.finished().await;

    // The linked relay, from the same address, is.
    let mut again = Relay::with(relay.identity.clone());
    again.dial(&served, &gateway, Some(Vec::new()));
    until("the linked relay to connect", || {
        !audits(&served, "moneypenny.own_agent.connected").is_empty()
    })
    .await;
    assert!(again.stream_end().is_none());
    assert!(!again.ended());
    again.finished().await;
}

#[tokio::test]
async fn the_ceiling_on_sockets_in_proof_is_enforced() {
    let served = served(own_agent_config(json!({"sockets": 2}))).await;
    let url = format!(
        "{}/v1/assistant/agent-link",
        served.base.replacen("http", "ws", 1)
    );
    let first = tokio_tungstenite::connect_async(url.clone()).await.unwrap();
    let second = tokio_tungstenite::connect_async(url.clone()).await.unwrap();
    // The per-address count is 32 and holds nothing back here: the ceiling in all does.
    assert!(tokio_tungstenite::connect_async(url.clone()).await.is_err());
    drop(first);
    drop(second);
    // Sockets that ended give their places back.
    let mut freed = false;
    for _ in 0..250 {
        if tokio_tungstenite::connect_async(url.clone()).await.is_ok() {
            freed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert!(freed, "a place was never given back");
}

#[tokio::test]
async fn the_accept_card_names_the_label_and_the_peer_id_to_compare() {
    let served = served(AssistantConfig::default()).await;
    served
        .registry
        .bind_agent_link(
            &ai6::AgentLinkRecord::new(
                "link-1",
                "operator-007",
                "the office laptop",
                "sha256:abc123",
                now(),
            ),
            ai6::Limit::at(4),
        )
        .unwrap();
    let (mut app, job) = accepted(&served, &served.operator, "Accept my new link.").await;
    let proposed = call_tool(
        &served,
        &job.mcp_token,
        "propose_agent_link_accept",
        json!({"link_id": "link-1"}),
    )
    .await;
    assert_eq!(proposed["isError"], false, "{proposed}");
    let frames = finish(&served, &mut app, &job).await;
    let proposal = proposal_of(&frames);
    assert_eq!(
        proposal["request"]["path"],
        "/v1/user/assistant/agent-links/link-1/confirm"
    );
    let summary = proposal["summary"].as_str().unwrap();
    assert!(summary.contains("sha256:abc123"), "{summary}");
    assert!(summary.contains("the office laptop"), "{summary}");
    assert!(
        summary.contains("compare it with the peer ID the relay printed"),
        "{summary}"
    );
    // Nothing is confirmed until the person confirms the card.
    assert!(
        served
            .registry
            .agent_link("link-1")
            .unwrap()
            .unwrap()
            .pending()
    );

    // A link that is not pending, or not theirs, gets no card.
    served.registry.confirm_agent_link("link-1", now()).unwrap();
    let again = call_tool(
        &served,
        &job.mcp_token,
        "propose_agent_link_accept",
        json!({"link_id": "link-1"}),
    )
    .await;
    assert_eq!(again["isError"], true, "{again}");
}

#[tokio::test]
async fn a_pending_links_connection_is_given_no_tools_or_mcp_token() {
    let served = served(AssistantConfig::default()).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    let mut relay = Relay::new();
    relay.dial(&served, &gateway, hello(&code, "laptop"));
    let link = bound_link(&served, &relay, "operator-007").await;
    assert!(link.pending() && !link.may_use_tools());
    until("the link to be up", || relay.up()).await;
    let client = reqwest::Client::new();
    let list = || async {
        let listed: Value = client
            .get(route(&served, "/v1/user/assistant/agent-links"))
            .bearer_auth(&served.operator)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        listed["links"][0].clone()
    };
    let listed = list().await;
    assert_eq!(listed["connected"], true);
    assert_eq!(
        listed["tools"], false,
        "a pending link holds no tools: {listed}"
    );
    let granted = |served: &Served| {
        served
            .assistant
            .desk()
            .tokens
            .values()
            .filter(|grant| grant.station == format!("link:{}", link.link_id))
            .count()
    };
    assert_eq!(granted(&served), 0, "and no MCP token");

    // The same key connecting again before it is confirmed is a known key with a link, and is
    // still given nothing.
    let mut again = Relay::with(relay.identity.clone());
    again.dial(&served, &gateway, Some(Vec::new()));
    until("the pending key to be recognised", || {
        !audits(&served, "moneypenny.own_agent.connected").is_empty()
    })
    .await;
    until("the first connection to be replaced", || relay.ended()).await;
    let listed = list().await;
    assert_eq!(listed["connected"], true, "{listed}");
    assert_eq!(listed["tools"], false, "{listed}");
    assert_eq!(granted(&served), 0);
    again.finished().await;

    // Confirmed, a connection that opens its stream afterwards may be given them.
    let confirm = client
        .post(route(
            &served,
            &format!("/v1/user/assistant/agent-links/{}/confirm", link.link_id),
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert_eq!(confirm.status(), 200);
    let mut next = Relay::with(relay.identity.clone());
    next.dial(&served, &gateway, Some(Vec::new()));
    let mut given = false;
    for _ in 0..250 {
        if list().await["tools"] == true {
            given = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert!(given, "the confirmed link was never given tools");
    relay.finished().await;
    next.finished().await;
}

#[tokio::test]
async fn confirming_a_live_pending_link_closes_it_so_it_reconnects_and_attaches() {
    let served = served(AssistantConfig::default()).await;
    let links = served.gateway.agent_links.clone().unwrap();
    let (code, gateway) = new_code(&served, &served.operator).await;
    let mut relay = Relay::new();
    relay.dial(&served, &gateway, hello(&code, "laptop"));
    let link = bound_link(&served, &relay, "operator-007").await;
    until("the pending link to be up", || relay.up()).await;
    assert!(
        links.attach(&link.link_id).is_err(),
        "a pending link cannot be attached"
    );

    // Confirming while connected closes the pending connection so the relay redials.
    let confirm = reqwest::Client::new()
        .post(route(
            &served,
            &format!("/v1/user/assistant/agent-links/{}/confirm", link.link_id),
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert_eq!(confirm.status(), 200);
    until("the live pending connection to close on confirm", || {
        relay.ended()
    })
    .await;
    relay.finished().await;

    // The relay redials and now attaches and carries JSON-RPC messages on `acp/1`.
    let mut confirmed = Relay::with(relay.identity.clone());
    confirmed.echo = true;
    confirmed.dial(&served, &gateway, Some(Vec::new()));
    until("the redialed link to have tools", || {
        links.tools(&link.link_id)
    })
    .await;
    let lines = links
        .attach(&link.link_id)
        .expect("confirmed link attaches")
        .into_lines();
    let answer: serde_json::Value = agent_client_protocol::Client
        .builder()
        .connect_with(lines, async |cx| {
            let msg = agent_client_protocol::UntypedMessage::new("ping", json!({}))?;
            cx.send_request(msg).block_task().await
        })
        .await
        .unwrap();
    assert_eq!(answer["echo"], "ping");

    confirmed.finished().await;
    until("the link to disconnect", || !links.connected(&link.link_id)).await;
    assert!(
        links.attach(&link.link_id).is_err(),
        "a closed link cannot be attached"
    );
}

#[tokio::test]
async fn a_pending_link_that_lapsed_is_not_confirmed() {
    let served = served(AssistantConfig::default()).await;
    // Made two days ago: past `pending_ttl`, though no bind has removed it yet.
    let stale = ai6::AgentLinkRecord::new(
        "stale-1",
        "operator-007",
        "laptop",
        "sha256:aa",
        now() - 2.0 * 86_400.0,
    );
    served
        .registry
        .bind_agent_link(&stale, ai6::Limit::at(4))
        .unwrap();
    let late = reqwest::Client::new()
        .post(route(
            &served,
            "/v1/user/assistant/agent-links/stale-1/confirm",
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert_eq!(late.status(), 409);
    assert!(links_of(&served, "operator-007")[0].pending());
    assert!(audits(&served, "moneypenny.own_agent.confirmed").is_empty());
}

#[tokio::test]
async fn a_key_that_proves_and_opens_no_stream_is_closed_soon_and_counted_a_refusal() {
    // `hello_timeout` stays 30 seconds: the short window is `code_timeout`, from the proof.
    let served = served(own_agent_config(json!({"code_timeout": 1}))).await;
    let (_code, gateway) = new_code(&served, &served.operator).await;
    let mut silent = Relay::new();
    let started = Instant::now();
    silent.dial(&served, &gateway, None);
    until("the silent key to be closed", || silent.ended()).await;
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "closed by its own short window, not hello_timeout: {:?}",
        started.elapsed()
    );
    assert!(
        !audits(&served, "moneypenny.own_agent.refused").is_empty(),
        "closing it for presenting nothing is a refusal from its address"
    );
    silent.finished().await;
}

#[tokio::test]
async fn a_key_closed_late_is_counted_a_refusal_against_its_address() {
    // Past `hello_timeout` itself, the way a key that never opened a stream was closed before.
    let served = served(own_agent_config(
        json!({"hello_timeout": 1, "code_timeout": 20}),
    ))
    .await;
    let (_code, gateway) = new_code(&served, &served.operator).await;
    let mut silent = Relay::new();
    silent.dial(&served, &gateway, None);
    until("the silent key to be closed", || silent.ended()).await;
    assert!(!audits(&served, "moneypenny.own_agent.refused").is_empty());
    silent.finished().await;
}
