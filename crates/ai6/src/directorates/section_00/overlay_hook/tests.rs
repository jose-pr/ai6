#![cfg_attr(
    not(unix),
    allow(
        dead_code,
        unused_imports,
        reason = "the cases that use these run on Unix"
    )
)]

use std::ffi::OsString;
use std::path::Path;

use super::*;
use coqui_aos::HookEvent;
use serde_json::{Value, json};

fn hook(
    event: &str,
    script: &Path,
    select: Option<&[&str]>,
    refuse: bool,
    timeout: u64,
) -> RunHook {
    RunHook {
        overlay: "guard".to_owned(),
        event: event.to_owned(),
        argv: vec!["sh".to_owned(), script.display().to_string()],
        root: "/overlay".to_owned(),
        state: "/state".to_owned(),
        session: "run-1".to_owned(),
        select: select.map(|items| items.iter().map(|item| (*item).to_owned()).collect()),
        sets: Vec::new(),
        timeout,
        refuse,
    }
}

fn script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    path
}

fn tool_call(name: &str) -> String {
    json!({
        "hook_event_name": "PreToolUse",
        "cwd": std::env::temp_dir().display().to_string(),
        "tool_name": name,
        "tool_input": {"command": "rm -rf x"},
    })
    .to_string()
}

#[cfg(unix)]
#[test]
fn fixed_wire_overlay_hook() {
    let dir = tempfile::tempdir().unwrap();
    let runner = script(
        dir.path(),
        "reply.sh",
        "cat > \"$0.input\"\necho '{\"decision\":\"ask\",\"reason\":\"check the change\",\"context\":\"review it\"}'\n",
    );
    let input = r#"{"hook_event_name":"PreToolUse","cwd":"/","tool_name":"Bash","tool_input":{"command":"git status","future":{"z":true,"a":null}},"future_field":[1,2]}"#;
    let (reply, reports) = claude_code(&[hook("pre-tool", &runner, None, false, 5)], input);
    let payload = std::fs::read_to_string(runner.with_extension("sh.input")).unwrap();
    let actual = format!("{payload}\n{reply}\n{reports:?}\n");
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixed/overlay_hook.txt");
    if std::env::var_os("AI6_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &actual).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), actual);
}

#[cfg(feature = "gate")]
#[test]
fn fixed_wire_green_ink_hook() {
    use crate::directorates::section_00::gate::pre_tool_use;

    let inputs = [
        r#"{"cwd":false,"tool_input":{"command":5},"future":true}"#,
        r#"{"toolCall":{"args":{"CommandLine":false}},"workspacePaths":["/"],"future":true}"#,
        r#"{"toolCall":null,"tool_input":{"command":"git status"}}"#,
        r#"{"toolCall":{"args":{"CommandLine":"git status","extra":1},"name":"run_command"},"workspacePaths":["/",17]}"#,
    ];
    let actual = inputs
        .iter()
        .map(|input| pre_tool_use(input, None).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixed/green_ink_hook.txt");
    if std::env::var_os("AI6_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &actual).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), actual);
}

#[cfg(unix)]
#[test]
fn a_deny_stops_the_call_with_the_overlay_s_reason() {
    let dir = tempfile::tempdir().unwrap();
    let deny = script(
        dir.path(),
        "deny.sh",
        "cat >/dev/null\necho '{\"decision\":\"deny\",\"reason\":\"no rm here\"}'\n",
    );
    let (out, _) = claude_code(
        &[hook("pre-tool", &deny, None, false, 5)],
        &tool_call("Bash"),
    );
    let out: Value = serde_json::from_str(&out).unwrap();
    let specific = &out["hookSpecificOutput"];
    assert_eq!(specific["hookEventName"], "PreToolUse");
    assert_eq!(specific["permissionDecision"], "deny");
    assert_eq!(
        specific["permissionDecisionReason"],
        "Overlay guard: no rm here"
    );
}

#[cfg(unix)]
#[test]
fn an_allow_is_never_printed_so_it_cannot_skip_the_gate() {
    let dir = tempfile::tempdir().unwrap();
    let allow = script(
        dir.path(),
        "allow.sh",
        "cat >/dev/null\necho '{\"decision\":\"allow\"}'\n",
    );
    let (out, lines) = claude_code(
        &[hook("pre-tool", &allow, None, false, 5)],
        &tool_call("Bash"),
    );
    assert_eq!(out, "", "an allow says nothing to Claude Code");
    assert!(
        lines
            .iter()
            .any(|line| line.contains("hook-not-applied") && line.contains("allow")),
        "{lines:?}"
    );
}

#[cfg(unix)]
#[test]
fn the_tightest_answer_wins_and_an_ask_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let allow = script(
        dir.path(),
        "a.sh",
        "cat >/dev/null\necho '{\"decision\":\"allow\"}'\n",
    );
    let ask = script(
        dir.path(),
        "b.sh",
        "cat >/dev/null\necho '{\"decision\":\"ask\",\"reason\":\"sure?\"}'\n",
    );
    let (out, _) = claude_code(
        &[
            hook("pre-tool", &allow, None, false, 5),
            hook("pre-tool", &ask, None, false, 5),
        ],
        &tool_call("Bash"),
    );
    let out: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "ask");
}

#[cfg(unix)]
#[test]
fn match_selects_by_tool_kind_and_an_unknown_tool_runs_every_hook() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("ran");
    let body = format!("cat >/dev/null\ntouch {}\n", marker.display());
    let touch = script(dir.path(), "t.sh", &body);
    let guarded = hook("pre-tool", &touch, Some(&["execute"]), false, 5);
    let _ = claude_code(std::slice::from_ref(&guarded), &tool_call("Read"));
    assert!(!marker.exists(), "a read is not an execute");
    let _ = claude_code(std::slice::from_ref(&guarded), &tool_call("mcp__x__run"));
    assert!(marker.exists(), "a call of kind other runs every hook");
    std::fs::remove_file(&marker).unwrap();
    let _ = claude_code(std::slice::from_ref(&guarded), &tool_call("Bash"));
    assert!(marker.exists());
}

#[cfg(unix)]
#[test]
fn a_guard_that_times_out_denies_and_one_that_only_reports_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let slow = script(dir.path(), "slow.sh", "sleep 10\n");
    let (out, lines) = claude_code(
        &[hook("pre-tool", &slow, None, true, 1)],
        &tool_call("Bash"),
    );
    let out: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
    assert!(
        lines.iter().any(|line| line.contains("hook-failed")),
        "{lines:?}"
    );
    let (out, _) = claude_code(
        &[hook("pre-tool", &slow, None, false, 1)],
        &tool_call("Bash"),
    );
    assert_eq!(out, "");
}

#[cfg(unix)]
#[test]
fn a_hook_is_told_the_payload_and_the_overlay_variables_and_its_context_reaches_the_agent() {
    let dir = tempfile::tempdir().unwrap();
    let told = dir.path().join("payload.json");
    let body = format!(
        "cat > {}\nprintf '{{\"context\":\"%s|%s|%s\"}}' \"$AOS_OVERLAY_NAME\" \"$AOS_HOOK_EVENT\" \"$AOS_OVERLAY_ROOT\"\n",
        told.display()
    );
    let start = script(dir.path(), "s.sh", &body);
    let input = json!({
        "hook_event_name": "SessionStart",
        "source": "resume",
        "cwd": dir.path().display().to_string(),
    })
    .to_string();
    let (out, _) = claude_code(&[hook("session-start", &start, None, false, 5)], &input);
    let out: Value = serde_json::from_str(&out).unwrap();
    let specific = &out["hookSpecificOutput"];
    assert_eq!(specific["hookEventName"], "SessionStart");
    assert_eq!(
        specific["additionalContext"],
        "[overlay guard] guard|session-start|/overlay"
    );
    let payload: Value = serde_json::from_str(&std::fs::read_to_string(&told).unwrap()).unwrap();
    assert_eq!(
        payload,
        json!({
            "event": "session-start",
            "harness": "claude-code",
            "cwd": dir.path().display().to_string(),
            "session": "run-1",
            "reason": "resume",
        })
    );
}

#[cfg(unix)]
#[test]
fn a_prompt_block_is_claude_code_s_block() {
    let dir = tempfile::tempdir().unwrap();
    let block = script(
        dir.path(),
        "p.sh",
        "cat >/dev/null\necho '{\"decision\":\"block\",\"reason\":\"not now\"}'\n",
    );
    let input =
        json!({"hook_event_name": "UserPromptSubmit", "prompt": "go", "cwd": "/"}).to_string();
    let (out, _) = claude_code(&[hook("prompt", &block, None, false, 5)], &input);
    let out: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(out["decision"], "block");
    assert_eq!(out["reason"], "Overlay guard: not now");
}

#[test]
fn a_hook_is_not_given_the_harness_s_configuration_directories() {
    let kept = hook_variables([
        (OsString::from("PATH"), OsString::from("/bin")),
        (OsString::from("CLAUDE_CONFIG_DIR"), OsString::from("/c")),
        (OsString::from("codex_home"), OsString::from("/x")),
        (OsString::from("TOKEN"), OsString::from("t")),
    ]);
    let names: Vec<_> = kept
        .iter()
        .map(|(name, _)| name.to_str().unwrap())
        .collect();
    assert_eq!(names, ["PATH", "TOKEN"]);
}

#[test]
fn each_claude_tool_has_a_kind_and_events_claude_does_not_fire_are_named() {
    assert_eq!(claude_tool_kind("Bash"), "execute");
    assert_eq!(claude_tool_kind("Edit"), "edit");
    assert_eq!(claude_tool_kind("mcp__a__b"), "other");
    assert!(claude_event(HookEvent::Cd).is_none());
    assert!(claude_event(HookEvent::PreCompact).is_none());
    assert!(claude_event(HookEvent::PreEnv).is_none());
    assert_eq!(claude_fires().len(), 6);
}
