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

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use coqui_aos::{FiredEvent, HookEvent, HookRun, OnFailure, Settings};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};

use super::agent::RunHook;
use crate::wire::OpaqueJson;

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

/// The input fields AI6 reads from the harness's hooks. Each field is decoded
/// independently, so unrelated or malformed fields retain the old defaults.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct HookInput {
    #[serde(deserialize_with = "read_field")]
    pub(super) cwd: Option<String>,
    #[serde(deserialize_with = "read_field")]
    source: Option<String>,
    #[serde(deserialize_with = "read_field")]
    prompt: Option<String>,
    #[serde(deserialize_with = "read_field")]
    tool_name: Option<String>,
    #[serde(deserialize_with = "present_field")]
    tool_input: Option<OpaqueJson>,
    #[serde(deserialize_with = "read_object")]
    tool_response: Option<ToolResponse>,
    #[cfg(feature = "gate")]
    #[serde(rename = "toolCall", deserialize_with = "present_object")]
    tool_call: Option<AntigravityCall>,
    #[cfg(feature = "gate")]
    #[serde(rename = "workspacePaths", deserialize_with = "read_field")]
    workspace_paths: Option<Workspaces>,
    #[serde(flatten)]
    _extras: BTreeMap<String, OpaqueJson>,
}

impl HookInput {
    pub(super) fn parse(input: &str) -> serde_json::Result<Self> {
        // Reading the external object first keeps the last member if a key was repeated.
        let input: OpaqueJson = serde_json::from_str(input)?;
        Ok(read_if_object(&input).unwrap_or_default())
    }

    /// The text `url` of a tool call's input, when it has one.
    #[cfg(feature = "gate")]
    pub(super) fn fetch_url(&self) -> Option<String> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Fetch {
            #[serde(deserialize_with = "read_field")]
            url: Option<String>,
        }
        read_if_object::<Fetch>(self.tool_input.as_ref()?)?.url
    }

    #[cfg(feature = "gate")]
    pub(super) fn is_antigravity(&self) -> bool {
        self.tool_call.is_some()
    }

    #[cfg(feature = "gate")]
    pub(super) fn shell_command(&self) -> Option<String> {
        if let Some(call) = &self.tool_call {
            call.args.as_ref()?.command_line.clone()
        } else {
            read_if_object::<ClaudeCommand>(self.tool_input.as_ref()?)?.command
        }
    }

    #[cfg(feature = "gate")]
    pub(super) fn shell_directory(&self) -> Option<&str> {
        if self.is_antigravity() {
            let first = match self.workspace_paths.as_ref()? {
                Workspaces::List(paths) => paths.first(),
                Workspaces::Object(paths) => paths.get("0"),
            };
            first.and_then(|path| path.text.as_deref())
        } else {
            self.cwd.as_deref()
        }
    }
}

fn read_field<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    OpaqueJson::deserialize(deserializer).map(|raw| raw.read())
}

fn read_if_object<T: DeserializeOwned>(raw: &OpaqueJson) -> Option<T> {
    if raw.is_object() { raw.read() } else { None }
}

fn read_object<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    OpaqueJson::deserialize(deserializer).map(|raw| read_if_object(&raw))
}

fn present_field<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<OpaqueJson>, D::Error> {
    OpaqueJson::deserialize(deserializer).map(Some)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ToolResponse {
    #[serde(deserialize_with = "read_field")]
    is_error: Option<bool>,
    #[serde(deserialize_with = "present_field")]
    error: Option<OpaqueJson>,
    #[serde(flatten)]
    _extras: BTreeMap<String, OpaqueJson>,
}

#[cfg(feature = "gate")]
#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeCommand {
    #[serde(deserialize_with = "read_field")]
    command: Option<String>,
    #[serde(flatten)]
    _extras: BTreeMap<String, OpaqueJson>,
}

#[cfg(feature = "gate")]
#[derive(Default, Deserialize)]
#[serde(default)]
struct AntigravityCall {
    #[serde(deserialize_with = "read_object")]
    args: Option<AntigravityArgs>,
    #[serde(flatten)]
    _extras: BTreeMap<String, OpaqueJson>,
}

#[cfg(feature = "gate")]
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct AntigravityArgs {
    #[serde(deserialize_with = "read_field")]
    command_line: Option<String>,
    #[serde(flatten)]
    _extras: BTreeMap<String, OpaqueJson>,
}

#[cfg(feature = "gate")]
#[derive(Deserialize)]
#[serde(untagged)]
enum Workspaces {
    List(Vec<WorkspacePath>),
    Object(BTreeMap<String, WorkspacePath>),
}

#[cfg(feature = "gate")]
struct WorkspacePath {
    text: Option<String>,
}

#[cfg(feature = "gate")]
impl<'de> Deserialize<'de> for WorkspacePath {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        read_field(deserializer).map(|text| Self { text })
    }
}

#[cfg(feature = "gate")]
fn present_object<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    read_object(deserializer).map(|read| Some(read.unwrap_or_default()))
}

#[derive(Serialize)]
struct Known<'a> {
    harness: &'static str,
    cwd: &'a str,
    session: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool: Option<CalledTool<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<ToolStatus>,
}

#[derive(Serialize)]
struct CalledTool<'a> {
    kind: &'static str,
    name: &'a str,
    input: Option<&'a OpaqueJson>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum ToolStatus {
    Failed,
    Completed,
}

/// What the payload of `event` holds that Claude Code's input tells, for the keys the event takes
/// ([`coqui_aos::hook_payload`] keeps only those).
fn known<'a>(
    event: HookEvent,
    input: &'a HookInput,
    session: &'a str,
    cwd: &'a str,
) -> (Known<'a>, &'static str) {
    let mut known = Known {
        harness: CLAUDE_CODE,
        cwd,
        session,
        reason: None,
        prompt: None,
        tool: None,
        status: None,
    };
    let mut selector = "";
    match event {
        HookEvent::SessionStart => {
            selector = claude_reason(input.source.as_deref().unwrap_or("startup"));
            known.reason = Some(selector);
        }
        HookEvent::Prompt => {
            known.prompt = Some(input.prompt.as_deref().unwrap_or_default());
        }
        HookEvent::PreTool | HookEvent::PostTool => {
            let name = input.tool_name.as_deref().unwrap_or_default();
            selector = claude_tool_kind(name);
            known.tool = Some(CalledTool {
                kind: selector,
                name,
                input: input.tool_input.as_ref(),
            });
            if event == HookEvent::PostTool {
                let failed = input.tool_response.as_ref().is_some_and(|response| {
                    response.is_error == Some(true) || response.error.is_some()
                });
                known.status = Some(if failed {
                    ToolStatus::Failed
                } else {
                    ToolStatus::Completed
                });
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HookAnswer<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    decision: Option<PromptDecision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hook_specific_output: Option<HookSpecificOutput<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum PromptDecision {
    Block,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum PermissionDecision {
    Ask,
    Deny,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HookSpecificOutput<'a> {
    hook_event_name: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    additional_context: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    permission_decision: Option<PermissionDecision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    permission_decision_reason: Option<&'a str>,
}

/// What standard output Claude Code reads for `fired`, or nothing to say.
fn claude_answer(event: HookEvent, fired: &FiredEvent) -> Option<String> {
    let name = claude_event(event)?;
    let by = fired.by.as_deref().unwrap_or("overlay");
    let reason = fired.reason.as_deref().map_or_else(
        || format!("Overlay {by} held it, with no reason given."),
        |reason| format!("Overlay {by}: {reason}"),
    );
    let additional_context = (!fired.context.is_empty()
        && !matches!(event, HookEvent::SessionEnd | HookEvent::TurnEnd))
    .then(|| {
        fired
            .context
            .iter()
            .map(|(source, text)| format!("[overlay {source}] {text}"))
            .collect::<Vec<_>>()
            .join("\n")
    });
    let permission_decision =
        fired
            .decision
            .filter(|_| event == HookEvent::PreTool)
            .map(|decision| match decision {
                coqui_aos::Decision::Ask => PermissionDecision::Ask,
                _ => PermissionDecision::Deny,
            });
    let blocks = event == HookEvent::Prompt && fired.decision.is_some();
    let specific = additional_context.is_some() || permission_decision.is_some();
    if !blocks && !specific {
        return None;
    }
    let permission_decision_reason = permission_decision.as_ref().map(|_| reason.as_str());
    let answer = HookAnswer {
        decision: blocks.then_some(PromptDecision::Block),
        reason: blocks.then_some(&reason),
        hook_specific_output: specific.then_some(HookSpecificOutput {
            hook_event_name: name,
            additional_context,
            permission_decision,
            permission_decision_reason,
        }),
    };
    Some(serde_json::to_string(&answer).expect("the overlay hook answer serializes"))
}

/// Fires `hooks`, all of one event, for Claude Code's hook `input`: the text to print on
/// standard output (empty for nothing to say) and the lines to print on standard error (what
/// failed or was not applied).
#[must_use]
pub fn claude_code(hooks: &[RunHook], input: &str) -> (String, Vec<String>) {
    let Some(event) = hooks.first().and_then(|hook| HookEvent::named(&hook.event)) else {
        return (String::new(), Vec::new());
    };
    let input = HookInput::parse(input).unwrap_or_default();
    let session = hooks.first().map_or("", |hook| hook.session.as_str());
    let cwd = input.cwd.clone().unwrap_or_else(|| {
        std::env::current_dir()
            .map(|dir| dir.display().to_string())
            .unwrap_or_default()
    });
    let (known, selector) = known(event, &input, session, &cwd);
    // coqui-aos owns the event's field order and its whitelist.
    let known = serde_json::to_value(known).expect("the overlay hook fields serialize");
    let payload =
        coqui_aos::hook_payload(event, known.as_object().expect("hook fields are an object"));
    let bytes = serde_json::to_vec(&payload).expect("the overlay hook payload serializes");
    let settings = Settings::default();
    let runs: Vec<HookRun> = hooks
        .iter()
        .filter(|hook| coqui_aos::hook_matches(event, hook.select.as_deref(), selector))
        .map(|hook| run_one(hook, event, &bytes, &cwd))
        .collect();
    let tool_input = input
        .tool_input
        .as_ref()
        .filter(|_| event == HookEvent::PreTool)
        .map(|input| serde_json::to_value(input).expect("the harness tool input is JSON"));
    let fired = coqui_aos::fire_event_for_call(
        event,
        &runs,
        Some(&APPLIED),
        &settings,
        cfg!(windows),
        0,
        tool_input.as_ref(),
        (event == HookEvent::PreTool).then_some(selector),
    );
    let lines = fired
        .reports
        .iter()
        .map(|report| format!("ai6 overlay-hook: {} {}", report.id, report.about.join(" ")))
        .collect();
    let answer = claude_answer(event, &fired);
    (answer.unwrap_or_default(), lines)
}

#[cfg(test)]
mod tests;
