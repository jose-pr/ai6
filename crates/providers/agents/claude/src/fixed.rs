//! Fixed outputs of this handler: the settings and MCP documents it writes into `argv`, the
//! requests it sends and what it reads of Claude Code's lines. Each is a file under
//! `tests/fixed/`, written once by the code as it was before the harness data was typed; a change
//! to one of them is a change to what Claude Code is handed or to what a Run reports.
//! `AI6_BLESS=1 cargo test` rewrites them.

use super::*;
use ai6::RunHook;

pub(crate) fn golden(name: &str, actual: &str) {
    // This test binary and the home directory differ from host to host and build to build.
    let exe = std::env::current_exe().unwrap();
    let exe_dir = exe.parent().unwrap().to_string_lossy().into_owned();
    let actual = actual
        .replace(exe.to_string_lossy().as_ref(), "<exe>")
        .replace(&exe_dir, "<exe-dir>");
    let actual = match std::env::var("HOME") {
        Ok(home) if home.len() > 1 => actual.replace(&home, "<home>"),
        _ => actual,
    };
    let actual = actual.as_str();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixed")
        .join(name);
    if std::env::var_os("AI6_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let held = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{name} is missing"));
    assert_eq!(held, actual, "{name} changed");
}

fn show(argv: &[String]) -> String {
    argv.iter().map(|arg| format!("{arg}\n")).collect()
}

fn hook(event: &str, refuse: bool, timeout: u64) -> RunHook {
    RunHook {
        overlay: "docs@1".to_owned(),
        event: event.to_owned(),
        argv: vec!["/o/docs/run.sh".to_owned(), "--fast".to_owned()],
        root: "/o/docs".to_owned(),
        state: "/state/docs".to_owned(),
        session: "run-1".to_owned(),
        select: (event == "pre-tool").then(|| vec!["shell".to_owned()]),
        sets: vec!["DOCS_TOKEN".to_owned()],
        timeout,
        refuse,
    }
}

fn gate_environment() -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "AI6_CABLE_MCP_URL".to_owned(),
            "https://station.example/mcp".to_owned(),
        ),
        ("AI6_CABLE_MCP_TOKEN".to_owned(), "cable-token".to_owned()),
        (GATE_PROGRAM_ENV.to_owned(), "/opt/ai6/bin/ai6".to_owned()),
    ])
}

fn plugin(skills: bool) -> RunOverlays {
    let mut overlays = RunOverlays {
        hooks: vec![
            hook("pre-tool", true, 10),
            hook("pre-tool", false, 20),
            hook("post-tool", false, 7),
            hook("prompt", true, 3),
            hook("turn-end", false, 4),
            hook("not-an-event", false, 4),
        ],
        ..RunOverlays::default()
    };
    if skills {
        overlays.plugin_dir = Some("/o/plugin".to_owned());
        overlays.skills = vec![ai6::OverlaySkill {
            overlay: "docs@1".to_owned(),
            name: "write".to_owned(),
            description: "Writes.".to_owned(),
            path: "/o/docs/skills/write".to_owned(),
            native: true,
        }];
    }
    overlays
}

#[test]
fn a_missions_settings_are_fixed() {
    let mut text = String::new();
    for (name, environment, overlays) in [
        ("gate only", gate_environment(), RunOverlays::default()),
        ("hooks and gate", gate_environment(), plugin(false)),
        ("skills, hooks and gate", gate_environment(), plugin(true)),
        ("hooks without a gate", BTreeMap::new(), plugin(false)),
        (
            "hooks with a program and no gate",
            BTreeMap::from([(GATE_PROGRAM_ENV.to_owned(), "/opt/ai6/bin/ai6".to_owned())]),
            plugin(true),
        ),
        ("nothing", BTreeMap::new(), RunOverlays::default()),
    ] {
        let mut argv = vec!["claude".to_owned()];
        add_mission_settings(&mut argv, &environment, &overlays);
        text.push_str(&format!("== {name}\n{}", show(&argv)));
    }
    golden("mission_settings.txt", &text);
}

#[test]
fn the_stations_mcp_servers_are_fixed() {
    let mut text = String::new();
    for (name, keys) in [
        ("none", &[][..]),
        ("cables", &["AI6_CABLE_MCP"][..]),
        ("theater", &["AI6_THEATER_MCP"][..]),
        ("both", &["AI6_CABLE_MCP", "AI6_THEATER_MCP"][..]),
    ] {
        let mut environment = BTreeMap::new();
        for key in keys {
            environment.insert(
                format!("{key}_URL"),
                "https://station.example/mcp".to_owned(),
            );
            environment.insert(format!("{key}_TOKEN"), "token".to_owned());
        }
        let mut argv = Vec::new();
        add_mcp(&mut argv, &environment);
        text.push_str(&format!("== {name}\n{}", show(&argv)));
    }
    let mut argv = Vec::new();
    add_answer_only(&mut argv);
    text.push_str(&format!("== answer only\n{}", show(&argv)));
    golden("mcp_servers.txt", &text);
}

fn assistant(policy: &str, hosts: &[&str], scripts: bool) -> AssistantMode {
    AssistantMode {
        interpreters: if scripts {
            vec!["no-such-interpreter".to_owned()]
        } else {
            Vec::new()
        },
        network: ai6::AssistantNetwork {
            policy: policy.to_owned(),
            allowed_hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
            ..Default::default()
        },
        files: vec!["personal".to_owned()],
        read_only: vec!["shared".to_owned(), "AGENTS.md".to_owned()],
        ..AssistantMode::moneypenny()
    }
}

#[test]
fn an_assistants_flags_and_settings_are_fixed() {
    let mut environment = BTreeMap::from([
        (GATE_PROGRAM_ENV.to_owned(), "/opt/ai6/bin/ai6".to_owned()),
        (
            "AI6_MONEYPENNY_MCP_URL".to_owned(),
            "https://x.example/mcp".to_owned(),
        ),
        ("AI6_MONEYPENNY_MCP_TOKEN".to_owned(), "token".to_owned()),
        ("ANTHROPIC_API_KEY".to_owned(), "model-key".to_owned()),
        ("LANG".to_owned(), "C".to_owned()),
        (
            "CLAUDE_CONFIG_DIR".to_owned(),
            "/work/conv.config".to_owned(),
        ),
        ("CLAUDE_CODE_TMPDIR".to_owned(), "/work/conv.tmp".to_owned()),
    ]);
    let mut text = String::new();
    let mut open = assistant("open", &[], true);
    open.network.denied = vec!["metadata".to_owned(), "192.0.2.7".to_owned()];
    let mut unsandboxed = assistant("limited", &["docs.python.org"], true);
    unsandboxed.unsandboxed = true;
    let mut skills = assistant("denied", &[], true);
    skills.skills = vec!["write".to_owned()];
    skills.skills_dir = Some("/o/skills".to_owned());
    skills.skill_commands = false;
    for (name, mode) in [
        (
            "limited with hosts and scripts",
            assistant("limited", &["docs.python.org", "*.pypi.org"], true),
        ),
        ("open with a deny list and scripts", open),
        ("unsandboxed scripts", unsandboxed),
        ("denied with scripts and skills", skills),
        (
            "limited without scripts",
            assistant("limited", &["docs.python.org"], false),
        ),
        ("denied without scripts", assistant("denied", &[], false)),
    ] {
        let mut argv = Vec::new();
        add_assistant(&mut argv, &environment, "/work/conv", &mode).unwrap();
        text.push_str(&format!("== {name}\n{}", show(&argv)));
    }
    environment.remove(GATE_PROGRAM_ENV);
    environment.insert(
        "AI6_MONEYPENNY_MCP_URL".to_owned(),
        "https://x.example/mcp".to_owned(),
    );
    golden("assistant_flags.txt", &text);
}

#[test]
fn the_request_for_the_models_is_fixed() {
    let request = serde_json::to_string(&InitializeRequest::new(MODELS_REQUEST)).unwrap();
    golden("models_request.txt", &format!("{request}\n"));
}

#[test]
fn the_model_listing_bytes_and_choice_rules_are_fixed() {
    let mut text = listing::request_line(&InitializeRequest::new(MODELS_REQUEST)).unwrap();
    for raw in [
        r#"{"type":"control_response","response":{"subtype":"success","response":{"models":[{"value":"opus","displayName":"Opus","resolvedModel":"claude-opus","supportsEffort":false},{"value":"opus","supportsEffort":true,"supportedEffortLevels":[3,"high"]},{"value":"plain","supportsEffort":"true","supportedEffortLevels":["low"]},"junk",{"value":7}]}}}"#,
        r#"{"type":"control_response","response":{"subtype":"success","response":{"models":[]}}}"#,
        r#"{"type":"control_response","response":{"subtype":"success","response":{"models":7}}}"#,
        r#"{"type":"control_response","response":{"subtype":"error"}}"#,
    ] {
        let answer: InitializeAnswer = serde_json::from_str(raw).unwrap();
        text.push_str(&format!("{:?}\n", models_of(&answer)));
    }
    golden("listing-wire.txt", &text);
}

/// Lines as Claude Code writes them, and the odd ones a reader of them meets.
const LINES: &[&str] = &[
    r#"{"type":"system","subtype":"init","session_id":"s-1","model":"m"}"#,
    r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hello"}]}}"#,
    r#"{"type":"assistant","message":{"content":[{"type":"text","text":"a"},{"type":"tool_use","name":"Read"},{"type":"server_tool_use","name":"advisor"},{"type":"mcp_tool_use","name":"echo"},{"type":"tool_use"},{"name":"x"},"text",7,null]}}"#,
    r#"{"type":"assistant","message":{"content":"plain"}}"#,
    r#"{"type":"assistant","message":"nope"}"#,
    r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"hm"},{"type":"web_search_tool_result"},{"type":"x","name":"y"},{"type":3}]}}"#,
    r#"{"type":"stream_event","event":{"delta":{"text":"delta"}}}"#,
    r#"{"type":"stream_event","event":{"delta":"no"}}"#,
    r#"{"type":"stream_event","event":7}"#,
    r#"{"type":"result","result":"done","usage":{"input_tokens":1,"output_tokens":2,"cache_read_input_tokens":3,"cache_creation_input_tokens":4},"total_cost_usd":0.0123}"#,
    r#"{"type":"result","result":"done","usage":{"input_tokens":1.5,"output_tokens":-2,"cache_read_input_tokens":"3"},"total_cost_usd":2}"#,
    r#"{"type":"result","result":"done","usage":null}"#,
    r#"{"type":"result","result":"done","usage":7,"total_cost_usd":"x"}"#,
    r#"{"type":"result","result":"done","total_cost_usd":null}"#,
    r#"{"type":"result","subtype":"error_max_turns","errors":["one","two",3]}"#,
    r#"{"type":"result","subtype":"success","is_error":true,"result":"not logged in"}"#,
    r#"{"type":"result","subtype":"success","is_error":"yes","errors":"x"}"#,
    r#"{"type":"result","subtype":"error_during_execution","result":7,"errors":[]}"#,
    r#"{"type":"result","result":"ok","permission_denials":[{"tool_name":"Bash","tool_input":{"command":"ls","path":"/p"}},{"tool_name":"Read","tool_input":{"file_path":"/f"}},{"tool_name":"Bash","tool_input":{"command":7,"url":"u"}},{"tool_name":"Edit","tool_input":"x"},{"tool_name":"Skip"},{"tool_input":{"path":"/q"}},3]}"#,
    r#"{"type":"result","result":"ok","permission_denials":{"tool_name":"Bash"}}"#,
    r#"{"type":"result","result":"ok","permission_denials":[]}"#,
    r#"{"type":"rate_limit_event","rate_limit_info":{"rateLimitType":"five_hour","utilization":0.42,"resetsAt":1790000000,"status":"allowed_warning"}}"#,
    r#"{"type":"rate_limit_event","rate_limit_info":{"rateLimitType":"seven_day","utilization":1.5,"resetsAt":1790000000000,"status":"rejected"}}"#,
    r#"{"type":"rate_limit_event","rate_limit_info":{"utilization":"x","resetsAt":1.5,"status":"allowed"}}"#,
    r#"{"type":"rate_limit_event","rate_limit_info":7}"#,
    r#"{"type":"rate_limit_event","rate_limit_info":null}"#,
    r#"{"type":"rate_limit_event"}"#,
    r#"{"type":"system","subtype":"api_retry","error":"hi"}"#,
    r#"{"type":"error","error":"boom"}"#,
    r#"{"type":"user","message":{"role":"user"}}"#,
    r#"{"type":"control_response","response":{"subtype":"error","error":"no turn"}}"#,
    r#"{"type":"control_response","response":{"subtype":"error","error":7}}"#,
    r#"{"type":"control_response","response":{"subtype":"success"}}"#,
    r#"{"type":"control_response","response":"x"}"#,
    r#"{"type":"control_response"}"#,
    r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"auto","pre_tokens":9000,"post_tokens":1200}}"#,
    r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":3,"pre_tokens":"9","post_tokens":-1}}"#,
    r#"{"type":"system","subtype":"compact_boundary","compact_metadata":7}"#,
    r#"{"type":"system","subtype":"compact_boundary"}"#,
    r#"{"type":"system","subtype":"status","compact_result":"failed","compact_error":"too big"}"#,
    r#"{"type":"system","subtype":"status","compact_result":"failed"}"#,
    r#"{"type":"system","subtype":"status","compact_result":"failed","compact_error":4}"#,
    r#"{"type":"system","subtype":"status","compact_result":"ok"}"#,
    r#"{"type":"conversation_reset","trigger":"clear"}"#,
    r#"{"type":"conversation_reset"}"#,
    r#"{"type":"conversation_reset","trigger":1}"#,
    r#"{"type":4}"#,
    r#"{"subtype":"x"}"#,
    r#"{}"#,
    r#"[1,2]"#,
    r#""text""#,
    r#"null"#,
    r#"{"type":"result","result":"You've hit your limit · resets 3am"}"#,
    r#"{"type":"assistant","error":"rate_limit","message":{"content":[{"type":"text","text":"You've hit your limit · resets 3am"}]}}"#,
];

#[test]
fn what_is_read_of_claude_codes_lines_is_fixed() {
    let mut text = String::new();
    for line in LINES {
        let value: Value = serde_json::from_str(line).unwrap();
        let parsed = read_line(&value);
        text.push_str(&format!("== {line}\n"));
        text.push_str(&format!(
            "event {:?}\n",
            decoded(&value, line.as_bytes().to_vec())
        ));
        text.push_str(&format!("session {:?}\n", session_event(&parsed)));
        text.push_str(&format!("denials {:?}\n", decode_denials(&parsed)));
        text.push_str(&format!("blocks {:?}\n", unexpected_blocks(&parsed)));
        text.push_str(&format!("quota {:?}\n", decode_quota(&parsed)));
        text.push_str(&format!("report {:?}\n", decode_report(&parsed)));
        text.push_str(&format!("tools {:?}\n", decode_tools(&parsed)));
    }
    golden("lines.txt", &text);
}
