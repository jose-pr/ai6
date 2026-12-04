//! Her Cable tools on a person's own agent: offered there and nowhere else, sent only once the
//! person confirms, and held to what the person may do at each call.

use std::sync::Arc;

use ai6::{ConfigProvider, ConfigRecord, SqlProvider};
use serde_json::{Value, json};

use super::own_agent::{
    agent_token, open_ws_with_hello, own_agent_hello, setup_agent_with_roster, ws_send,
};
use super::{Served, accepted, audits, call_tool, mcp, said};
use crate::moneypenny::AssistantConfig;

const CABLE_TOOLS: [&str; 3] = ["cable_discover", "cable_read", "propose_cable"];

/// Operation G with Agents 007 and 008.
fn roster() -> (tempfile::TempDir, Arc<dyn ConfigProvider>) {
    let directory = tempfile::tempdir().unwrap();
    let location = format!("sqlite:{}", directory.path().join("roster.db").display());
    let source = Arc::new(SqlProvider::open(&location).unwrap());
    source
        .put(
            ConfigRecord::Operation,
            &ai6::ConfigScope::Global,
            "G",
            &crate::rec(json!({"roster": ["007", "008"]})),
        )
        .unwrap();
    for agent in ["007", "008"] {
        source
            .put(
                ConfigRecord::Agent,
                &ai6::ConfigScope::Global,
                agent,
                &crate::rec(json!({"handler": "mock-agent", "priority": 1})),
            )
            .unwrap();
    }
    // The operator's Cable policy: deny by default: she discovers and sends to 008 on the Registry's station only.
    source
        .put(
            ConfigRecord::Cables,
            &ai6::ConfigScope::Global,
            "settings",
            &crate::rec(json!({"grants": [
                {"agent": "moneypenny", "action": "discover", "scope": "station", "name": "registry"},
                {"agent": "008", "action": "receive", "scope": "station", "name": "registry"},
                {"agent": "moneypenny", "action": "send", "scope": "station", "name": "registry"},
            ]})),
        )
        .unwrap();
    (directory, source)
}

async fn names_of(served: &Served, token: &str) -> Vec<String> {
    let listed = mcp(served, token, "tools/list", json!({}))
        .await
        .json::<Value>()
        .await
        .unwrap();
    listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

/// A served gateway with a confirmed own agent, an open conversation on it and that
/// conversation's tool token.
async fn own_agent() -> (
    Served,
    super::links::Relay,
    super::Socket,
    String,
    tempfile::TempDir,
) {
    let (directory, source) = roster();
    let (served, relay, link_id) =
        setup_agent_with_roster(AssistantConfig::default(), &[], Some(source)).await;
    let (mut socket, ready) = open_ws_with_hello(&served, own_agent_hello(&served, &link_id)).await;
    let conversation = ready["conversation"].as_str().unwrap().to_owned();
    let token = agent_token(&served, &mut socket, &conversation).await;
    (served, relay, socket, token, directory)
}

#[tokio::test]
async fn the_cable_tools_are_listed_on_an_own_agent_and_absent_on_a_pool_conversation() {
    let (served, mut relay, _socket, token, _roster) = own_agent().await;
    let own = names_of(&served, &token).await;
    for tool in CABLE_TOOLS {
        assert!(
            own.iter().any(|name| name == tool),
            "{tool} on an own agent"
        );
    }

    // Their input schemas are derived from the argument structs, closed and typed. The pool
    // listing fixed in `mcp_input_schemas.json` is deliberately not extended: these tools are
    // not on it.
    let listed = mcp(&served, &token, "tools/list", json!({}))
        .await
        .json::<Value>()
        .await
        .unwrap();
    let schema = |name: &str| {
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap()["inputSchema"]
            .clone()
    };
    for (name, required, properties) in [
        ("cable_discover", json!(["operation"]), json!(["operation"])),
        (
            "cable_read",
            json!(["operation"]),
            json!(["limit", "operation"]),
        ),
        (
            "propose_cable",
            json!(["body", "operation", "scope"]),
            json!(["body", "operation", "scope", "target", "ttl_seconds"]),
        ),
    ] {
        let schema = schema(name);
        assert_eq!(schema["additionalProperties"], false, "{name}");
        let mut wanted: Vec<&str> = schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field.as_str().unwrap())
            .collect();
        wanted.sort_unstable();
        assert_eq!(json!(wanted), required, "{name}");
        let mut keys: Vec<&String> = schema["properties"].as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(json!(keys), properties, "{name}");
    }
    assert!(schema("propose_cable")["properties"]["scope"].is_object());
    let (_app, job) = accepted(&served, &served.operator, "Ask 008 about the build.").await;
    let pool = names_of(&served, &job.mcp_token).await;
    for tool in CABLE_TOOLS {
        assert!(
            !pool.iter().any(|name| name == tool),
            "{tool} on a pool one"
        );
        let refused = call_tool(&served, &job.mcp_token, tool, json!({"operation": "G"})).await;
        assert_eq!(refused["isError"], true, "{refused}");
        assert!(
            said(&refused).contains("There is no tool named"),
            "{refused}"
        );
    }
    relay.finished().await;
}

#[tokio::test]
async fn an_own_agent_discovers_and_reads_through_the_relay_as_the_person_allows() {
    let (served, mut relay, _socket, token, _roster) = own_agent().await;
    let found = call_tool(&served, &token, "cable_discover", json!({"operation": "G"})).await;
    assert_eq!(found["isError"], false, "{found}");
    assert!(said(&found).contains("008"), "{found}");
    let read = call_tool(
        &served,
        &token,
        "cable_read",
        json!({"operation": "G", "limit": 5}),
    )
    .await;
    assert_eq!(read["isError"], false, "{read}");

    // An Operation the person holds nothing in, and one they once did, are refused at the call.
    let elsewhere = call_tool(&served, &token, "cable_discover", json!({"operation": "Z"})).await;
    assert_eq!(elsewhere["isError"], true, "{elsewhere}");
    served.denied.lock().unwrap().push("cable.read".to_owned());
    let revoked = call_tool(&served, &token, "cable_read", json!({"operation": "G"})).await;
    assert_eq!(revoked["isError"], true, "{revoked}");
    served.denied.lock().unwrap().clear();
    served.denied.lock().unwrap().push("cable.send".to_owned());
    served.denied.lock().unwrap().push("cable.read".to_owned());
    let revoked = call_tool(&served, &token, "cable_discover", json!({"operation": "G"})).await;
    assert_eq!(revoked["isError"], true, "{revoked}");
    relay.finished().await;
}

/// The proposal the app is shown after `propose_cable`.
async fn shown(socket: &mut super::Socket) -> Value {
    let frames = super::receive_until(socket, |frame| {
        frame["type"] == "entry" && frame["entry"]["role"] == "proposal"
    })
    .await;
    frames.last().unwrap()["entry"]["data"].clone()
}

async fn settled(socket: &mut super::Socket, proposal: &Value) -> Value {
    super::receive_until(socket, |frame| {
        frame["type"] == "proposal"
            && frame["proposal"]["id"] == proposal["id"]
            && frame["proposal"]["status"] != "confirming"
    })
    .await
    .last()
    .unwrap()["proposal"]
        .clone()
}

fn propose_args() -> Value {
    json!({"operation": "G", "scope": "agent", "target": "008", "body": "Deploy now."})
}

#[tokio::test]
async fn a_cable_with_a_hidden_character_is_refused_before_it_is_shown() {
    let (served, _relay, _socket, token, _roster) = own_agent().await;
    for hidden in ["\u{202E}", "\u{200B}", "\u{E0041}"] {
        let mut args = propose_args();
        args["body"] = json!(format!("Deploy{hidden} now."));
        let refused = call_tool(&served, &token, "propose_cable", args).await;
        assert_eq!(refused["isError"], true, "{refused}");
        assert!(
            said(&refused).contains("hidden character"),
            "{}",
            said(&refused)
        );
    }
    let plain = call_tool(&served, &token, "propose_cable", propose_args()).await;
    assert_eq!(plain["isError"], false, "{plain}");
}

#[tokio::test]
async fn a_cable_is_sent_only_after_the_person_confirms_it() {
    let (served, mut relay, mut socket, token, _roster) = own_agent().await;
    let proposed = call_tool(&served, &token, "propose_cable", propose_args()).await;
    assert_eq!(proposed["isError"], false, "{proposed}");
    assert!(said(&proposed).contains("Nothing was sent"), "{proposed}");
    let proposal = shown(&mut socket).await;
    assert_eq!(proposal["status"], "pending");
    assert_eq!(proposal["request"]["path"], "agent:008");
    assert_eq!(proposal["request"]["body"]["body"], "Deploy now.");
    assert_eq!(
        proposal["needs"],
        json!({"action": "cable.send", "on": "operation:G"})
    );
    assert!(
        audits(&served, "cable.send").is_empty(),
        "nothing sent unseen"
    );

    ws_send(
        &mut socket,
        json!({"type": "confirm", "proposal": proposal["id"]}),
    )
    .await;
    let done = settled(&mut socket, &proposal).await;
    assert_eq!(done["status"], "done", "{done}");
    let sent = audits(&served, "cable.send");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        sent[0].actor, "operator-007",
        "audited as the person it acts for"
    );
    assert_eq!(audits(&served, "moneypenny.cable.sent").len(), 1);

    // Confirming again sends nothing more.
    ws_send(
        &mut socket,
        json!({"type": "confirm", "proposal": proposal["id"]}),
    )
    .await;
    assert_eq!(audits(&served, "cable.send").len(), 1);
    relay.finished().await;
}

#[tokio::test]
async fn a_cable_the_person_may_no_longer_send_is_refused_when_they_confirm_it() {
    let (served, mut relay, mut socket, token, _roster) = own_agent().await;
    let proposed = call_tool(&served, &token, "propose_cable", propose_args()).await;
    assert_eq!(proposed["isError"], false, "{proposed}");
    let proposal = shown(&mut socket).await;

    // Refused at the proposal too, for an Operation the person holds nothing in.
    let elsewhere = call_tool(
        &served,
        &token,
        "propose_cable",
        json!({"operation": "Z", "scope": "global", "body": "Hello."}),
    )
    .await;
    assert_eq!(elsewhere["isError"], true, "{elsewhere}");

    served.denied.lock().unwrap().push("cable.send".to_owned());
    ws_send(
        &mut socket,
        json!({"type": "confirm", "proposal": proposal["id"]}),
    )
    .await;
    let done = settled(&mut socket, &proposal).await;
    assert_ne!(done["status"], "done", "{done}");
    assert!(audits(&served, "cable.send").is_empty());
    assert!(audits(&served, "moneypenny.cable.sent").is_empty());
    let denied = call_tool(&served, &token, "propose_cable", propose_args()).await;
    assert_eq!(denied["isError"], true, "{denied}");
    relay.finished().await;
}

#[tokio::test]
async fn a_cable_into_an_operation_no_station_runs_is_refused_when_they_confirm_it() {
    use ai6::directorates::registry::backend::StationStore;

    let (served, mut relay, mut socket, token, _roster) = own_agent().await;
    let proposed = call_tool(&served, &token, "propose_cable", propose_args()).await;
    assert_eq!(proposed["isError"], false, "{proposed}");
    let proposal = shown(&mut socket).await;

    // The role policy still allows `cable.send` on Operation G, but no Station runs it now, so
    // the person holds no Cable grant there: only the grants check at confirm catches that.
    for station in ["hq", "worker"] {
        served
            .registry
            .check_in(
                station,
                serde_json::from_value(json!({"operations": [], "capacity": 4, "running": 0}))
                    .unwrap(),
            )
            .unwrap();
    }
    ws_send(
        &mut socket,
        json!({"type": "confirm", "proposal": proposal["id"]}),
    )
    .await;
    let done = settled(&mut socket, &proposal).await;
    assert_ne!(done["status"], "done", "{done}");
    assert!(audits(&served, "cable.send").is_empty());
    assert!(audits(&served, "moneypenny.cable.sent").is_empty());
    relay.finished().await;
}

#[tokio::test]
async fn her_guides_are_served_on_an_own_agent_too_and_an_unlisted_name_is_refused() {
    let (served, mut relay, _socket, token, _roster) = own_agent().await;
    let rpc = |method: &'static str, params: Value| {
        let (served, token) = (&served, token.clone());
        async move {
            mcp(served, &token, method, params)
                .await
                .json::<Value>()
                .await
                .unwrap()
        }
    };
    let listed = rpc("prompts/list", json!({})).await;
    let names: Vec<&str> = listed["result"]["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|prompt| prompt["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), super::super::guide::GUIDES.len());
    let got = rpc("prompts/get", json!({"name": names[0]})).await;
    assert!(got["result"]["messages"][0]["content"]["text"].is_string());
    let resources = rpc("resources/list", json!({})).await;
    let uri = resources["result"]["resources"][0]["uri"].as_str().unwrap();
    let read = rpc("resources/read", json!({"uri": uri})).await;
    assert!(read["result"]["contents"][0]["text"].is_string());
    let refused = rpc("resources/read", json!({"uri": "ai6-guide://secrets"})).await;
    assert_eq!(refused["error"]["code"], -32002, "{refused}");
    relay.finished().await;
}
