//! Overlay hooks for a harness that runs its own hooks: `ai6 overlay-hook` is the command a
//! harness's hook entry runs, and [`claude_code`] is what it does for Claude Code.
//!
//! The harness hands the command its own hook input on standard input. This turns it into the
//! payload `spec/v0/hooks.md` defines, runs each overlay hook that is on for the event as a child
//! of this process (outside the harness's sandbox, in the Run's directory), combines the answers
//! with the specification's rules ([`coqui_aos::fire_event_for_call`]) and prints what Claude
//! Code reads: a `deny`, an `ask`, a `block`, or text for the agent.
//!
//! An `allow` is never printed: Claude Code would take it as leave to skip the permission rules
//! and the green ink gate that run beside it, so the overlay's allow is reported as not applied
//! (`hook-not-applied`, on standard error) and a call or prompt goes on only as the other hooks
//! and the Station's own gate let it. A rewritten `input` is not applied for the same reason, and
//! the variables an `env` output sets are not applied because Claude Code cannot take them.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use coqui_aos::{FiredEvent, HookEvent, HookRun, OnFailure, Settings};
use serde_json::{Map, Value, json};

use super::agent::RunHook;

/// The variables no hook is given: the harness's own configuration, which can hold its login.
pub const WITHHELD: [&str; 2] = ["CLAUDE_CONFIG_DIR", "CODEX_HOME"];

/// The harness id a hook is told.
const CLAUDE_CODE: &str = "claude-code";

/// The outputs this consumer applies on Claude Code: text for the agent, a refusal, an ask, and
/// a block. Not an `allow`, an `input` or an `env`.
const APPLIED: [&str; 4] = ["context", "deny", "ask", "block"];

/// The Claude Code event that fires `event`, or `None` for one Claude Code has no hook for (`cd`)
/// or that the Station fires itself (`pre-env`), or that this handler does not apply
/// (`pre-compact`).
#[must_use]
pub fn claude_event(event: HookEvent) -> Option<&'static str> {
    Some(match event {
        HookEvent::SessionStart => "SessionStart",
        HookEvent::SessionEnd => "SessionEnd",
        HookEvent::Prompt => "UserPromptSubmit",
        HookEvent::TurnEnd => "Stop",
        HookEvent::PreTool => "PreToolUse",
        HookEvent::PostTool => "PostToolUse",
        _ => return None,
    })
}

/// [`claude_event`] of the event an overlay names (`pre-tool`).
#[must_use]
pub fn claude_event_named(name: &str) -> Option<&'static str> {
    HookEvent::named(name).and_then(claude_event)
}

/// The events whose hooks Claude Code can fire here.
#[must_use]
pub fn claude_fires() -> Vec<HookEvent> {
    HookEvent::ALL
        .into_iter()
        .filter(|event| claude_event(*event).is_some())
        .collect()
}

/// The events whose refusal Claude Code can enforce: a prompt it blocks and a call it denies.
#[must_use]
pub fn claude_enforces() -> [HookEvent; 2] {
    [HookEvent::Prompt, HookEvent::PreTool]
}

/// The tool kind of one of Claude Code's tools (ACP's kinds); `other` for any it does not know,
/// an MCP server's included, so such a call runs every `pre-tool` hook.
#[must_use]
pub fn claude_tool_kind(name: &str) -> &'static str {
    match name {
        "Read" | "NotebookRead" => "read",
        "Edit" | "Write" | "NotebookEdit" | "MultiEdit" => "edit",
        "Bash" | "PowerShell" | "BashOutput" | "KillShell" => "execute",
        "Grep" | "Glob" | "LS" => "search",
        "WebFetch" | "WebSearch" => "fetch",
        "Task" | "Agent" | "TodoWrite" | "Skill" => "think",
        "ExitPlanMode" => "switch_mode",
        _ => "other",
    }
}

/// The session reason Claude Code's `SessionStart` `source` stands for.
fn claude_reason(source: &str) -> &'static str {
    match source {
        "resume" => "resume",
        "clear" => "clear",
        "compact" => "compact",
        _ => "new",
    }
}

/// What the payload of `event` holds that Claude Code's input tells, for the keys the event takes
/// ([`coqui_aos::hook_payload`] keeps only those).
fn known(event: HookEvent, input: &Value, session: &str) -> (Map<String, Value>, String) {
    let text = |key: &str| input.get(key).and_then(Value::as_str);
    let mut known = Map::new();
    known.insert("harness".to_owned(), json!(CLAUDE_CODE));
    let cwd = text("cwd").map_or_else(
        || {
            std::env::current_dir()
                .map(|dir| dir.display().to_string())
                .unwrap_or_default()
        },
        str::to_owned,
    );
    known.insert("cwd".to_owned(), json!(cwd));
    known.insert("session".to_owned(), json!(session));
    let mut selector = String::new();
    match event {
        HookEvent::SessionStart => {
            selector = claude_reason(text("source").unwrap_or("startup")).to_owned();
            known.insert("reason".to_owned(), json!(selector));
        }
        HookEvent::Prompt => {
            known.insert(
                "prompt".to_owned(),
                json!(text("prompt").unwrap_or_default()),
            );
        }
        HookEvent::PreTool | HookEvent::PostTool => {
            let name = text("tool_name").unwrap_or_default();
            selector = claude_tool_kind(name).to_owned();
            known.insert(
                "tool".to_owned(),
                json!({
                    "kind": selector,
                    "name": name,
                    "input": input.get("tool_input").cloned().unwrap_or(Value::Null),
                }),
            );
            if event == HookEvent::PostTool {
                let failed = input.get("tool_response").is_some_and(|response| {
                    response.get("is_error").and_then(Value::as_bool) == Some(true)
                        || response.get("error").is_some()
                });
                known.insert(
                    "status".to_owned(),
                    json!(if failed { "failed" } else { "completed" }),
                );
            }
        }
        _ => {}
    }
    (known, selector)
}

/// The Run's environment a hook is given: all of it but [`WITHHELD`], whatever the case of the name.
pub fn hook_variables(
    variables: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    variables
        .into_iter()
        .filter(|(name, _)| {
            !name.to_str().is_some_and(|name| {
                WITHHELD
                    .iter()
                    .any(|withheld| name.eq_ignore_ascii_case(withheld))
            })
        })
        .collect()
}

/// Runs `argv` for `hook` with `payload` on its standard input, for at most `timeout`.
fn run_one(hook: &RunHook, event: HookEvent, payload: &[u8], cwd: &str) -> HookRun {
    let mut run = HookRun::new(hook.overlay.clone(), Vec::new());
    run.on_failure = Some(if hook.refuse {
        OnFailure::Refuse
    } else {
        OnFailure::Report
    });
    run.sets.clone_from(&hook.sets);
    run.select.clone_from(&hook.select);
    run.payload_size = payload.len() as u64;
    let Some((program, arguments)) = hook.argv.split_first() else {
        run.not_run = true;
        return run;
    };
    let mut command = Command::new(program);
    command.args(arguments);
    command.env_clear();
    command.envs(hook_variables(std::env::vars_os()));
    command
        .env("AOS_OVERLAY_ROOT", &hook.root)
        .env("AOS_OVERLAY_NAME", &hook.overlay)
        .env("AOS_OVERLAY_STATE", &hook.state)
        .env("AOS_HOOK_EVENT", event.as_str())
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let started = Instant::now();
    let Ok(mut child) = command.spawn() else {
        run.not_run = true;
        return run;
    };
    let writer = child.stdin.take().map(|mut stdin| {
        let payload = payload.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&payload);
        })
    });
    let reader = child.stdout.take().map(|mut stdout| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stdout.read_to_end(&mut bytes);
            bytes
        })
    });
    let limit = Duration::from_secs(hook.timeout);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() >= limit => {
                let _ = child.kill();
                let _ = child.wait();
                run.timed_out = true;
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => {
                run.not_run = true;
                break None;
            }
        }
    };
    run.seconds = started.elapsed().as_secs();
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    if let Some(reader) = reader
        && let Ok(bytes) = reader.join()
    {
        run.stdout = bytes;
    }
    if let Some(status) = status {
        run.exit = status.code().unwrap_or(-1);
    }
    run
}

/// What standard output Claude Code reads for `fired`, or nothing to say.
fn claude_answer(event: HookEvent, fired: &FiredEvent) -> Option<Value> {
    let name = claude_event(event)?;
    let by = fired.by.as_deref().unwrap_or("overlay");
    let reason = fired
        .reason
        .as_deref()
        .map(|reason| format!("Overlay {by}: {reason}"))
        .unwrap_or_else(|| format!("Overlay {by} held it, with no reason given."));
    let context: Vec<String> = fired
        .context
        .iter()
        .map(|(source, text)| format!("[overlay {source}] {text}"))
        .collect();
    let mut specific = Map::new();
    specific.insert("hookEventName".to_owned(), json!(name));
    if !context.is_empty() && event != HookEvent::SessionEnd && event != HookEvent::TurnEnd {
        specific.insert("additionalContext".to_owned(), json!(context.join("\n")));
    }
    let mut answer = Map::new();
    match (event, fired.decision) {
        (HookEvent::PreTool, Some(decision)) => {
            specific.insert(
                "permissionDecision".to_owned(),
                json!(match decision {
                    coqui_aos::Decision::Ask => "ask",
                    _ => "deny",
                }),
            );
            specific.insert("permissionDecisionReason".to_owned(), json!(reason));
        }
        (HookEvent::Prompt, Some(_)) => {
            answer.insert("decision".to_owned(), json!("block"));
            answer.insert("reason".to_owned(), json!(reason));
        }
        _ => {}
    }
    if specific.len() > 1 {
        answer.insert("hookSpecificOutput".to_owned(), Value::Object(specific));
    }
    (!answer.is_empty()).then_some(Value::Object(answer))
}

/// Fires `hooks`, all of one event, for Claude Code's hook `input`: the text to print on
/// standard output (empty for nothing to say) and the lines to print on standard error (what
/// failed or was not applied).
#[must_use]
pub fn claude_code(hooks: &[RunHook], input: &str) -> (String, Vec<String>) {
    let Some(event) = hooks.first().and_then(|hook| HookEvent::named(&hook.event)) else {
        return (String::new(), Vec::new());
    };
    let input: Value = serde_json::from_str(input).unwrap_or(Value::Null);
    let session = hooks.first().map_or("", |hook| hook.session.as_str());
    let (known, selector) = known(event, &input, session);
    let payload = Value::Object(coqui_aos::hook_payload(event, &known));
    let cwd = known
        .get("cwd")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let bytes = payload.to_string().into_bytes();
    let settings = Settings::default();
    let runs: Vec<HookRun> = hooks
        .iter()
        .filter(|hook| coqui_aos::hook_matches(event, hook.select.as_deref(), &selector))
        .map(|hook| run_one(hook, event, &bytes, &cwd))
        .collect();
    let tool_input = input
        .get("tool_input")
        .filter(|_| event == HookEvent::PreTool);
    let fired = coqui_aos::fire_event_for_call(
        event,
        &runs,
        Some(&APPLIED),
        &settings,
        cfg!(windows),
        0,
        tool_input,
        (event == HookEvent::PreTool).then_some(selector.as_str()),
    );
    let lines = fired
        .reports
        .iter()
        .map(|report| format!("ai6 overlay-hook: {} {}", report.id, report.about.join(" ")))
        .collect();
    let answer = claude_answer(event, &fired).map(|value| value.to_string());
    (answer.unwrap_or_default(), lines)
}

#[cfg(test)]
mod tests;
