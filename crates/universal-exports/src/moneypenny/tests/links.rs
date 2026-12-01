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

/// The `[assistant.own_agent]` table of the roster a test gateway reads, over the defaults.
fn own_agent_roster(table: Value) -> Arc<dyn ai6::ConfigProvider> {
    let limits: ai6::AssistantOwnAgentLimits = ai6::read_definition(&table).unwrap();
    let settings = ai6::AssistantSettings::new().with_own_agent(limits);
    Arc::new(ai6::MemoryProvider::new(
        ai6::Roster::builder().assistant(settings).build().unwrap(),
    ))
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
struct Relay {
    identity: Identity,
    seen: Arc<Seen>,
    thread: Option<tokio::task::JoinHandle<()>>,
}

impl Relay {
    /// A relay with a key of its own.
    fn new() -> Self {
        Self::with(Identity::generate(Method::DEFAULT).unwrap())
    }

    fn with(identity: Identity) -> Self {
        Self {
            identity,
            seen: Arc::default(),
            thread: None,
        }
    }

    fn peer_id(&self) -> String {
        self.identity.peer_id().to_string()
    }

    /// Dials the gateway of `served`, proves the relay's key against `gateway` (the gateway's
    /// own peer id) and opens `acp/1` with `metadata`, when there is some. The link is held until
    /// [`leave`](Self::leave) or the gateway ends it.
    fn dial(&mut self, served: &Served, gateway: &str, metadata: Option<Vec<u8>>) {
        let url = format!(
            "{}/v1/assistant/agent-link",
            served.base.replacen("http", "ws", 1)
        );
        let (identity, gateway, seen) =
            (self.identity.clone(), gateway.to_owned(), self.seen.clone());
        *seen.stream_ended.lock().unwrap() = None;
        seen.up.store(false, Ordering::SeqCst);
        seen.ended.store(false, Ordering::SeqCst);
        seen.leave.store(false, Ordering::SeqCst);
        self.thread = Some(tokio::task::spawn_blocking(move || {
            hold(&url, &identity, &gateway, metadata.as_deref(), &seen);
            seen.ended.store(true, Ordering::SeqCst);
        }));
    }

    fn leave(&self) {
        self.seen.leave.store(true, Ordering::SeqCst);
    }

    fn up(&self) -> bool {
        self.seen.up.load(Ordering::SeqCst)
    }

    fn ended(&self) -> bool {
        self.seen.ended.load(Ordering::SeqCst)
    }

    /// How the stream it opened ended, if it has.
    fn stream_end(&self) -> Option<String> {
        self.seen.stream_ended.lock().unwrap().clone()
    }

    async fn finished(&mut self) {
        self.leave();
        if let Some(thread) = self.thread.take() {
            thread.await.unwrap();
        }
    }
}

/// The relay's side of one link, on a blocking thread.
fn hold(url: &str, identity: &Identity, gateway: &str, metadata: Option<&[u8]>, seen: &Seen) {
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
    Mux::run(&sealed, Side::Dialed, limits, None, |mux| {
        seen.up.store(true, Ordering::SeqCst);
        let stream = metadata.map(|metadata| mux.open_with("acp/1", metadata).unwrap());
        while !seen.leave.load(Ordering::SeqCst) && matches!(mux.link_state(), LinkState::Up) {
            if let Some(end) = stream.as_ref().and_then(|stream| stream.end()) {
                *seen.stream_ended.lock().unwrap() = Some(format!("{end:?}"));
                // The link may go on with no stream; a test that wants it ended leaves.
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Some(end) = stream.as_ref().and_then(|stream| stream.end()) {
            seen.stream_ended
                .lock()
                .unwrap()
                .get_or_insert(format!("{end:?}"));
        }
    });
    sealed.close();
    channel.close();
}

/// Waits up to ten seconds for `condition`.
async fn until(what: &str, mut condition: impl FnMut() -> bool) {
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
async fn new_code(served: &Served, bearer: &str) -> (String, String) {
    let answered = ask(served, bearer).await;
    assert_eq!(answered.status(), 200);
    let body: Value = answered.json().await.unwrap();
    (
        body["code"].as_str().unwrap().to_owned(),
        body["gateway_peer_id"].as_str().unwrap().to_owned(),
    )
}

fn hello(code: &str, label: &str) -> Option<Vec<u8>> {
    Some(
        json!({"code": code, "label": label})
            .to_string()
            .into_bytes(),
    )
}

fn links_of(served: &Served, person: &str) -> Vec<ai6::AgentLinkRecord> {
    served.registry.agent_links(Some(person)).unwrap()
}

#[tokio::test]
async fn a_good_code_binds_a_peer_once() {
    let served = served(AssistantConfig::default()).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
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
    assert!(refused[0].target.contains("unknown or used code"));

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
    let served = served_with(
        AssistantConfig::default(),
        Some(own_agent_roster(json!({"code_ttl": 0.3}))),
    )
    .await;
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
    let served = served_with(
        AssistantConfig::default(),
        Some(own_agent_roster(json!({"hello_timeout": 1}))),
    )
    .await;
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
        .bearer_auth(&served.admin)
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
}

#[tokio::test]
async fn the_routes_are_refused_without_the_action() {
    let served = served(AssistantConfig::default()).await;
    let client = reqwest::Client::new();
    let links = format!("{}/v1/user/assistant/agent-links", served.base);
    // The viewer is signed in and holds no `assistant.own_agent`.
    assert_eq!(ask(&served, &served.viewer).await.status(), 403);
    assert_eq!(
        client
            .get(&links)
            .bearer_auth(&served.viewer)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .delete(format!("{links}/anything"))
            .bearer_auth(&served.viewer)
            .send()
            .await
            .unwrap()
            .status(),
        403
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
    let served = served_with(
        AssistantConfig::default(),
        Some(own_agent_roster(json!({"links_per_person": 1}))),
    )
    .await;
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
