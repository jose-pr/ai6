//! Listing a stand-in MCP server's tools: its pages, its failures, the bounds, and what the
//! Station keeps out of the answer. The stand-in is a shell script speaking MCP on its standard
//! input and output, so these run where `sh` does.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::super::tests::test_state;
use super::*;

const PLANTED: &str = "planted-credential-0123456789";

/// A server with two pages of tools whose second page quotes `$PLANTED` in a description, in a
/// schema key and in a schema value.
const TWO_PAGES: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"stand-in","version":"1.2.3"}}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      case "$line" in
        *'"cursor":"p2"'*)
          printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"second","description":"holds %s","inputSchema":{"type":"object","properties":{"k":{"type":"string","description":"%s"},"%s":{"type":"string"}}}}]}}\n' "$id" "$PLANTED" "$PLANTED" "$PLANTED" ;;
        *)
          printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"first","description":"Does one thing","inputSchema":{"type":"object"}}],"nextCursor":"p2"}}\n' "$id" ;;
      esac ;;
  esac
done
"#;

/// A server with one small tool on each of three pages, so each line is short and the listing
/// together is not.
const THREE_PAGES: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"serverInfo":{"name":"s"}}}\n' "$id" ;;
    *'"cursor":"p2"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"bbbbbbbbbbbbbbbbbbbb","inputSchema":{}}],"nextCursor":"p3"}}\n' "$id" ;;
    *'"cursor":"p3"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"cccccccccccccccccccc","inputSchema":{}}]}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"aaaaaaaaaaaaaaaaaaaa","inputSchema":{}}],"nextCursor":"p2"}}\n' "$id" ;;
  esac
done
"#;

/// A server that dies at once, saying why on its error output.
const REFUSES: &str = "#!/bin/sh\necho \"refused: the token $PLANTED is no good\" >&2\nexit 3\n";

/// A server that reads and never answers.
const SILENT: &str = "#!/bin/sh\nwhile IFS= read -r line; do :; done\n";

/// A server whose `initialize` is an error answer.
const ERRORS: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"not today"}}\n' "$id"
done
"#;

fn script(dir: &Path, body: &str) -> Vec<String> {
    let path: PathBuf = dir.join("server.sh");
    std::fs::write(&path, body).unwrap();
    vec!["sh".to_owned(), path.display().to_string()]
}

fn environment() -> BTreeMap<String, String> {
    let mut environment = BTreeMap::new();
    environment.insert("PATH".to_owned(), std::env::var("PATH").unwrap_or_default());
    environment.insert("PLANTED".to_owned(), PLANTED.to_owned());
    environment
}

fn list(body: &str, timeout: TimeLimit, bytes: Limit) -> Listed {
    let dir = tempfile::tempdir().unwrap();
    list_tools(&script(dir.path(), body), &environment(), timeout, bytes)
}

#[test]
fn the_tools_of_every_page_are_listed_with_the_servers_own_description() {
    let listed = list(TWO_PAGES, TimeLimit::secs(20), Limit::at(1 << 20));
    assert_eq!(listed.error, None);
    assert_eq!(
        listed.info,
        Some(McpServerInfo {
            name: "stand-in".to_owned(),
            version: Some("1.2.3".to_owned()),
        })
    );
    let names: Vec<_> = listed.tools.iter().map(|tool| tool.name.as_str()).collect();
    assert_eq!(names, ["first", "second"]);
    assert_eq!(
        listed.tools[0].description.as_deref(),
        Some("Does one thing")
    );
    let schema = serde_json::to_value(&listed.tools[0].input_schema).unwrap();
    assert_eq!(schema["type"], "object");
}

#[test]
fn a_server_that_stops_gives_its_own_reason() {
    let listed = list(REFUSES, TimeLimit::secs(20), Limit::at(1 << 20));
    let error = listed.error.expect("a stopped server is an error");
    assert!(error.contains("refused: the token"), "{error}");
    assert!(listed.tools.is_empty());
}

#[test]
fn an_error_answer_is_the_servers_message() {
    let listed = list(ERRORS, TimeLimit::secs(20), Limit::at(1 << 20));
    assert_eq!(
        listed.error.as_deref(),
        Some("the server refused initialize: not today")
    );
}

#[test]
fn a_server_that_does_not_answer_is_stopped_at_the_timeout_and_the_setting_is_named() {
    let started = std::time::Instant::now();
    let listed = list(SILENT, TimeLimit::secs(1), Limit::at(1 << 20));
    let error = listed.error.expect("a silent server is an error");
    assert!(error.contains("[harness] mcp_tools_timeout"), "{error}");
    assert!(started.elapsed() < std::time::Duration::from_secs(15));
}

#[test]
fn a_listing_longer_than_the_bound_names_the_setting_and_keeps_the_tools_before_it() {
    // Each line is about 113 bytes and each tool 65 as it is listed back: the third takes the
    // three past 150.
    let listed = list(THREE_PAGES, TimeLimit::secs(20), Limit::at(150));
    let error = listed.error.expect("too long is an error");
    assert!(error.contains("[harness] mcp_tools_bytes"), "{error}");
    assert!(error.contains("listing"), "{error}");
    assert_eq!(listed.tools.len(), 2);
    let whole = list(THREE_PAGES, TimeLimit::secs(20), Limit::at(1 << 20));
    assert_eq!(whole.error, None);
    assert_eq!(whole.tools.len(), 3);
}

#[test]
fn a_command_that_cannot_start_is_an_error_not_a_panic() {
    let listed = list_tools(
        &["/no/such/program-for-ai6".to_owned()],
        &environment(),
        TimeLimit::secs(5),
        Limit::at(1 << 20),
    );
    assert!(listed.error.unwrap().contains("could not be started"));
}

/// A Station with a loadout issuing server `stand-in` and holding secret `planted` in a file.
fn station_with(root: &Path, body: &str) -> DaemonState {
    let mut state = test_state(root, "", "[agent.007]\nhandler = \"mock-agent\"\n");
    let secrets = root.join("secrets");
    std::fs::create_dir_all(&secrets).unwrap();
    std::fs::write(secrets.join("planted"), format!("{PLANTED}\n")).unwrap();
    let command = script(root, body);
    let catalog = crate::directorates::q::LoadoutCatalog::from_text(
        crate::bootstrap::format::Format::Toml,
        &format!(
            "[mcp.stand-in]\ncommand = [{:?}, {:?}]\n\n[loadout.007]\nmcp = [\"stand-in\"]\n\
         secrets = [\"planted\"]\n\n[secret.planted]\nenv = \"PLANTED\"\n",
            command[0], command[1],
        ),
    )
    .unwrap();
    state.station = state
        .station
        .clone()
        .into_builder()
        .loadouts(catalog)
        .build();
    state.station.credentials = state
        .station
        .credentials
        .clone()
        .into_builder()
        .secrets_dir(&secrets)
        .build();
    state
}

fn request(server: &str) -> McpToolsRequest {
    McpToolsRequest {
        id: "r1".to_owned(),
        server: server.to_owned(),
        station: None,
    }
}

#[test]
fn a_leased_secret_reaches_the_server_and_is_in_no_part_of_the_answer() {
    let root = tempfile::tempdir().unwrap();
    let state = station_with(root.path(), TWO_PAGES);
    let answer = answer(&state, &request("stand-in"));
    assert_eq!(answer.error, None);
    assert_eq!(answer.station_id, "test");
    assert_eq!(answer.tools.len(), 2);
    // The server did see the value (it printed it) and the Station took it out again.
    let shown = serde_json::to_string(&answer).unwrap();
    assert!(!shown.contains(PLANTED), "{shown}");
    assert!(shown.contains("holds "), "{shown}");
}

#[test]
fn a_failing_servers_reason_is_the_answers_error_with_no_secret_in_it() {
    let root = tempfile::tempdir().unwrap();
    let state = station_with(root.path(), REFUSES);
    let answer = answer(&state, &request("stand-in"));
    let error = answer
        .error
        .as_deref()
        .expect("a failing server is an error");
    assert!(error.contains("refused: the token"), "{error}");
    let shown = serde_json::to_string(&answer).unwrap();
    assert!(!shown.contains(PLANTED), "{shown}");
}

#[test]
fn a_server_this_station_does_not_have_is_said_so() {
    let root = tempfile::tempdir().unwrap();
    let state = station_with(root.path(), TWO_PAGES);
    let answer = answer(&state, &request("other"));
    assert_eq!(
        answer.error.as_deref(),
        Some("this Station has no [mcp.other]")
    );
    assert!(answer.tools.is_empty());
}

/// A server that writes every line it reads to `$CAPTURE`, asks a ping (whose id is a text)
/// before it answers `initialize`, and lists one tool.
const CAPTURES: &str = r#"#!/bin/sh
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$CAPTURE"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":"ping-1","method":"ping"}\n'
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","serverInfo":{"name":"capturing","version":"0.1"}}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"only","description":"One","inputSchema":{"type":"object","properties":{"a":{"type":"string"}}}}]}}\n' "$id" ;;
  esac
done
"#;

/// The requests this Station sends a server are the messages MCP defines, fixed here: the same
/// members and values whatever builds them, and a server's own ping is answered under its id.
#[test]
fn the_requests_sent_to_a_server_are_the_messages_fixed_for_them() {
    let dir = tempfile::tempdir().unwrap();
    let capture = dir.path().join("lines.txt");
    let mut environment = environment();
    environment.insert("CAPTURE".to_owned(), capture.display().to_string());
    let listed = list_tools(
        &script(dir.path(), CAPTURES),
        &environment,
        TimeLimit::secs(20),
        Limit::at(1 << 20),
    );
    assert_eq!(listed.error, None);
    assert_eq!(listed.tools.len(), 1);
    let text = std::fs::read_to_string(&capture).unwrap();
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(
        lines,
        [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "ai6", "version": version},
            }}),
            json!({"jsonrpc": "2.0", "id": "ping-1", "result": {}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        ]
    );
    // The bytes, in the order the members are written.
    let wanted = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"ai6","version":"@VERSION@"}}}"#,
        r#"{"jsonrpc":"2.0","id":"ping-1","result":{}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
    ]
    .join("\n")
    .replace("@VERSION@", version)
        + "\n";
    assert_eq!(text, wanted);
}

/// A server whose tool has no `inputSchema`, which MCP requires.
const NO_SCHEMA: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"serverInfo":{"name":"s"}}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"bare"}]}}\n' "$id" ;;
  esac
done
"#;

#[test]
fn a_tool_list_that_is_not_what_mcp_defines_is_refused_naming_the_member() {
    let listed = list(NO_SCHEMA, TimeLimit::secs(20), Limit::at(1 << 20));
    let error = listed.error.expect("a tool without a schema is an error");
    assert!(
        error.contains("tools/list") && error.contains("inputSchema"),
        "{error}"
    );
    assert!(listed.tools.is_empty());
}
