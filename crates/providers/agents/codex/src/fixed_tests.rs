//! Fixed outputs of this handler: what it asks of the app server, the policy it starts a thread
//! with and what it reads of the app server's messages. Each is a file under `tests/fixed/`,
//! written once by the code as it was before the harness data was typed.
//! `AI6_BLESS=1 cargo test` rewrites them.

use super::*;

pub(crate) fn golden(name: &str, actual: &str) {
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

#[test]
fn what_the_handler_asks_of_the_app_server_is_fixed() {
    let mut text = String::new();
    let mut line = |request: String| text.push_str(&format!("{request}\n"));
    line(serde_json::to_string(&listing_initialize()).unwrap());
    line(serde_json::to_string(&listing_initialized()).unwrap());
    line(serde_json::to_string(&listing_models()).unwrap());
    line(serde_json::to_string(&listing_threads()).unwrap());
    line(serde_json::to_string(&compact_params("thread-1")).unwrap());
    golden(
        "requests.txt",
        &text.replace(env!("CARGO_PKG_VERSION"), "<version>"),
    );
}

#[test]
fn the_listing_requests_as_written_are_fixed() {
    let text = [
        listing::request_line(&listing_initialize()).unwrap(),
        listing::request_line(&listing_initialized()).unwrap(),
        listing::request_line(&listing_models()).unwrap(),
        listing::request_line(&listing_threads()).unwrap(),
    ]
    .concat();
    golden(
        "listing-wire.txt",
        &text.replace(env!("CARGO_PKG_VERSION"), "<version>"),
    );
}

#[test]
fn the_model_listing_choice_rules_are_fixed() {
    let mut text = String::new();
    for raw in [
        r#"{"id":2,"result":{"data":[{"id":"fallback","model":7,"hidden":"true","displayName":7,"description":"listed","supportedReasoningEfforts":[{"reasoningEffort":7},{"reasoningEffort":"low"}]}, {"model":"hidden","hidden":true}, {"model":"preferred","id":"other","displayName":"preferred"}, "junk", {"id":7}]}}"#,
        r#"{"id":2,"result":{"data":[]}}"#,
        r#"{"id":2,"result":{"data":{}}}"#,
        r#"{"id":2,"error":{"message":"unknown method"}}"#,
    ] {
        let answer: Reply<ModelList> = serde_json::from_str(raw).unwrap();
        text.push_str(&format!("{:?}\n", models_of(&answer)));
    }
    golden("models.txt", &text);
}

fn environments() -> [(&'static str, std::collections::BTreeMap<String, String>); 3] {
    let cable = std::collections::BTreeMap::from([
        (
            "AI6_CABLE_MCP_URL".to_owned(),
            "https://station.example/mcp".to_owned(),
        ),
        ("AI6_CABLE_MCP_TOKEN".to_owned(), "token".to_owned()),
    ]);
    let mut remote = cable.clone();
    remote.insert(
        "AI6_THEATER_MCP_URL".to_owned(),
        "https://theater.example/mcp".to_owned(),
    );
    remote.insert("AI6_THEATER_MCP_TOKEN".to_owned(), "theater".to_owned());
    [
        ("no station", std::collections::BTreeMap::new()),
        ("gated", cable),
        ("remote hands", remote),
    ]
}

#[test]
fn the_policy_a_thread_starts_with_is_fixed() {
    let mut text = String::new();
    for (name, environment) in environments() {
        for answer_only in [false, true] {
            for scripts in [Scripts::None, Scripts::Sandboxed, Scripts::Unsandboxed] {
                for desk in [false, true] {
                    text.push_str(&format!(
                        "{name} answer_only={answer_only} {scripts:?} desk={desk}: {}\n",
                        policy_text(&environment, answer_only, scripts, desk)
                    ));
                }
            }
        }
    }
    golden("policies.txt", &text);
}

/// The listed threads, as the app server answers `thread/list`.
const THREADS: &[&str] = &[
    r#"{"id":3,"result":{"data":[{"id":"t1","name":"A name","preview":"p","cwd":"/work","updatedAt":1790000000},{"id":"t2","preview":"only a preview","updatedAt":"2026-12-03T10:00:00Z"},{"id":"t3","name":"","preview":"","cwd":7,"updatedAt":1.5},{"id":4,"name":"no text id"},{"name":"no id"},{"id":"t5","updatedAt":null},{"id":"t6","updatedAt":[1]},"junk"],"nextCursor":"more"}}"#,
    r#"{"id":3,"result":{"data":[],"nextCursor":""}}"#,
    r#"{"id":3,"result":{"data":[{"id":"t1"}],"nextCursor":7}}"#,
    r#"{"error":{"code":-32601,"message":"no such method"}}"#,
    r#"{"error":{"code":-32601}}"#,
    r#"{"id":3,"result":{"data":{}}}"#,
    r#"{"id":3,"result":7}"#,
    r#"{}"#,
];

#[test]
fn the_threads_listed_are_read_as_they_were() {
    let mut text = String::new();
    for answer in THREADS {
        let answer: Value = serde_json::from_str(answer).unwrap();
        for version in [None, Some("0.166.0")] {
            text.push_str(&format!(
                "{answer} {version:?}\n  {:?}\n",
                sessions_of(
                    &ThreadList::deserialize(&answer).unwrap_or_default(),
                    version
                )
            ));
        }
    }
    golden("threads.txt", &text);
}

/// Messages as the app server writes them, and the odd ones a reader of them meets.
const LINES: &[&str] = &[
    r#"{"method":"item/agentMessage/delta","params":{"delta":"hello"}}"#,
    r#"{"method":"item/agentMessage/delta","params":{"delta":7}}"#,
    r#"{"method":"item/completed","params":{"item":{"type":"agentMessage","text":"whole"}}}"#,
    r#"{"method":"item/completed","params":{"item":{"type":"agentMessage","text":7},"delta":"d"}}"#,
    r#"{"method":"item/started","params":{"item":{"type":"commandExecution","id":"c1","command":"ls -l"}}}"#,
    r#"{"method":"item/started","params":{"item":{"type":"fileChange","id":"f1","changes":[{"path":"a.rs"},{"path":"b.rs"},{"path":4},{},"x"]}}}"#,
    r#"{"method":"item/started","params":{"item":{"type":"webSearch","id":"w1"}}}"#,
    r#"{"method":"item/started","params":{"item":{"type":"mcpToolCall","tool":"board","server":"moneypenny"}}}"#,
    r#"{"method":"item/started","params":{"item":{"type":"dynamicToolCall","tool":7}}}"#,
    r#"{"method":"item/started","params":{"item":{"type":"mcpToolCall"}}}"#,
    r#"{"method":"item/started","params":{"item":"junk"}}"#,
    r#"{"method":"item/started","params":7}"#,
    r#"{"method":"item/started"}"#,
    r#"{"method":"item/completed","params":{"item":{"type":"contextCompaction"}}}"#,
    r#"{"id":9,"method":"item/commandExecution/requestApproval","params":{"itemId":"c1","command":"ls"}}"#,
    r#"{"id":10,"method":"item/fileChange/requestApproval","params":{"itemId":"f1"}}"#,
    r#"{"id":11,"method":"item/tool/requestUserInput","params":{}}"#,
    r#"{"id":"s","method":"account/chatgptAuthTokens/refresh"}"#,
    r#"{"id":2,"result":{"ok":true}}"#,
    r#"{"method":"turn/completed","params":{}}"#,
    r#"{"method":"turn/completed","params":{"turn":{"error":{"message":"turn said"}}}}"#,
    r#"{"method":"turn/failed","params":{"error":{"message":"params said"}}}"#,
    r#"{"method":"turn/failed","params":{"turn":{"error":{"message":9}},"error":{"message":"hidden"}}}"#,
    r#"{"method":"turn/failed","params":{"turn":{"error":"x"},"error":{"message":"second"}}}"#,
    r#"{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":{"inputTokens":100,"cachedInputTokens":30,"outputTokens":20,"totalTokens":120},"total":{"inputTokens":9999}}}}"#,
    r#"{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":{"inputTokens":10,"cachedInputTokens":30,"outputTokens":-1,"totalTokens":1.5}}}}"#,
    r#"{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":7}}}"#,
    r#"{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":null}}}"#,
    r#"{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"inputTokens":1}}}}"#,
    r#"{"method":"account/rateLimits/updated","params":{"rateLimits":{"primary":{"usedPercent":42.5,"windowDurationMins":300,"resetsAt":1790000000},"secondary":{"usedPercent":100,"windowDurationMins":10080,"resetsAt":1790500000}}}}"#,
    r#"{"method":"account/rateLimits/updated","params":{"rateLimits":{"primary":{"usedPercent":100.0,"windowDurationMins":60,"resetsAt":1790000100},"secondary":{"usedPercent":150,"resetsAt":1790000200}}}}"#,
    r#"{"method":"account/rateLimits/updated","params":{"rateLimits":{"primary":{"usedPercent":"x","windowDurationMins":1.5,"resetsAt":1.5},"secondary":7}}}"#,
    r#"{"method":"account/rateLimits/updated","params":{"rateLimits":{"primary":{"windowDurationMins":-5,"usedPercent":-3},"secondary":{"usedPercent":1e3,"windowDurationMins":18446744073709551615}}}}"#,
    r#"{"method":"account/rateLimits/updated","params":{"rateLimits":7}}"#,
    r#"{"method":"account/rateLimits/updated","params":{}}"#,
    r#"{"method":"error","params":{"error":{"message":"You've hit your usage limit.","codexErrorInfo":"usageLimitExceeded","resetsAt":1790000000},"willRetry":false}}"#,
    r#"{"method":"error","params":{"error":{"message":"too many requests, try again in 90 seconds","codexErrorInfo":"rate_limit_exceeded"}}}"#,
    r#"{"method":"error","params":{"error":{"message":"boom"},"willRetry":true}}"#,
    r#"{"method":7,"params":{}}"#,
    r#"{"method":"unknown/thing","params":{"x":1}}"#,
    r#"{"params":{}}"#,
    r#"{}"#,
    r#"[1,2]"#,
    r#""text""#,
    r#"null"#,
];

fn lines() -> Vec<(&'static str, Value)> {
    LINES
        .iter()
        .map(|line| (*line, serde_json::from_str(line).unwrap()))
        .collect()
}

#[test]
fn what_is_read_of_the_app_servers_messages_is_fixed() {
    let hint = {
        let mut hint = LimitHit::new(0);
        hint.resets_at = Some(1_790_000_999);
        hint.bucket = Some("five_hour".to_owned());
        hint
    };
    let mut text = String::new();
    for (line, message) in lines() {
        text.push_str(&format!("== {line}\n"));
        text.push_str(&format!("event {:?}\n", decoded(&message, None)));
        text.push_str(&format!("hinted {:?}\n", decoded(&message, Some(&hint))));
        text.push_str(&format!("exhausted {:?}\n", exhausted(&message)));
        text.push_str(&format!("quota {:?}\n", quota_of(&message)));
        text.push_str(&format!("report {:?}\n", report_of(&message)));
        text.push_str(&format!("tools {:?}\n", tools_of(&message)));
        text.push_str(&format!("started {:?}\n", started_of(&message)));
    }
    golden("lines.txt", &text);
}

fn restrictions() -> Vec<(&'static str, Restriction)> {
    vec![
        ("nothing", Restriction::default()),
        (
            "server",
            Restriction {
                servers: vec!["moneypenny".to_owned()],
                ..Restriction::default()
            },
        ),
        (
            "commands",
            Restriction {
                commands: true,
                ..Restriction::default()
            },
        ),
        (
            "files",
            Restriction {
                file_changes: true,
                asks_file_changes: true,
                ..Restriction::default()
            },
        ),
    ]
}

#[test]
fn what_a_restricted_thread_may_not_do_is_fixed() {
    let mut text = String::new();
    for (name, restriction) in restrictions() {
        for (line, message) in lines() {
            text.push_str(&format!(
                "{name} {line}\n  {:?}\n",
                forbidden(&message, &restriction)
            ));
        }
    }
    golden("restricted.txt", &text);
}

/// What `Shared::line` tells of a run of messages, with and without a gate's holds.
#[test]
fn the_events_of_a_run_of_messages_are_fixed() {
    let mut text = String::new();
    for (name, restricted, reports_commands) in [
        ("plain", None, false),
        ("scripts", None, true),
        (
            "restricted",
            Some(Restriction {
                servers: vec!["moneypenny".to_owned()],
                commands: true,
                ..Restriction::default()
            }),
            false,
        ),
    ] {
        let shared = Shared::new(
            None,
            restricted,
            reports_commands,
            std::path::PathBuf::from("/work"),
            Arc::new(Link::default()),
        );
        shared.compaction_asked();
        text.push_str(&format!("== {name}\n"));
        for (line, message) in lines() {
            let kept = shared.line(&read_message(&message), |hint| driver_event(&message, hint));
            let events: Vec<AgentEvent> = shared.events.lock().unwrap().drain(..).collect();
            text.push_str(&format!("{line}\n  keeps={kept} {events:?}\n"));
        }
        text.push_str(&format!(
            "spent {:?}\nexhausted {:?}\n",
            shared.spent.lock().unwrap(),
            shared.exhausted.lock().unwrap()
        ));
    }
    golden("run.txt", &text);
}

fn exhausted(message: &Value) -> Option<LimitHit> {
    exhausted_window(&read_message(message))
}

fn quota_of(message: &Value) -> Vec<Bucket> {
    decode_quota(&read_message(message))
}

fn report_of(message: &Value) -> Option<UsageReport> {
    decode_report(&read_message(message))
}

fn tools_of(message: &Value) -> Vec<String> {
    decode_tools(&read_message(message))
}

fn started_of(message: &Value) -> Option<String> {
    started_item(&read_message(message)).map(str::to_owned)
}

fn forbidden(message: &Value, restriction: &Restriction) -> Option<String> {
    forbidden_use(&read_message(message), restriction)
}

fn policy_text(
    environment: &std::collections::BTreeMap<String, String>,
    answer_only: bool,
    scripts: Scripts,
    desk: bool,
) -> String {
    let mut params = ThreadPolicy::default();
    set_approval_policy(&mut params, environment, answer_only, scripts, desk);
    format!(
        "sandbox={} approvalPolicy={} config={}",
        show(&params.sandbox),
        show(&params.approval_policy),
        show(&params.config)
    )
}

/// An optional member as its JSON, `null` when it is not there.
fn show(item: &impl serde::Serialize) -> String {
    serde_json::to_string(item).unwrap_or_default()
}
