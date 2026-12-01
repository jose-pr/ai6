//! The gateway's end of the link against the real relay: `ai6 theater dial` around the scripted
//! ACP agent binds with a code, is confirmed, speaks ACP through the gateway's attachment and
//! dials again with its key alone after its socket is cut.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use super::links::{links_of, new_code, route, until};
use super::*;

const WAIT: Duration = Duration::from_secs(15);

/// A binary of the workspace, built once with Cargo (which finds the target directory this test
/// runs from) and looked for beside the test binary.
fn built(package: &str, bin: &str, features: &[&str]) -> PathBuf {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = Command::new(cargo);
    build.args(["build", "-p", package, "--bin", bin]);
    if !features.is_empty() {
        build.args(["--features", &features.join(",")]);
    }
    let status = build
        .status()
        .unwrap_or_else(|error| panic!("building {bin} could not start: {error}"));
    assert!(status.success(), "building {bin} failed");
    let name = format!("{bin}{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .skip(1)
        .take(3)
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("{name} is not beside the test binary"))
}

/// Stops the relay however the test ends.
struct Running(Child, PathBuf);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        if std::thread::panicking() {
            let log = std::fs::read_to_string(&self.1).unwrap_or_default();
            eprintln!("relay log:\n{log}");
        }
        let _ = self.0.wait();
    }
}

/// Sends one request over the attachment and returns the agent's answer and the text of any
/// message chunk that came before it.
async fn speak(
    attached: &mut crate::moneypenny::links::Attachment,
    id: u64,
    method: &str,
    params: Value,
) -> (Value, String) {
    let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    assert!(attached.send(request.to_string()));
    let mut text = String::new();
    loop {
        let line = tokio::time::timeout(WAIT, attached.receive())
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| panic!("no answer to {method}"));
        let message: Value = serde_json::from_str(&line).unwrap();
        if message["id"] == id {
            return (message, text);
        }
        if let Some(chunk) = message["params"]["update"]["content"]["text"].as_str() {
            text.push_str(chunk);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_real_relay_binds_is_confirmed_speaks_acp_and_dials_again_with_its_key() {
    let ai6 = built("ai6", "ai6", &["cli"]);
    let agent = built("ai6-agent-acp", "ai6-acp-fake-agent", &[]);
    let served = served(AssistantConfig::default()).await;
    let (code, gateway) = new_code(&served, &served.operator).await;
    let keys = tempfile::tempdir().unwrap();
    let code_file = keys.path().join("code");
    std::fs::write(&code_file, format!("{code}\n")).unwrap();
    let url = format!(
        "{}/v1/assistant/agent-link",
        served.base.replacen("http", "ws", 1)
    );
    let relay = Running(
        Command::new(&ai6)
            .args(["theater", "dial", "--url", &url])
            .args(["--peer", &gateway])
            .arg("--identity")
            .arg(keys.path().join("relay-key"))
            .arg("--code-file")
            .arg(&code_file)
            .args(["--label", "the laptop", "--backoff-start-seconds", "1"])
            .arg("--")
            .arg(&agent)
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(keys.path().join("relay.log")).unwrap())
            .spawn()
            .unwrap(),
        keys.path().join("relay.log"),
    );

    // The code binds the relay's key to the person, pending.
    until("the relay to bind", || {
        !links_of(&served, "operator-007").is_empty()
    })
    .await;
    let link = links_of(&served, "operator-007").remove(0);
    assert_eq!(link.label, "the laptop");
    assert!(link.pending());
    until("the link to be connected", || {
        served
            .gateway
            .agent_links
            .as_ref()
            .unwrap()
            .connected(&link.link_id)
    })
    .await;
    let links = served.gateway.agent_links.clone().unwrap();
    assert!(
        links.attach(&link.link_id).is_err(),
        "a pending link's stream is not attached"
    );

    // Once the person confirms it, the connection that opens its stream afterwards is given the
    // stream: the relay dials again with its key and no code.
    let confirmed = reqwest::Client::new()
        .post(route(
            &served,
            &format!("/v1/user/assistant/agent-links/{}/confirm", link.link_id),
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert_eq!(confirmed.status(), 200);
    assert!(links.close_link(&link.link_id));
    let mut attached = None;
    until("the relay to dial again and be attached", || {
        attached = links.attach(&link.link_id).ok();
        attached.is_some()
    })
    .await;
    let mut first = attached.take().unwrap();

    let (initialized, _) = speak(&mut first, 1, "initialize", json!({"protocolVersion": 1})).await;
    assert_eq!(initialized["result"]["protocolVersion"], 1, "{initialized}");
    let (session, _) = speak(
        &mut first,
        2,
        "session/new",
        json!({"cwd": "/work", "mcpServers": []}),
    )
    .await;
    assert_eq!(session["result"]["sessionId"], "fake-1", "{session}");
    let (answer, text) = speak(
        &mut first,
        3,
        "session/prompt",
        json!({"sessionId": "fake-1", "prompt": [{"type": "text", "text": "hello"}]}),
    )
    .await;
    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");
    assert!(text.contains("prompt:hello"), "{text}");

    // The socket is cut; the relay, which holds the agent still, comes back by its stored key
    // alone: no second link, no code, and the same agent answers.
    let connected = audits(&served, "moneypenny.own_agent.connected").len();
    assert!(links.close_link(&link.link_id));
    until("the first attachment to end", || first.ended()).await;
    until("the relay to dial again and be attached", || {
        attached = links.attach(&link.link_id).ok();
        attached.is_some()
    })
    .await;
    let mut second = attached.take().unwrap();
    let (answer, text) = speak(
        &mut second,
        4,
        "session/prompt",
        json!({"sessionId": "fake-1", "prompt": [{"type": "text", "text": "again"}]}),
    )
    .await;
    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");
    assert!(text.contains("prompt:again"), "{text}");
    assert!(audits(&served, "moneypenny.own_agent.connected").len() > connected);
    assert_eq!(links_of(&served, "operator-007").len(), 1);
    assert_eq!(audits(&served, "moneypenny.own_agent.linked").len(), 1);
    assert!(audits(&served, "moneypenny.own_agent.refused").is_empty());
    drop(relay);
}
