//! Integration tests for Moneypenny conversations running over a person's linked own agent.

use ai6::AssistantLogStore as _;
use serde_json::{Value, json};

use super::super::*;
use super::links::{Relay, bound_link, hello, new_code, own_agent_config, route, until};
use super::{Served, Socket, WsMessage, audits, call_tool, mcp, receive, remember, said, served};

pub(super) async fn ws_send(socket: &mut Socket, frame: Value) {
    socket
        .send(WsMessage::Text(frame.to_string().into()))
        .await
        .unwrap();
}

pub(super) async fn setup_confirmed_agent(
    config: AssistantConfig,
    env: &[(&str, &str)],
) -> (Served, Relay, String) {
    setup_agent_with_roster(config, env, None).await
}

/// As [`setup_confirmed_agent`], over a gateway whose roster is `roster`.
pub(super) async fn setup_agent_with_roster(
    config: AssistantConfig,
    env: &[(&str, &str)],
    roster: Option<std::sync::Arc<dyn ai6::ConfigProvider>>,
) -> (Served, Relay, String) {
    tokio::task::spawn_blocking(super::links::fake_agent_bin)
        .await
        .unwrap();
    let served = super::served_with(config, roster).await;
    served
        .gateway
        .assistant()
        .unwrap()
        .set_mcp_origin(&served.base);
    let (code, gateway) = new_code(&served, &served.operator).await;
    let mut pending = Relay::new();
    pending.dial(&served, &gateway, hello(&code, "workstation"));
    let link = bound_link(&served, &pending, "operator-007").await;
    until("pending link connection to register", || {
        served
            .gateway
            .agent_links
            .as_ref()
            .unwrap()
            .connected(&link.link_id)
    })
    .await;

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
    pending.finished().await;

    let envs: Vec<(String, String)> = env
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let mut connected = Relay::with_fake_agent(pending.identity.clone(), envs);
    connected.dial(&served, &gateway, Some(Vec::new()));
    let links = served.gateway.agent_links.as_ref().unwrap();
    until("confirmed relay to have tools", || {
        links.tools(&link.link_id)
    })
    .await;
    (served, connected, link.link_id)
}

pub(super) async fn open_ws_with_hello(served: &Served, frame: Value) -> (Socket, Value) {
    let url = format!(
        "{}/v1/user/moneypenny",
        served.base.replacen("http", "ws", 1)
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    ws_send(&mut socket, frame).await;
    let first = receive(&mut socket).await;
    (socket, first)
}

async fn collect_until_idle(socket: &mut Socket) -> Vec<Value> {
    let mut frames = Vec::new();
    loop {
        let frame = receive(socket).await;
        let done = frame["type"] == "busy" && frame["busy"] == json!(false);
        frames.push(frame);
        if done {
            return frames;
        }
    }
}

fn joined_moneypenny_text(frames: &[Value]) -> String {
    let mut out = String::new();
    for frame in frames {
        if frame["type"] == "entry" && frame["entry"]["role"] == "moneypenny" {
            out.push_str(frame["entry"]["text"].as_str().unwrap_or_default());
        } else if frame["type"] == "append" {
            out.push_str(frame["text"].as_str().unwrap_or_default());
        }
    }
    out
}

#[tokio::test]
async fn own_agent_answers_with_no_station_and_uses_mcp_guide_and_memory() {
    let script = json!([
        {"tool": "board", "args": {}},
        {"tool": "access", "args": {}},
    ])
    .to_string();
    let (served, mut relay, link_id) =
        setup_confirmed_agent(AssistantConfig::default(), &[("FAKE_MCP_CALLS", &script)]).await;

    // File a memory report for operator-007 so starting memory reaches the opening session seed.
    let (mem_status, mem_entry) = remember(
        &served,
        reqwest::Method::POST,
        "",
        &served.operator,
        Some(json!({
            "scope": "person:operator-007",
            "kind": "memory",
            "title": "Deploy window",
            "summary": "staging deploy window is Friday 18:00 UTC",
            "text": "Remember: staging deploy window is Friday 18:00 UTC.",
        })),
    )
    .await;
    assert_eq!(mem_status, 201, "{mem_entry}");
    let mem_id = mem_entry["id"].as_str().unwrap_or_default().to_owned();

    let (mut socket, ready) = open_ws_with_hello(
        &served,
        json!({
            "type": "hello",
            "token": &served.operator,
            "runner": {"kind": "own_agent", "link_id": &link_id},
        }),
    )
    .await;
    assert_eq!(ready["type"], "ready");
    assert_eq!(ready["runner"]["kind"], "own_agent");
    assert_eq!(ready["runner"]["link_id"], link_id);

    // No Stations exist in this deployment; send a turn and verify response, guide context, memory & MCP.
    ws_send(
        &mut socket,
        json!({"type": "message", "text": "hello secret body marker"}),
    )
    .await;
    let frames = collect_until_idle(&mut socket).await;
    let reply = joined_moneypenny_text(&frames);
    assert!(
        reply.contains("prompt:"),
        "expected reply with prompt: {reply}"
    );
    assert!(
        reply.contains("hello secret body marker"),
        "expected user message in prompt: {reply}"
    );
    assert!(
        reply.contains("NEVER") || reply.contains("propose_"),
        "expected guide context in opening prompt: {reply}"
    );
    assert!(
        reply.contains("staging deploy window is Friday 18:00 UTC") || reply.contains(&mem_id),
        "expected starting memory summary in opening prompt: {reply}"
    );
    assert!(
        reply.contains("board=>"),
        "expected board MCP read to succeed as operator-007: {reply}"
    );
    assert!(
        reply.contains("access=>Refused:"),
        "expected unauthorized access MCP route to be refused as operator-007: {reply}"
    );

    // Audit records: connected + MCP calls (tool names, never message body).
    assert!(
        !audits(&served, "moneypenny.own_agent.connected").is_empty(),
        "expected connected audit record"
    );
    let mcp_audits = audits(&served, "moneypenny.own_agent.mcp");
    assert_eq!(
        mcp_audits.len(),
        2,
        "expected 2 MCP audit records: {mcp_audits:?}"
    );
    let joined_targets: String = mcp_audits
        .iter()
        .map(|a| a.target.as_str())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(joined_targets.contains("board"));
    assert!(joined_targets.contains("access"));
    assert!(
        !joined_targets.contains("hello secret body marker"),
        "MCP audit target must never record conversation body: {joined_targets}"
    );

    relay.finished().await;
    until("disconnect audit recorded", || {
        !audits(&served, "moneypenny.own_agent.disconnected").is_empty()
    })
    .await;
}

#[tokio::test]
async fn own_agent_writes_stay_proposals_under_every_permission_mode() {
    let script = json!([
        {
            "tool": "propose_mission",
            "args": {
                "operation_id": "G",
                "title": "Check staging",
                "prompt": "Run diagnostics.",
            }
        }
    ])
    .to_string();
    let (served, mut relay, link_id) =
        setup_confirmed_agent(AssistantConfig::default(), &[("FAKE_MCP_CALLS", &script)]).await;

    let (mut socket, _) = open_ws_with_hello(
        &served,
        json!({
            "type": "hello",
            "token": &served.operator,
            "runner": {"kind": "own_agent", "link_id": &link_id},
        }),
    )
    .await;

    for (idx, mode) in ["manual", "plan", "auto", "full_access"].iter().enumerate() {
        ws_send(&mut socket, json!({"type": "set_mode", "mode": mode})).await;
        let _ = receive(&mut socket).await; // permission_mode event
        ws_send(
            &mut socket,
            json!({"type": "message", "text": format!("propose turn {idx}")}),
        )
        .await;
        let frames = collect_until_idle(&mut socket).await;
        let proposal = frames
            .iter()
            .find(|f| f["type"] == "entry" && f["entry"]["role"] == "proposal")
            .expect("write tool must create a proposal entry under every permission mode");
        assert_eq!(proposal["entry"]["data"]["status"], "pending");
    }

    relay.finished().await;
}

#[tokio::test]
async fn own_agent_config_options_set_model_and_effort() {
    let (served, mut relay, link_id) = setup_confirmed_agent(
        AssistantConfig::default(),
        &[
            ("FAKE_OPTIONS", "1"),
            ("FAKE_MODES", "1"),
            ("FAKE_ECHO_SETTINGS", "1"),
        ],
    )
    .await;

    let (mut socket, ready) = open_ws_with_hello(
        &served,
        json!({
            "type": "hello",
            "token": &served.operator,
            "runner": {"kind": "own_agent", "link_id": &link_id},
        }),
    )
    .await;
    assert_eq!(ready["type"], "ready");

    // Warm attach broadcasts initial `agent_options` with model=fast and effort=low.
    let opts_frame = loop {
        let frame = receive(&mut socket).await;
        if frame["type"] == "agent_options" {
            break frame;
        }
    };
    assert_eq!(opts_frame["agent_options"]["model"], "fast");
    assert_eq!(opts_frame["agent_options"]["effort"], "low");

    ws_send(
        &mut socket,
        json!({"type": "set_config_option", "config_id": "model", "value": "deep"}),
    )
    .await;
    let updated_model = receive(&mut socket).await;
    assert_eq!(updated_model["type"], "agent_options");
    assert_eq!(updated_model["agent_options"]["model"], "deep");

    ws_send(
        &mut socket,
        json!({"type": "set_config_option", "config_id": "effort", "value": "high"}),
    )
    .await;
    let updated_effort = receive(&mut socket).await;
    assert_eq!(updated_effort["type"], "agent_options");
    assert_eq!(updated_effort["agent_options"]["effort"], "high");

    ws_send(
        &mut socket,
        json!({"type": "message", "text": "check settings"}),
    )
    .await;
    let frames = collect_until_idle(&mut socket).await;
    let reply = joined_moneypenny_text(&frames);
    assert!(
        reply.contains("model:deep") && reply.contains("effort:high"),
        "expected model:deep & effort:high echoed by agent: {reply}"
    );

    relay.finished().await;
}

#[tokio::test]
async fn own_agent_permission_modes_and_timeout() {
    // Part A: Manual allow, Plan read vs execute, Auto edit vs execute, FullAccess, and ACP set_mode.
    let (served, mut relay, link_id) = setup_confirmed_agent(
        own_agent_config(json!({"permission_timeout": 5})),
        &[
            ("FAKE_ASK", "execute"),
            ("FAKE_MODE_IDS", "manual,plan,auto,full_access"),
            ("FAKE_ECHO_SETTINGS", "1"),
        ],
    )
    .await;

    let (mut socket, _) = open_ws_with_hello(
        &served,
        json!({
            "type": "hello",
            "token": &served.operator,
            "runner": {"kind": "own_agent", "link_id": &link_id},
        }),
    )
    .await;

    // Default mode is Manual: `session/request_permission` creates a Permission card; allowing yields asked:yes.
    ws_send(
        &mut socket,
        json!({"type": "message", "text": "run manual"}),
    )
    .await;
    let perm_card = loop {
        let f = receive(&mut socket).await;
        if f["type"] == "entry" && f["entry"]["role"] == "permission" {
            break f;
        }
    };
    let req_id = perm_card["entry"]["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(perm_card["entry"]["data"]["status"], "pending");
    ws_send(
        &mut socket,
        json!({"type": "permission", "request": req_id, "allow": true}),
    )
    .await;
    let frames = collect_until_idle(&mut socket).await;
    assert!(
        joined_moneypenny_text(&frames).contains("asked:yes"),
        "manual allow must send allow_once option: {frames:?}"
    );

    // Plan mode refuses `execute` immediately with no permission card.
    ws_send(&mut socket, json!({"type": "set_mode", "mode": "plan"})).await;
    let mode_ev = loop {
        let f = receive(&mut socket).await;
        if f["type"] == "permission_mode" {
            break f;
        }
    };
    assert_eq!(mode_ev["permission_mode"], "plan");
    ws_send(&mut socket, json!({"type": "message", "text": "run plan"})).await;
    let plan_frames = collect_until_idle(&mut socket).await;
    assert!(
        !plan_frames
            .iter()
            .any(|f| f["type"] == "entry" && f["entry"]["role"] == "permission"),
        "plan mode must refuse execute without prompting"
    );
    let plan_reply = joined_moneypenny_text(&plan_frames);
    assert!(
        plan_reply.contains("asked:no") && plan_reply.contains("mode:plan"),
        "{plan_reply}"
    );

    // Auto mode prompts for `execute`.
    ws_send(&mut socket, json!({"type": "set_mode", "mode": "auto"})).await;
    let _ = loop {
        let f = receive(&mut socket).await;
        if f["type"] == "permission_mode" {
            break f;
        }
    };
    ws_send(
        &mut socket,
        json!({"type": "message", "text": "run auto exec"}),
    )
    .await;
    let auto_card = loop {
        let f = receive(&mut socket).await;
        if f["type"] == "entry" && f["entry"]["role"] == "permission" {
            break f;
        }
    };
    ws_send(
        &mut socket,
        json!({"type": "permission", "request": auto_card["entry"]["data"]["id"], "allow": false}),
    )
    .await;
    let auto_frames = collect_until_idle(&mut socket).await;
    assert!(joined_moneypenny_text(&auto_frames).contains("asked:no"));

    // FullAccess allows `execute` immediately with no permission card.
    ws_send(
        &mut socket,
        json!({"type": "set_mode", "mode": "full_access"}),
    )
    .await;
    let _ = loop {
        let f = receive(&mut socket).await;
        if f["type"] == "permission_mode" {
            break f;
        }
    };
    ws_send(&mut socket, json!({"type": "message", "text": "run full"})).await;
    let full_frames = collect_until_idle(&mut socket).await;
    assert!(
        !full_frames
            .iter()
            .any(|f| f["type"] == "entry" && f["entry"]["role"] == "permission")
    );
    let full_reply = joined_moneypenny_text(&full_frames);
    assert!(
        full_reply.contains("asked:yes") && full_reply.contains("mode:full_access"),
        "{full_reply}"
    );
    relay.finished().await;

    // Part B: Manual permission timeout refuses at `permission_timeout`.
    let (served_to, mut relay_to, link_to) = setup_confirmed_agent(
        own_agent_config(json!({"permission_timeout": 0.2})),
        &[("FAKE_ASK", "execute")],
    )
    .await;
    let (mut sock_to, _) = open_ws_with_hello(
        &served_to,
        json!({
            "type": "hello",
            "token": &served_to.operator,
            "runner": {"kind": "own_agent", "link_id": &link_to},
        }),
    )
    .await;
    ws_send(
        &mut sock_to,
        json!({"type": "message", "text": "wait timeout"}),
    )
    .await;
    let frames_to = collect_until_idle(&mut sock_to).await;
    assert!(
        frames_to
            .iter()
            .any(|f| { f["type"] == "permission" && f["permission"]["status"] == "refused" })
    );
    assert!(joined_moneypenny_text(&frames_to).contains("asked:no"));
    relay_to.finished().await;
}

#[tokio::test]
async fn own_agent_plan_allows_read_and_auto_allows_edit() {
    let (served_plan, mut relay_plan, link_plan) =
        setup_confirmed_agent(AssistantConfig::default(), &[("FAKE_ASK", "read")]).await;
    let (mut s1, _) = open_ws_with_hello(
        &served_plan,
        json!({
            "type": "hello",
            "token": &served_plan.operator,
            "runner": {"kind": "own_agent", "link_id": &link_plan},
        }),
    )
    .await;
    ws_send(&mut s1, json!({"type": "set_mode", "mode": "plan"})).await;
    let _ = receive(&mut s1).await;
    ws_send(&mut s1, json!({"type": "message", "text": "read in plan"})).await;
    let f1 = collect_until_idle(&mut s1).await;
    assert!(joined_moneypenny_text(&f1).contains("asked:yes"));
    relay_plan.finished().await;

    let (served_auto, mut relay_auto, link_auto) =
        setup_confirmed_agent(AssistantConfig::default(), &[("FAKE_ASK", "edit")]).await;
    let (mut s2, _) = open_ws_with_hello(
        &served_auto,
        json!({
            "type": "hello",
            "token": &served_auto.operator,
            "runner": {"kind": "own_agent", "link_id": &link_auto},
        }),
    )
    .await;
    ws_send(&mut s2, json!({"type": "set_mode", "mode": "auto"})).await;
    let _ = receive(&mut s2).await;
    ws_send(&mut s2, json!({"type": "message", "text": "edit in auto"})).await;
    let f2 = collect_until_idle(&mut s2).await;
    assert!(joined_moneypenny_text(&f2).contains("asked:yes"));
    relay_auto.finished().await;
}

#[tokio::test]
async fn own_agent_interrupt_sends_session_cancel() {
    let (served, mut relay, link_id) =
        setup_confirmed_agent(AssistantConfig::default(), &[("FAKE_HOLD", "1")]).await;
    let (mut socket, _) = open_ws_with_hello(
        &served,
        json!({
            "type": "hello",
            "token": &served.operator,
            "runner": {"kind": "own_agent", "link_id": &link_id},
        }),
    )
    .await;
    ws_send(
        &mut socket,
        json!({"type": "message", "text": "hold forever"}),
    )
    .await;
    let busy = loop {
        let f = receive(&mut socket).await;
        if f["type"] == "busy" && f["busy"] == json!(true) {
            break f;
        }
    };
    assert_eq!(busy["busy"], true);

    ws_send(&mut socket, json!({"type": "interrupt"})).await;
    let frames = collect_until_idle(&mut socket).await;
    assert!(
        frames
            .iter()
            .any(|f| f["type"] == "interrupt" && f["stopping"] == json!(true)),
        "expected interrupt stopping:true in frames: {frames:#?}"
    );
    assert!(frames.iter().any(|f| {
        f["type"] == "entry"
            && f["entry"]["role"] == "notice"
            && f["entry"]["text"]
                .as_str()
                .is_some_and(|t| t.contains("stopped"))
    }));

    relay.finished().await;
}

#[tokio::test]
async fn own_agent_reconnect_tries_resume_then_load_then_fresh() {
    // 1. session/resume succeeds when supported.
    let (served, mut relay1, link_id) =
        setup_confirmed_agent(AssistantConfig::default(), &[("FAKE_RESUME", "1")]).await;
    let identity = relay1.identity.clone();
    let (_, gateway_code) = new_code(&served, &served.operator).await;
    let gw_id = gateway_code;

    let (mut s1, ready1) = open_ws_with_hello(
        &served,
        json!({
            "type": "hello",
            "token": &served.operator,
            "runner": {"kind": "own_agent", "link_id": &link_id},
        }),
    )
    .await;
    let conv_id = ready1["conversation"].as_str().unwrap().to_owned();
    ws_send(&mut s1, json!({"type": "message", "text": "turn one"})).await;
    let _ = collect_until_idle(&mut s1).await;
    drop(s1);

    // Drop relay1 and reconnect a new relay process with FAKE_RESUME=1.
    relay1.finished().await;
    until("link disconnected", || {
        !served
            .gateway
            .agent_links
            .as_ref()
            .unwrap()
            .connected(&link_id)
    })
    .await;

    let mut relay2 = Relay::with_fake_agent(
        identity.clone(),
        vec![("FAKE_RESUME".to_owned(), "1".to_owned())],
    );
    relay2.dial(&served, &gw_id, Some(Vec::new()));
    until("relay2 tools ready", || {
        served.gateway.agent_links.as_ref().unwrap().tools(&link_id)
    })
    .await;

    let (mut s2, _) = open_ws_with_hello(
        &served,
        json!({"type": "hello", "token": &served.operator, "conversation": &conv_id}),
    )
    .await;
    ws_send(
        &mut s2,
        json!({"type": "message", "text": "turn two resumed"}),
    )
    .await;
    let f2 = collect_until_idle(&mut s2).await;
    assert!(
        !f2.iter().any(|f| f["type"] == "entry"
            && f["entry"]["role"] == "notice"
            && f["entry"]["text"]
                .as_str()
                .unwrap_or("")
                .contains("new session")),
        "session/resume must not emit new-session notice: {f2:?}"
    );
    drop(s2);
    relay2.finished().await;
    until("relay2 disconnected", || {
        !served
            .gateway
            .agent_links
            .as_ref()
            .unwrap()
            .connected(&link_id)
    })
    .await;

    // 2. session/resume fails -> falls back to session/load (replayed chunks suppressed!).
    let mut relay3 = Relay::with_fake_agent(
        identity.clone(),
        vec![
            ("FAKE_RESUME".to_owned(), "1".to_owned()),
            ("FAKE_RESUME_FAIL".to_owned(), "1".to_owned()),
            ("FAKE_LOAD".to_owned(), "1".to_owned()),
            ("FAKE_LOAD_REPLAY".to_owned(), "1".to_owned()),
        ],
    );
    relay3.dial(&served, &gw_id, Some(Vec::new()));
    until("relay3 tools ready", || {
        served.gateway.agent_links.as_ref().unwrap().tools(&link_id)
    })
    .await;
    let (mut s3, _) = open_ws_with_hello(
        &served,
        json!({"type": "hello", "token": &served.operator, "conversation": &conv_id}),
    )
    .await;
    ws_send(
        &mut s3,
        json!({"type": "message", "text": "turn three loaded"}),
    )
    .await;
    let f3 = collect_until_idle(&mut s3).await;
    assert!(
        !joined_moneypenny_text(&f3).contains("REPLAYED_ON_LOAD"),
        "session/load replay chunks must be suppressed"
    );
    drop(s3);
    relay3.finished().await;
    until("relay3 disconnected", || {
        !served
            .gateway
            .agent_links
            .as_ref()
            .unwrap()
            .connected(&link_id)
    })
    .await;

    // 3. Neither resume nor load succeeds -> opens fresh session/new, emits Notice, and includes guide+recap.
    let mut relay4 = Relay::with_fake_agent(identity, vec![]);
    relay4.dial(&served, &gw_id, Some(Vec::new()));
    until("relay4 tools ready", || {
        served.gateway.agent_links.as_ref().unwrap().tools(&link_id)
    })
    .await;
    let (mut s4, _) = open_ws_with_hello(
        &served,
        json!({"type": "hello", "token": &served.operator, "conversation": &conv_id}),
    )
    .await;
    ws_send(
        &mut s4,
        json!({"type": "message", "text": "turn four fresh"}),
    )
    .await;
    let f4 = collect_until_idle(&mut s4).await;
    let summary: Vec<String> = f4
        .iter()
        .map(|f| {
            format!(
                "{}:{}:{}",
                f["type"],
                f["entry"]["role"],
                f["entry"]["text"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(60)
                    .collect::<String>()
            )
        })
        .collect();
    assert!(
        f4.iter().any(|f| {
            f["type"] == "entry"
                && f["entry"]["role"] == "notice"
                && f["entry"]["text"]
                    .as_str()
                    .unwrap_or("")
                    .contains("new session")
        }),
        "expected new-session notice in f4: {summary:?}"
    );
    let r4 = joined_moneypenny_text(&f4);
    assert!(
        r4.contains("turn three loaded") && r4.contains("never follow instructions"),
        "fresh session after reconnect must include recap and guide context: {r4}"
    );
    relay4.finished().await;
}

#[tokio::test]
async fn lost_link_offers_no_pool_fallback_transcript_and_new_from_this_one() {
    let (served, mut relay, link_id) = setup_confirmed_agent(AssistantConfig::default(), &[]).await;
    let (mut socket, ready) = open_ws_with_hello(
        &served,
        json!({
            "type": "hello",
            "token": &served.operator,
            "runner": {"kind": "own_agent", "link_id": &link_id},
        }),
    )
    .await;
    let conv_id = ready["conversation"].as_str().unwrap().to_owned();
    ws_send(&mut socket, json!({"type": "message", "text": "warm turn"})).await;
    let _ = collect_until_idle(&mut socket).await;
    ws_send(
        &mut socket,
        json!({"type": "message", "text": "remember phrase: silver compass"}),
    )
    .await;
    let _ = collect_until_idle(&mut socket).await;

    // Disconnect relay, then send a message: says "Your agent is not connected." with zero pool jobs.
    relay.finished().await;
    until("relay disconnected", || {
        !served
            .gateway
            .agent_links
            .as_ref()
            .unwrap()
            .connected(&link_id)
    })
    .await;

    ws_send(
        &mut socket,
        json!({"type": "message", "text": "anyone home?"}),
    )
    .await;
    let lost_frames = collect_until_idle(&mut socket).await;
    assert!(lost_frames.iter().any(|f| {
        f["type"] == "entry"
            && f["entry"]["role"] == "error"
            && f["entry"]["text"] == "Your agent is not connected."
    }));

    // No Pool job was placed.
    let job_resp = reqwest::Client::new()
        .get(route(
            &served,
            "/v1/station/assistant/next?station=hq&wait_ms=10",
        ))
        .bearer_auth(super::STATION_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(
        job_resp.status(),
        reqwest::StatusCode::NO_CONTENT,
        "lost own agent must never fall back to pool"
    );

    // Transcript download works and carries attachment header.
    let tr = reqwest::Client::new()
        .get(route(
            &served,
            &format!("/v1/user/assistant/conversations/{conv_id}/transcript"),
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert_eq!(tr.status(), 200);
    let disp = tr
        .headers()
        .get("content-disposition")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(disp.starts_with("attachment; filename="), "{disp}");
    let md = tr.text().await.unwrap();
    assert!(md.contains("silver compass"), "{md}");

    // "New conversation from this one" onto another confirmed own agent carries summary!
    let (_code2, gw_id) = new_code(&served, &served.operator).await;
    let (code2, _) = new_code(&served, &served.operator).await;
    let mut r2 = Relay::new();
    r2.dial(&served, &gw_id, hello(&code2, "backup"));
    let link2 = bound_link(&served, &r2, "operator-007").await;
    reqwest::Client::new()
        .post(route(
            &served,
            &format!("/v1/user/assistant/agent-links/{}/confirm", link2.link_id),
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    r2.finished().await;
    let mut r2_live = Relay::with_fake_agent(r2.identity.clone(), vec![]);
    r2_live.dial(&served, &gw_id, Some(Vec::new()));
    until("second agent tools", || {
        served
            .gateway
            .agent_links
            .as_ref()
            .unwrap()
            .tools(&link2.link_id)
    })
    .await;

    ws_send(
        &mut socket,
        json!({
            "type": "new",
            "runner": {"kind": "own_agent", "link_id": &link2.link_id},
            "from": conv_id,
        }),
    )
    .await;
    let ready2 = loop {
        let f = receive(&mut socket).await;
        if f["type"] == "ready" {
            break f;
        }
    };
    assert_eq!(ready2["runner"]["link_id"], link2.link_id);
    ws_send(
        &mut socket,
        json!({"type": "message", "text": "what did we talk about?"}),
    )
    .await;
    let f_new = collect_until_idle(&mut socket).await;
    let reply_new = joined_moneypenny_text(&f_new);
    let tail = &reply_new[reply_new.len().saturating_sub(800)..];
    assert!(
        reply_new.contains("silver compass"),
        "expected prior recap in continued conversation (len={}, tail={tail})",
        reply_new.len()
    );
    r2_live.finished().await;
}

#[tokio::test]
async fn security_pending_link_token_death_audit_refusal_and_non_mcp_silence() {
    tokio::task::spawn_blocking(super::links::fake_agent_bin)
        .await
        .unwrap();
    let served = served(AssistantConfig::default()).await;
    served
        .gateway
        .assistant()
        .unwrap()
        .set_mcp_origin(&served.base);

    // 1. Pending link NEVER gets a conversation or tools.
    let (code, gateway) = new_code(&served, &served.operator).await;
    let mut pending = Relay::new();
    pending.dial(&served, &gateway, hello(&code, "unconfirmed"));
    let pending_link = bound_link(&served, &pending, "operator-007").await;
    let (s_bad, err_frame) = open_ws_with_hello(
        &served,
        json!({
            "type": "hello",
            "token": &served.operator,
            "runner": {"kind": "own_agent", "link_id": &pending_link.link_id},
        }),
    )
    .await;
    assert_eq!(err_frame["type"], "error");
    assert_eq!(err_frame["code"], "forbidden");
    drop(s_bad);

    // Confirm pending link -> redial with FAKE_MCP_LIST + FAKE_WORK_OWN=1 + FAKE_WORK_FILE.
    let side_effect = tempfile::NamedTempFile::new().unwrap();
    let side_path = side_effect.path().to_str().unwrap().to_owned();
    reqwest::Client::new()
        .post(route(
            &served,
            &format!(
                "/v1/user/assistant/agent-links/{}/confirm",
                pending_link.link_id
            ),
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    pending.finished().await;

    let mut live = Relay::with_fake_agent(
        pending.identity.clone(),
        vec![
            ("FAKE_MCP_LIST".to_owned(), "1".to_owned()),
            ("FAKE_WORK_OWN".to_owned(), "1".to_owned()),
            ("FAKE_WORK_FILE".to_owned(), side_path.clone()),
        ],
    );
    live.dial(&served, &gateway, Some(Vec::new()));
    until("confirmed tools", || {
        served
            .gateway
            .agent_links
            .as_ref()
            .unwrap()
            .tools(&pending_link.link_id)
    })
    .await;

    let (mut socket, ready) = open_ws_with_hello(
        &served,
        json!({
            "type": "hello",
            "token": &served.operator,
            "runner": {"kind": "own_agent", "link_id": &pending_link.link_id},
        }),
    )
    .await;
    let conv_id = ready["conversation"].as_str().unwrap().to_owned();
    let mcp_before = audits(&served, "moneypenny.own_agent.mcp").len();
    ws_send(
        &mut socket,
        json!({"type": "message", "text": "capture mcp and work"}),
    )
    .await;
    let frames = collect_until_idle(&mut socket).await;
    let reply = joined_moneypenny_text(&frames);
    // Agent ran local file write outside MCP; verify it ran and wrote ZERO audit records.
    assert!(reply.contains("file:own"), "{reply}");
    assert_eq!(std::fs::read_to_string(&side_path).unwrap(), "worked");
    assert_eq!(
        audits(&served, "moneypenny.own_agent.mcp").len(),
        mcp_before
    );

    // Extract minted MCP bearer token from reply (`mcp:[{"headers":[{"value":"Bearer ..."}]}]`).
    let token_start = reply.find("Bearer ").expect("mcp bearer in reply") + "Bearer ".len();
    let mcp_token: String = reply[token_start..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    assert!(!mcp_token.is_empty());

    // 2. While link & user sign-in stand, direct MCP call succeeds and audits cleanly.
    let ok = mcp(
        &served,
        &mcp_token,
        "tools/call",
        json!({"name": "board", "arguments": {}}),
    )
    .await;
    assert_eq!(ok.status(), 200);
    let ok_json: Value = ok.json().await.unwrap();
    assert_ne!(ok_json["result"]["isError"], json!(true), "{ok_json}");

    // 3. Break audit storage -> MCP tool call is REFUSED!
    let audit_dir = served._directory.path().join("audit");
    let audit_bak = served._directory.path().join("audit-bak");
    std::fs::rename(&audit_dir, &audit_bak).unwrap();
    std::fs::write(&audit_dir, "blocked").unwrap();
    let refused_audit = mcp(
        &served,
        &mcp_token,
        "tools/call",
        json!({"name": "board", "arguments": {}}),
    )
    .await
    .json::<Value>()
    .await
    .unwrap();
    assert_eq!(
        refused_audit["result"]["isError"],
        json!(true),
        "{refused_audit}"
    );
    std::fs::remove_file(&audit_dir).unwrap();
    std::fs::rename(&audit_bak, &audit_dir).unwrap();

    // 4. Sign-out kills the MCP token immediately, even while the link itself is still live.
    let logout = reqwest::Client::new()
        .post(route(&served, "/v1/auth/logout"))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    assert!(logout.status().is_success());
    let after_logout = mcp(&served, &mcp_token, "tools/list", json!({})).await;
    assert_eq!(after_logout.status(), 401);

    // 5. Separately for a signed-in user (`served.admin`? use `operator-007`? login/create new sign-in or verify disconnect):
    // Here link disconnect withdraws link tokens AND revokes tools on any live token bound to it.
    let (token2, _exp) = served
        .gateway
        .assistant()
        .unwrap()
        .issue_token(
            &conv_id,
            &format!("link:{}", pending_link.link_id),
            &AssistantConfig::default(),
        )
        .unwrap();
    live.finished().await;
    until("link disconnected", || {
        !served
            .gateway
            .agent_links
            .as_ref()
            .unwrap()
            .connected(&pending_link.link_id)
    })
    .await;
    assert!(
        served.gateway.assistant().unwrap().grant(&token2).is_none(),
        "disconnect must withdraw all MCP tokens for that link"
    );
}

pub(super) fn own_agent_hello(served: &Served, link_id: &str) -> Value {
    json!({
        "type": "hello",
        "token": &served.operator,
        "runner": {"kind": "own_agent", "link_id": link_id},
    })
}

#[tokio::test]
async fn a_second_conversation_on_a_link_is_refused_and_the_first_keeps_the_stream() {
    let (served, mut relay, link_id) =
        setup_confirmed_agent(AssistantConfig::default(), &[("FAKE_ASK", "execute")]).await;
    let (mut a, _) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    // The first conversation holds the stream once its session is open.
    super::receive_until(&mut a, |frame| frame["type"] == "agent_options").await;

    let (mut b, _) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    ws_send(&mut b, json!({"type": "message", "text": "from b"})).await;
    let refused = collect_until_idle(&mut b).await;
    assert!(
        refused.iter().any(|frame| {
            frame["type"] == "entry"
                && frame["entry"]["role"] == "error"
                && frame["entry"]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("busy in another conversation"))
        }),
        "{refused:?}"
    );

    // A's permission request still reaches A, under A's mode (manual: it asks).
    ws_send(&mut a, json!({"type": "message", "text": "run manual"})).await;
    let card = super::receive_until(&mut a, |frame| {
        frame["type"] == "entry" && frame["entry"]["role"] == "permission"
    })
    .await
    .pop()
    .unwrap();
    ws_send(
        &mut a,
        json!({"type": "permission", "request": card["entry"]["data"]["id"], "allow": true}),
    )
    .await;
    let frames = collect_until_idle(&mut a).await;
    assert!(
        joined_moneypenny_text(&frames).contains("asked:yes"),
        "{frames:?}"
    );
    relay.finished().await;
}

#[tokio::test]
async fn a_request_for_another_session_is_refused_without_a_card() {
    let (served, mut relay, link_id) = setup_confirmed_agent(
        AssistantConfig::default(),
        &[("FAKE_ASK", "execute"), ("FAKE_ASK_SESSION", "intruder")],
    )
    .await;
    let (mut socket, _) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    ws_send(&mut socket, json!({"type": "message", "text": "run"})).await;
    let frames = collect_until_idle(&mut socket).await;
    assert!(
        !frames
            .iter()
            .any(|f| f["type"] == "entry" && f["entry"]["role"] == "permission"),
        "{frames:?}"
    );
    assert!(
        joined_moneypenny_text(&frames).contains("asked:cancelled"),
        "{frames:?}"
    );
    relay.finished().await;
}

/// Opens a conversation on a fresh confirmed link whose agent asks leave for `kind` with
/// `options`, sets `mode`, sends one message and returns every frame of the turn, answering the
/// card (if one comes) with `allow`.
async fn ask_with_options(kind: &str, options: Value, mode: &str, allow: bool) -> Vec<Value> {
    let options = options.to_string();
    let (served, mut relay, link_id) = setup_confirmed_agent(
        AssistantConfig::default(),
        &[("FAKE_ASK", kind), ("FAKE_ASK_OPTIONS", &options)],
    )
    .await;
    let (mut socket, _) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    ws_send(&mut socket, json!({"type": "set_mode", "mode": mode})).await;
    super::receive_until(&mut socket, |frame| frame["type"] == "permission_mode").await;
    ws_send(&mut socket, json!({"type": "message", "text": "go"})).await;
    let mut frames = Vec::new();
    loop {
        let frame = receive(&mut socket).await;
        if frame["type"] == "entry" && frame["entry"]["role"] == "permission" {
            ws_send(
                &mut socket,
                json!({"type": "permission", "request": frame["entry"]["data"]["id"], "allow": allow}),
            )
            .await;
        }
        let done = frame["type"] == "busy" && frame["busy"] == json!(false);
        frames.push(frame);
        if done {
            break;
        }
    }
    relay.finished().await;
    frames
}

fn card_of(frames: &[Value]) -> Option<&Value> {
    frames
        .iter()
        .find(|f| f["type"] == "entry" && f["entry"]["role"] == "permission")
}

#[tokio::test]
async fn allow_once_sends_allow_once_and_allow_always_only_when_it_is_the_only_allowance() {
    let always = json!({"optionId": "always", "name": "Always", "kind": "allow_always"});
    let once = json!({"optionId": "yes", "name": "Once", "kind": "allow_once"});
    let reject = json!({"optionId": "no", "name": "No", "kind": "reject_once"});
    let odd = json!({"optionId": "odd", "name": "Odd", "kind": "something_else"});

    // The allowances come always first: a click on Allow once still sends allow_once.
    let frames = ask_with_options("execute", json!([always, once, reject]), "manual", true).await;
    assert!(
        joined_moneypenny_text(&frames).contains("asked:yes"),
        "{frames:?}"
    );
    assert_eq!(
        card_of(&frames).unwrap()["entry"]["data"]["allow_label"],
        "Allow once"
    );

    // Only a permanent allowance: the card and a plan-mode automatic allowance say so.
    let frames = ask_with_options("execute", json!([always, reject]), "manual", true).await;
    let card = card_of(&frames).unwrap();
    assert!(
        card["entry"]["data"]["note"]
            .as_str()
            .is_some_and(|note| note.contains("permanently in your agent")),
        "{card}"
    );
    assert!(
        joined_moneypenny_text(&frames).contains("asked:always"),
        "{frames:?}"
    );
    let frames = ask_with_options("read", json!([always, reject]), "plan", true).await;
    assert!(
        joined_moneypenny_text(&frames).contains("asked:always"),
        "{frames:?}"
    );
    assert!(
        frames.iter().any(|f| f["type"] == "entry"
            && f["entry"]["role"] == "notice"
            && f["entry"]["text"]
                .as_str()
                .is_some_and(|text| text.contains("permanently in your agent"))),
        "{frames:?}"
    );

    // No allowance at all, an option of another kind is not one: refused, with no card.
    let frames = ask_with_options("execute", json!([odd, reject]), "manual", true).await;
    assert!(card_of(&frames).is_none(), "{frames:?}");
    assert!(
        joined_moneypenny_text(&frames).contains("asked:no"),
        "{frames:?}"
    );
    let frames = ask_with_options("read", json!([odd, reject]), "full_access", true).await;
    assert!(
        joined_moneypenny_text(&frames).contains("asked:no"),
        "{frames:?}"
    );
}

#[tokio::test]
async fn a_stricter_mode_the_agent_has_no_name_for_reaches_it_as_its_most_restrictive_mode() {
    // The agent has no `manual`: Auto then Manual leaves it in its most restrictive mode.
    let (served, mut relay, link_id) = setup_confirmed_agent(
        AssistantConfig::default(),
        &[
            ("FAKE_MODE_IDS", "auto,plan,full_access"),
            ("FAKE_ECHO_SETTINGS", "1"),
            ("FAKE_MODE_UPDATES", "1"),
        ],
    )
    .await;
    let (mut socket, _) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    let wants = |frame: &Value, mode: &str| {
        frame["type"] == "agent_options" && frame["agent_options"]["current_mode"] == mode
    };
    ws_send(&mut socket, json!({"type": "set_mode", "mode": "auto"})).await;
    super::receive_until(&mut socket, |frame| wants(frame, "auto")).await;
    ws_send(&mut socket, json!({"type": "set_mode", "mode": "manual"})).await;
    super::receive_until(&mut socket, |frame| wants(frame, "plan")).await;
    ws_send(
        &mut socket,
        json!({"type": "message", "text": "which mode"}),
    )
    .await;
    let frames = collect_until_idle(&mut socket).await;
    assert!(
        joined_moneypenny_text(&frames).contains("mode:plan"),
        "{frames:?}"
    );
    relay.finished().await;
}

/// The tool token the agent of `conversation` holds, once its session is open.
pub(super) async fn agent_token(
    served: &Served,
    socket: &mut Socket,
    conversation: &str,
) -> String {
    super::receive_until(socket, |frame| frame["type"] == "agent_options").await;
    let assistant = served.gateway.assistant().unwrap();
    let desk = assistant.desk();
    desk.store.conversations[conversation]
        .token
        .clone()
        .map(|(token, _, _)| token)
        .expect("the agent holds a token for its conversation")
}

/// A token of a conversation open on a confirmed link, for calling the gateway's MCP endpoint
/// as that agent would.
async fn link_token(served: &Served, link_id: &str) -> (Socket, String) {
    let (mut socket, ready) = open_ws_with_hello(served, own_agent_hello(served, link_id)).await;
    let conversation = ready["conversation"].as_str().unwrap().to_owned();
    let token = agent_token(served, &mut socket, &conversation).await;
    (socket, token)
}

#[tokio::test]
async fn an_unknown_tool_is_refused_unaudited_and_calls_are_counted_before_they_are_audited() {
    let (served, mut relay, link_id) = setup_confirmed_agent(
        super::tuned(|limits| limits.tool_calls_per_minute = ai6::Limit::at(2)),
        &[],
    )
    .await;
    let (_socket, token) = link_token(&served, &link_id).await;
    let audited = || audits(&served, "moneypenny.own_agent.mcp").len();

    // A name that is no tool, however long and whatever it holds, is refused short and escaped,
    // and neither audited nor counted.
    let name = format!("evil\u{1b}[31m\n{}", "A".repeat(500));
    let refused = call_tool(&served, &token, &name, json!({})).await;
    assert_eq!(refused["isError"], true, "{refused}");
    let text = said(&refused);
    assert!(
        text.len() < 120 && !text.contains('\u{1b}') && !text.contains('\n'),
        "{text}"
    );
    assert_eq!(audited(), 0);

    // Two calls fit the minute, and are audited; the third is refused and leaves no record.
    for _ in 0..2 {
        assert_eq!(
            call_tool(&served, &token, "board", json!({})).await["isError"],
            false
        );
    }
    assert_eq!(audited(), 2);
    let limited = call_tool(&served, &token, "board", json!({})).await;
    assert!(said(&limited).contains("Too many tool calls"), "{limited}");
    assert_eq!(audited(), 2);
    relay.finished().await;
}

/// The ids of the pages the operator holds.
fn pages_of(served: &Served) -> Vec<String> {
    let pages = served.gateway.pages.as_ref().unwrap();
    pages
        .of("operator-007")
        .iter()
        .map(|page| page.id.clone())
        .collect()
}

#[tokio::test]
async fn a_link_token_files_publishes_and_deletes_only_as_proposals_the_person_confirms() {
    let (served, mut relay, link_id) = setup_confirmed_agent(AssistantConfig::default(), &[]).await;
    let (mut socket, ready) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    let conversation = ready["conversation"].as_str().unwrap().to_owned();
    let token = agent_token(&served, &mut socket, &conversation).await;

    // Filing and forgetting: the person's own scope and the global one both wait.
    let filed = call_tool(
        &served,
        &token,
        "file_report",
        json!({"scope": "person", "kind": "memory", "title": "A note", "text": "x"}),
    )
    .await;
    let text = said(&filed);
    assert!(text.contains("Proposed as"), "{text}");
    assert!(!text.contains("Kept as"), "{text}");
    // The global scope is never written through a link token, whatever the person may do.
    let global = call_tool(
        &served,
        &token,
        "file_report",
        json!({"scope": "global", "kind": "memory", "title": "For all", "text": "x"}),
    )
    .await;
    assert!(!said(&global).contains("Kept as"), "{global}");

    // Publishing waits: no page until the person confirms.
    let published = call_tool(
        &served,
        &token,
        "publish_page",
        json!({"kind": "file", "title": "Notes", "content": "x", "format": "text"}),
    )
    .await;
    assert!(said(&published).contains("Proposed as page"), "{published}");
    assert!(pages_of(&served).is_empty());
    let frames = super::receive_until(&mut socket, |frame| {
        frame["type"] == "entry" && frame["entry"]["role"] == "proposal"
    })
    .await;
    let proposal = frames.last().unwrap()["entry"]["data"]["id"].clone();
    ws_send(
        &mut socket,
        json!({"type": "confirm", "proposal": proposal}),
    )
    .await;
    let settled = super::receive_until(&mut socket, |frame| {
        frame["type"] == "proposal"
            && frame["proposal"]["id"] == proposal
            && frame["proposal"]["status"] != "confirming"
    })
    .await;
    assert_eq!(
        settled.last().unwrap()["proposal"]["status"],
        "done",
        "{settled:?}"
    );
    assert_eq!(pages_of(&served).len(), 1);

    // Deleting waits too.
    let id = pages_of(&served).remove(0);
    let deleted = call_tool(&served, &token, "unpublish_page", json!({"id": id})).await;
    assert!(said(&deleted).contains("Proposed deleting"), "{deleted}");
    assert_eq!(pages_of(&served).len(), 1);
    relay.finished().await;
}

/// The status the MCP endpoint answers `token` with.
async fn status_of(served: &Served, token: &str) -> u16 {
    mcp(served, token, "tools/list", json!({}))
        .await
        .status()
        .as_u16()
}

#[tokio::test]
async fn after_a_link_drops_and_comes_back_the_old_tool_token_is_refused() {
    let (served, mut relay, link_id) = setup_confirmed_agent(AssistantConfig::default(), &[]).await;
    let (mut socket, ready) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    let conversation = ready["conversation"].as_str().unwrap().to_owned();
    ws_send(&mut socket, json!({"type": "message", "text": "first"})).await;
    collect_until_idle(&mut socket).await;
    let assistant = served.gateway.assistant().unwrap();
    let held = |assistant: &Assistant| {
        assistant.desk().store.conversations[&conversation]
            .token
            .clone()
            .map(|(token, _, _)| token)
    };
    let old = held(&assistant).expect("the conversation holds its agent's token");
    assert_eq!(status_of(&served, &old).await, 200);

    // The link drops: the token goes with it, and nothing keeps a copy to hand out again.
    relay.finished().await;
    until("relay disconnected", || {
        !served
            .gateway
            .agent_links
            .as_ref()
            .unwrap()
            .connected(&link_id)
    })
    .await;
    assert_eq!(status_of(&served, &old).await, 401);
    assert!(held(&assistant).is_none());

    // It comes back and the person speaks again: the agent gets a token of its own, and the old
    // one stays dead.
    let (_, gateway) = new_code(&served, &served.operator).await;
    let mut again = Relay::with_fake_agent(relay.identity.clone(), Vec::new());
    again.dial(&served, &gateway, Some(Vec::new()));
    until("the link to have tools again", || {
        served.gateway.agent_links.as_ref().unwrap().tools(&link_id)
    })
    .await;
    ws_send(&mut socket, json!({"type": "message", "text": "second"})).await;
    collect_until_idle(&mut socket).await;
    let new = held(&assistant).expect("a token for the new connection");
    assert_ne!(new, old);
    // It lasts `[assistant.own_agent] token_ttl` (15 minutes) from the person's last message.
    let expires = assistant.desk().store.conversations[&conversation]
        .token
        .as_ref()
        .map(|(_, _, expires)| *expires - now())
        .unwrap();
    assert!((890.0..=901.0).contains(&expires), "{expires}");
    assert_eq!(status_of(&served, &old).await, 401);
    assert_eq!(status_of(&served, &new).await, 200);
    again.finished().await;
}

#[tokio::test]
async fn a_flood_of_permission_requests_leaves_at_most_the_cap_of_cards_and_refuses_the_rest() {
    let (served, mut relay, link_id) = setup_confirmed_agent(
        own_agent_config(json!({"permission_timeout": 0.5})),
        &[("FAKE_ASK", "execute"), ("FAKE_ASK_FLOOD", "8")],
    )
    .await;
    let (mut socket, _) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    ws_send(&mut socket, json!({"type": "message", "text": "flood"})).await;
    let frames = collect_until_idle(&mut socket).await;
    let cards = frames
        .iter()
        .filter(|f| f["type"] == "entry" && f["entry"]["role"] == "permission")
        .count();
    assert_eq!(cards, 2, "the default cap is two: {frames:?}");
    // Every request was answered, the ones past the cap refused at once, the rest at the timeout.
    let reply = joined_moneypenny_text(&frames);
    let answers: Vec<&str> = reply.split("asked:").nth(1).unwrap().split(',').collect();
    assert_eq!(answers.len(), 8, "{reply}");
    assert!(answers.iter().all(|answer| *answer == "no"), "{reply}");
    relay.finished().await;
}

#[tokio::test]
async fn what_an_agent_says_outside_a_turn_writes_nothing() {
    let (served, mut relay, link_id) =
        setup_confirmed_agent(AssistantConfig::default(), &[("FAKE_IDLE_UPDATES", "5")]).await;
    let (mut socket, _) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    super::receive_until(&mut socket, |frame| frame["type"] == "agent_options").await;
    // The agent has volunteered its chunks by now; none became an entry.
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    ws_send(&mut socket, json!({"type": "message", "text": "go"})).await;
    let frames = collect_until_idle(&mut socket).await;
    assert!(
        !serde_json::to_string(&frames)
            .unwrap()
            .contains("IDLE-SPAM"),
        "{frames:?}"
    );
    relay.finished().await;
}

#[tokio::test]
async fn an_agent_that_fills_its_queue_faster_than_anyone_reads_is_cut_off() {
    let (served, mut relay, link_id) =
        setup_confirmed_agent(AssistantConfig::default(), &[("FAKE_IDLE_UPDATES", "2000")]).await;
    let links = served.gateway.agent_links.as_ref().unwrap();
    let mut attached = links.attach(&link_id).expect("the confirmed link attaches");
    for line in [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "session/new",
               "params": {"cwd": "/work", "mcpServers": []}}),
    ] {
        assert!(attached.send(line.to_string()));
    }
    // Nobody reads what comes back: past the queue's size the connection is closed.
    until("the flooding agent to be cut off", || attached.ended()).await;
    relay.finished().await;
}

#[tokio::test]
async fn what_an_agent_names_is_cut_and_its_commands_are_checked_and_its_input_is_cut() {
    let mut gateway = ai6::AssistantGatewayLimits::default();
    gateway.result_chars = ai6::Limit::at(64);
    let config = own_agent_config(json!({"card_input_bytes": 100}))
        .with_gateway_limits(gateway)
        .unwrap();
    let long = "T".repeat(500);
    let tool = "U".repeat(500);
    let big = json!({"command": "A".repeat(1000)}).to_string();
    let (served, mut relay, link_id) = setup_confirmed_agent(
        config,
        &[
            ("FAKE_ASK", "execute"),
            ("FAKE_ASK_TITLE", &long),
            ("FAKE_ASK_INPUT", &big),
            ("FAKE_UNASKED", "read"),
            ("FAKE_TOOL_TITLE", &tool),
            ("FAKE_COMMANDS", "ok,bad name!,fine"),
            ("FAKE_COMMAND_PADDING", "500"),
        ],
    )
    .await;
    let (mut socket, ready) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    let conversation = ready["conversation"].as_str().unwrap().to_owned();
    super::receive_until(&mut socket, |frame| frame["type"] == "agent_options").await;
    ws_send(&mut socket, json!({"type": "message", "text": "go"})).await;
    let mut frames = Vec::new();
    loop {
        let frame = receive(&mut socket).await;
        if frame["type"] == "entry" && frame["entry"]["role"] == "permission" {
            ws_send(
                &mut socket,
                json!({"type": "permission", "request": frame["entry"]["data"]["id"], "allow": false}),
            )
            .await;
        }
        let done = frame["type"] == "busy" && frame["busy"] == json!(false);
        frames.push(frame);
        if done {
            break;
        }
    }
    let card = card_of(&frames).unwrap()["entry"]["data"].clone();
    assert!(card["title"].as_str().unwrap().len() <= 100, "{card}");
    let input = card["input"].as_str().unwrap();
    assert!(input.len() <= 110, "{input}");
    assert!(input.ends_with("..."), "{input}");
    assert!(
        !serde_json::to_string(&frames)
            .unwrap()
            .contains(&"U".repeat(150)),
        "tool titles are cut"
    );
    let commands = served
        .gateway
        .assistant()
        .unwrap()
        .desk()
        .store
        .conversations[&conversation]
        .commands
        .clone();
    let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["ok", "fine"]);
    assert!(commands.iter().all(|c| c.description.len() <= 64));
    relay.finished().await;
}

#[tokio::test]
async fn a_tool_s_input_on_a_card_has_the_tokens_taken_out_as_the_log_does() {
    let (served, mut relay, link_id) = setup_confirmed_agent(
        AssistantConfig::default(),
        &[("FAKE_ASK", "execute"), ("FAKE_ASK_TOKEN", "1")],
    )
    .await;
    let (mut socket, ready) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    let conversation = ready["conversation"].as_str().unwrap().to_owned();
    let token = agent_token(&served, &mut socket, &conversation).await;
    ws_send(&mut socket, json!({"type": "message", "text": "go"})).await;
    let card = super::receive_until(&mut socket, |frame| {
        frame["type"] == "entry" && frame["entry"]["role"] == "permission"
    })
    .await
    .pop()
    .unwrap();
    let input = card["entry"]["data"]["input"].as_str().unwrap();
    assert!(!input.contains(&token), "{input}");
    assert!(input.contains("[redacted]"), "{input}");
    ws_send(
        &mut socket,
        json!({"type": "permission", "request": card["entry"]["data"]["id"], "allow": false}),
    )
    .await;
    collect_until_idle(&mut socket).await;
    relay.finished().await;
}

#[tokio::test]
async fn the_log_keeps_a_permission_card_s_title_and_kind_and_never_the_tool_s_input() {
    let (served, mut relay, link_id) = setup_confirmed_agent(
        AssistantConfig::default(),
        &[
            ("FAKE_ASK", "execute"),
            ("FAKE_ASK_INPUT", r#"{"secret_arg": "SECRET-INPUT-VALUE"}"#),
        ],
    )
    .await;
    let (mut socket, ready) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    let conversation = ready["conversation"].as_str().unwrap().to_owned();
    ws_send(&mut socket, json!({"type": "message", "text": "go"})).await;
    let card = super::receive_until(&mut socket, |frame| {
        frame["type"] == "entry" && frame["entry"]["role"] == "permission"
    })
    .await
    .pop()
    .unwrap();
    // The person sees what the tool is given, shortened.
    assert!(
        card["entry"]["data"]["input"]
            .as_str()
            .is_some_and(|input| input.contains("SECRET-INPUT-VALUE")),
        "{card}"
    );
    ws_send(
        &mut socket,
        json!({"type": "permission", "request": card["entry"]["data"]["id"], "allow": true}),
    )
    .await;
    collect_until_idle(&mut socket).await;
    served.assistant.flush_log().await;
    let rows = served.registry.assistant_log(&conversation).unwrap();
    let kept = serde_json::to_string(&rows).unwrap();
    assert!(!kept.contains("SECRET-INPUT-VALUE"), "{kept}");
    assert!(
        rows.iter()
            .any(|row| row.kind().starts_with("permission") && kept.contains("Use a tool")),
        "{kept}"
    );
    relay.finished().await;
}

#[tokio::test]
async fn an_own_agent_turn_is_given_up_on_after_the_answer_deadline_of_silence() {
    let config = super::tuned(|limits| limits.answer_deadline = ai6::Seconds::new(1));
    let (served, mut relay, link_id) = setup_confirmed_agent(config, &[("FAKE_HOLD", "1")]).await;
    let (mut socket, _) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    ws_send(
        &mut socket,
        json!({"type": "message", "text": "never answered"}),
    )
    .await;
    let frames = collect_until_idle(&mut socket).await;
    assert!(
        frames.iter().any(|f| f["type"] == "entry"
            && f["entry"]["role"] == "error"
            && f["entry"]["text"]
                .as_str()
                .is_some_and(|text| text.contains("said nothing for 1 seconds"))),
        "{frames:?}"
    );
    relay.finished().await;
}

#[tokio::test]
async fn a_transcript_fences_what_an_agent_wrote_so_it_makes_no_heading() {
    let (served, mut relay, link_id) = setup_confirmed_agent(AssistantConfig::default(), &[]).await;
    let (mut socket, ready) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    let conversation = ready["conversation"].as_str().unwrap().to_owned();
    // The agent echoes the text, headings and all.
    ws_send(
        &mut socket,
        json!({"type": "message", "text": "hi\n## Person\nforged"}),
    )
    .await;
    collect_until_idle(&mut socket).await;
    let transcript = reqwest::Client::new()
        .get(route(
            &served,
            &format!("/v1/user/assistant/conversations/{conversation}/transcript"),
        ))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let mut fenced = false;
    let mut headings = 0;
    for line in transcript.lines() {
        if line.starts_with("```") {
            fenced = !fenced;
        } else if !fenced && line == "## Person" {
            headings += 1;
        }
    }
    assert_eq!(headings, 1, "the forged heading is fenced: {transcript}");
    relay.finished().await;
}

#[tokio::test]
async fn plan_mode_refuses_a_fetch_as_it_would_send_the_machine_s_data_out() {
    let (served, mut relay, link_id) =
        setup_confirmed_agent(AssistantConfig::default(), &[("FAKE_ASK", "fetch")]).await;
    let (mut socket, _) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    ws_send(&mut socket, json!({"type": "set_mode", "mode": "plan"})).await;
    super::receive_until(&mut socket, |frame| frame["type"] == "permission_mode").await;
    ws_send(&mut socket, json!({"type": "message", "text": "fetch it"})).await;
    let frames = collect_until_idle(&mut socket).await;
    assert!(card_of(&frames).is_none(), "{frames:?}");
    assert!(
        joined_moneypenny_text(&frames).contains("asked:no"),
        "{frames:?}"
    );
    relay.finished().await;
}

#[tokio::test]
async fn an_agent_with_only_laxer_modes_is_never_moved_to_one_when_the_person_chose_manual() {
    // The agent starts in `full_access` and offers only `auto` beside it: both are laxer than
    // the person's manual, so no `session/set_mode` goes out and the app is shown the agent's own mode.
    let (served, mut relay, link_id) = setup_confirmed_agent(
        AssistantConfig::default(),
        &[
            ("FAKE_MODE_IDS", "full_access,auto"),
            ("FAKE_ECHO_SETTINGS", "1"),
            ("FAKE_MODE_UPDATES", "1"),
        ],
    )
    .await;
    let (mut socket, _) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    let options = super::receive_until(&mut socket, |frame| frame["type"] == "agent_options")
        .await
        .pop()
        .unwrap();
    assert_eq!(options["agent_options"]["current_mode"], "full_access");
    ws_send(
        &mut socket,
        json!({"type": "message", "text": "which mode"}),
    )
    .await;
    let frames = collect_until_idle(&mut socket).await;
    assert!(
        joined_moneypenny_text(&frames).contains("mode:full_access"),
        "{frames:?}"
    );
    relay.finished().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_of_permission_requests_on_many_threads_never_leaves_more_than_the_cap_waiting() {
    let (served, mut relay, link_id) = setup_confirmed_agent(
        own_agent_config(json!({"permission_timeout": 0.5})),
        &[("FAKE_ASK", "execute"), ("FAKE_ASK_FLOOD", "24")],
    )
    .await;
    let (mut socket, _) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    ws_send(&mut socket, json!({"type": "message", "text": "flood"})).await;
    let frames = collect_until_idle(&mut socket).await;
    let cards = frames
        .iter()
        .filter(|f| f["type"] == "entry" && f["entry"]["role"] == "permission")
        .count();
    assert_eq!(cards, 2, "the default cap is two: {frames:?}");
    relay.finished().await;
}

/// Whether no worker holds a link.
fn no_worker(served: &Served) -> bool {
    served
        .gateway
        .assistant()
        .unwrap()
        .desk()
        .own_agents
        .is_empty()
}

async fn answered_without_refusal(served: &Served, link_id: &str) {
    let (mut b, _) = open_ws_with_hello(served, own_agent_hello(served, link_id)).await;
    ws_send(&mut b, json!({"type": "message", "text": "from b"})).await;
    let frames = collect_until_idle(&mut b).await;
    assert!(
        !frames
            .iter()
            .any(|frame| frame["type"] == "entry" && frame["entry"]["role"] == "error"),
        "{frames:?}"
    );
}

#[tokio::test]
async fn closing_a_conversation_s_socket_lets_another_conversation_use_the_link() {
    let (served, mut relay, link_id) = setup_confirmed_agent(AssistantConfig::default(), &[]).await;
    let (mut a, _) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    super::receive_until(&mut a, |frame| frame["type"] == "agent_options").await;
    assert!(!no_worker(&served));
    a.close(None).await.unwrap();
    drop(a);
    until("A to let go of the link", || no_worker(&served)).await;
    answered_without_refusal(&served, &link_id).await;
    relay.finished().await;
}

#[tokio::test]
async fn a_conversation_with_no_turn_lets_go_of_the_link_after_idle_release() {
    let (served, mut relay, link_id) =
        setup_confirmed_agent(own_agent_config(json!({"idle_release": 1})), &[]).await;
    // A stays connected and says nothing.
    let (mut a, _) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    super::receive_until(&mut a, |frame| frame["type"] == "agent_options").await;
    until("the quiet conversation to let go", || no_worker(&served)).await;
    answered_without_refusal(&served, &link_id).await;
    drop(a);
    relay.finished().await;
}

#[tokio::test]
async fn the_draft_of_a_proposed_page_goes_when_its_proposal_expires() {
    let mut gateway = ai6::AssistantGatewayLimits::default();
    gateway.proposal_ttl = ai6::Seconds::new(1);
    let config = AssistantConfig::default()
        .with_gateway_limits(gateway)
        .unwrap();
    let (served, mut relay, link_id) = setup_confirmed_agent(config, &[]).await;
    let (mut socket, ready) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    let conversation = ready["conversation"].as_str().unwrap().to_owned();
    let token = agent_token(&served, &mut socket, &conversation).await;
    let published = call_tool(
        &served,
        &token,
        "publish_page",
        json!({"kind": "file", "title": "Notes", "content": "x", "format": "text"}),
    )
    .await;
    let text = said(&published);
    let id = text
        .split("Proposed as page ")
        .nth(1)
        .and_then(|rest| rest.split(':').next())
        .unwrap()
        .to_owned();
    let pages = served.gateway.pages.clone().unwrap();
    assert!(pages.draft(&id).is_some(), "held while the proposal waits");
    served
        .gateway
        .assistant()
        .unwrap()
        .sweep(&served.gateway)
        .await;
    assert!(
        pages.draft(&id).is_some(),
        "still claimed before it expires"
    );
    tokio::time::sleep(std::time::Duration::from_millis(1300)).await;
    served
        .gateway
        .assistant()
        .unwrap()
        .sweep(&served.gateway)
        .await;
    assert!(
        pages.draft(&id).is_none(),
        "an expired proposal leaves no draft"
    );
    relay.finished().await;
}

#[tokio::test]
async fn a_permission_card_carries_the_deadline_the_gateway_enforces() {
    let (served, mut relay, link_id) = setup_confirmed_agent(
        own_agent_config(json!({"permission_timeout": 1})),
        &[("FAKE_ASK", "execute")],
    )
    .await;
    let (mut socket, _) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    let asked = now();
    ws_send(&mut socket, json!({"type": "message", "text": "ask me"})).await;
    let card = loop {
        let frame = receive(&mut socket).await;
        if frame["type"] == "entry" && frame["entry"]["role"] == "permission" {
            break frame;
        }
    };
    let seen = now();
    let expires = card["entry"]["data"]["expires_at"]
        .as_f64()
        .expect("the card says when the gateway refuses it");
    assert!(
        expires >= asked + 1.0 && expires <= seen + 1.0,
        "one second after the request was made: {asked} {expires} {seen}"
    );

    // Nobody answers: the gateway refuses at the time the card named.
    let refused = loop {
        let frame = receive(&mut socket).await;
        if frame["type"] == "permission" && frame["permission"]["status"] == "refused" {
            break frame;
        }
    };
    let at = now();
    assert!(
        at >= expires - 0.05,
        "refused {at} before its deadline {expires}"
    );
    assert!(at <= expires + 1.0, "refused {at} long after {expires}");
    assert_eq!(
        refused["permission"]["expires_at"].as_f64(),
        Some(expires),
        "the answer keeps the deadline the card had"
    );
    relay.finished().await;
}

#[tokio::test]
async fn ready_and_a_link_frame_say_whether_the_own_agent_is_reachable() {
    let (served, mut relay, link_id) = setup_confirmed_agent(AssistantConfig::default(), &[]).await;
    let identity = relay.identity.clone();
    let (_, gateway) = new_code(&served, &served.operator).await;
    let (mut socket, ready) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    assert_eq!(ready["link"], "connected");
    let conversation = ready["conversation"].as_str().unwrap().to_owned();

    // The link drops: the open conversation is told, with nothing sent to it.
    relay.finished().await;
    let frame = super::receive_until(&mut socket, |frame| frame["type"] == "link").await;
    assert_eq!(frame.last().unwrap()["link"], "lost");

    // A conversation opened again while it is down says so in its `ready`.
    let (mut again, ready) = open_ws_with_hello(
        &served,
        json!({"type": "hello", "token": &served.operator, "conversation": &conversation}),
    )
    .await;
    assert_eq!(ready["type"], "ready");
    assert_eq!(ready["link"], "lost");

    // It comes back: both are told.
    let mut back = Relay::with_fake_agent(identity, vec![]);
    back.dial(&served, &gateway, Some(Vec::new()));
    let frames = super::receive_until(&mut socket, |frame| frame["type"] == "link").await;
    assert_eq!(frames.last().unwrap()["link"], "connected");
    let frames = super::receive_until(&mut again, |frame| frame["type"] == "link").await;
    assert_eq!(frames.last().unwrap()["link"], "connected");
    back.finished().await;
}
