//! One running agy: its stream decoded into AI6's events, and what a Run's clearance needs
//! watched there.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use ai6::directorates::m::identity::RunId;
use ai6::directorates::q::terminal::{
    AgentTerminal, ExitInfo, JsonLines, READ_TIMED_OUT, StreamLine, TerminalRun, exit_code_text,
};
use ai6::guatiao::library::{Object, ProviderError};
use ai6::guatiao::{FromValue, Status};
use ai6::{
    AgentEvent, AgentMessage, CLEARED_EVENT, COMPACT_FAILED_EVENT, COMPACTED_EVENT, DENIED_EVENT,
    LIMIT_EVENT, LimitHit, SessionChange, SessionCommand, Spend, UsageReport, infer_limit,
};
use serde::de::{IgnoredAny, MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};

use crate::files::RunFiles;
use crate::{AntigravityConfig, refuse, spawn};

/// A field agy sent, read independently of the rest of its event. As in the
/// stream's original reader, a field of the wrong type does not hide its siblings.
#[derive(Debug)]
pub(crate) struct Field<T> {
    present: bool,
    pub(crate) read: Option<T>,
}

impl<T> Default for Field<T> {
    fn default() -> Self {
        Self {
            present: false,
            read: None,
        }
    }
}

impl Field<String> {
    pub(crate) fn text(&self) -> Option<&str> {
        self.read.as_deref()
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Field<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Read<T> {
            Typed(T),
            Other(IgnoredAny),
        }
        Ok(Self {
            present: true,
            read: match Read::deserialize(deserializer)? {
                Read::Typed(read) => Some(read),
                Read::Other(_) => None,
            },
        })
    }
}

/// Serde structs also accept arrays of positional fields. The agy protocol reads objects.
#[derive(Debug, Default)]
pub(crate) struct ObjectFields<T>(pub(crate) T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for ObjectFields<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Members<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Members<T> {
            type Value = ObjectFields<T>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an agy JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<ObjectFields<T>, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(ObjectFields)
            }
        }
        deserializer.deserialize_map(Members(std::marker::PhantomData))
    }
}

impl<T> Field<ObjectFields<T>> {
    pub(crate) fn object(&self) -> Option<&T> {
        self.read.as_ref().map(|object| &object.0)
    }
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Request<'a> {
    User { message: UserMessage<'a> },
}

#[derive(Serialize)]
struct UserMessage<'a> {
    content: &'a str,
}

// The raw line travels with the event where callers expect it. These types decode
// only what the handler uses to interpret that line.
#[derive(Default, Deserialize)]
#[serde(default)]
struct AgyLine {
    event: Field<String>,
    conversation_id: Field<String>,
    step_update: Field<ObjectFields<Step>>,
    result: Field<ObjectFields<TurnResult>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Step {
    state: Field<String>,
    step_type: Field<String>,
    step_index: Field<i64>,
    text_delta: Field<String>,
    usage: Field<ObjectFields<TokenCounts>>,
    tool_name: Field<String>,
    tool_info: Field<ObjectFields<ToolInfo>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ToolInfo {
    error: Field<ObjectFields<ToolError>>,
    parameters: Field<ObjectFields<ToolParameters>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ToolError {
    message: Field<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct ToolParameters {
    server_name: Field<String>,
    tool_name: Field<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct TokenCounts {
    input_tokens: Field<u64>,
    output_tokens: Field<u64>,
    cache_read_tokens: Field<u64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct TurnResult {
    conversation_id: Field<String>,
    status: Field<String>,
    finished_reason: Field<String>,
    error: Field<String>,
    response: Field<String>,
    denied_actions: Field<Vec<Field<ObjectFields<DeniedAction>>>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct DeniedAction {
    display_name: Field<String>,
}

/// What a restricted (answer-only or assistant) Run may call.
#[derive(Debug, Clone)]
pub(crate) struct Restriction {
    pub(crate) servers: Vec<String>,
    pub(crate) tools: Vec<&'static str>,
}

/// How to run agy again after an interrupt ended it. It has no way to stop a turn and go on: on a
/// pipe a signal cannot be sent, and a `control_request` line ends the run with exit code 2.
pub(crate) struct Respawn {
    pub(crate) terminal: Object<dyn AgentTerminal>,
    pub(crate) argv: Vec<String>,
    pub(crate) working_directory: String,
    pub(crate) environment: BTreeMap<String, String>,
}

/// The `error.message` of a tool step that the permission check or a hook refused, as agy 1.4.12
/// words each: an allow rule's absence, a deny rule, a hook's denial and a hook that failed, which
/// also stops the call. `unknown tool` is not here: that tool was never offered.
fn is_denial(message: &str) -> bool {
    message.starts_with("permission check failed")
        || message.starts_with("tool call denied by pre-tool hook")
        || message.starts_with("JSON hook ")
}

pub(crate) struct AntigravityRun {
    terminal: Mutex<Arc<Object<dyn TerminalRun>>>,
    output: Mutex<JsonLines>,
    run_id: Mutex<Option<RunId>>,
    expected_run_id: Mutex<Option<RunId>>,
    restricted: Option<Restriction>,
    limit_phrases: Vec<String>,
    /// What the model calls of this process have used: agy reports each call, and its own total
    /// runs across every launch of the conversation.
    spent: Mutex<Spend>,
    /// This agy in the list a read of the account's quota looks through.
    live: Mutex<Option<crate::usage::Live>>,
    /// Messages waiting for the `init` line that says which conversation this is.
    held: Mutex<Vec<String>>,
    /// Whether an `init` line has been read from the running agy.
    initialized: AtomicBool,
    /// Events owed after the one just returned.
    pending: Mutex<VecDeque<AgentEvent>>,
    /// The text so far of the response step being read.
    response: Mutex<String>,
    /// The step of the last tool reported, so that each call is reported once.
    last_tool_step: Mutex<Option<i64>>,
    /// The calls refused in this turn, by the name [`tool_name`] gives.
    denied: Mutex<Vec<String>>,
    turn_running: AtomicBool,
    interrupting: AtomicBool,
    /// Set when agy's end has been accounted for: nothing more is reported until it runs again.
    ended: AtomicBool,
    /// Set while a `/compact` the Station asked for is a turn in flight, until its `result`.
    compacting: AtomicBool,
    /// Whether a `checkpoint` step, which is what a compaction writes, came in that turn.
    checkpointed: AtomicBool,
    /// Set after a clear, until the new conversation's `init` has been read.
    clearing: AtomicBool,
    eof: AtomicBool,
    /// Set once a restricted Run called a tool it may not, and was ended.
    tripped: AtomicBool,
    tail: Mutex<VecDeque<String>>,
    respawn: Respawn,
    files: Mutex<Option<RunFiles>>,
    json_line_bytes: u64,
    csi_bytes: u64,
    tail_lines: usize,
    tail_line_bytes: usize,
    close_wait_ms: i64,
    exit_wait_ms: i64,
}

fn lines(json_line_bytes: u64, csi_bytes: u64) -> JsonLines {
    let mut limits = ai6::station::limits::TerminalOutputLimits::default();
    limits.json_line_bytes = ai6::Limit::at(json_line_bytes);
    limits.csi_bytes = ai6::Limit::at(csi_bytes);
    JsonLines::new(&limits)
}

impl AntigravityRun {
    pub(crate) fn new(
        terminal: Object<dyn TerminalRun>,
        expected_run_id: Option<RunId>,
        restricted: Option<Restriction>,
        config: &AntigravityConfig,
        limit_phrases: Vec<String>,
        files: RunFiles,
        respawn: Respawn,
    ) -> Self {
        let live = crate::usage::Live::new(&respawn.environment, terminal.pid());
        Self {
            terminal: Mutex::new(Arc::new(terminal)),
            output: Mutex::new(lines(config.json_line_bytes, config.csi_bytes)),
            run_id: Mutex::new(None),
            expected_run_id: Mutex::new(expected_run_id),
            restricted,
            limit_phrases,
            spent: Mutex::new(Spend::new("")),
            live: Mutex::new(live),
            held: Mutex::new(Vec::new()),
            initialized: AtomicBool::new(false),
            pending: Mutex::new(VecDeque::new()),
            response: Mutex::new(String::new()),
            last_tool_step: Mutex::new(None),
            denied: Mutex::new(Vec::new()),
            turn_running: AtomicBool::new(false),
            interrupting: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            compacting: AtomicBool::new(false),
            checkpointed: AtomicBool::new(false),
            clearing: AtomicBool::new(false),
            eof: AtomicBool::new(false),
            tripped: AtomicBool::new(false),
            tail: Mutex::new(VecDeque::new()),
            respawn,
            files: Mutex::new(Some(files)),
            json_line_bytes: config.json_line_bytes,
            csi_bytes: config.csi_bytes,
            tail_lines: usize::try_from(config.tail_lines).unwrap_or(usize::MAX),
            tail_line_bytes: usize::try_from(config.tail_line_bytes).unwrap_or(usize::MAX),
            close_wait_ms: i64::try_from(config.close_wait_ms).unwrap_or(i64::MAX),
            exit_wait_ms: i64::try_from(config.exit_wait_ms).unwrap_or(i64::MAX),
        }
    }

    fn current(&self) -> Result<Arc<Object<dyn TerminalRun>>, ProviderError> {
        Ok(lock(&self.terminal)?.clone())
    }

    /// Writes one message as one line in a single write.
    pub(crate) fn send(&self, text: &str) -> Result<(), ProviderError> {
        let mut line = serde_json::to_vec(&Request::User {
            message: UserMessage { content: text },
        })
        .map_err(crate::internal)?;
        line.push(b'\n');
        self.turn_running.store(true, Ordering::Release);
        self.current()?.write(&line)
    }

    /// Keeps a message until the `init` line has been read.
    pub(crate) fn hold(&self, text: String) -> Result<(), ProviderError> {
        lock(&self.held)?.push(text);
        Ok(())
    }

    /// Runs agy again on the conversation an interrupt or a failed turn ended.
    fn run_again(&self) -> Result<(), ProviderError> {
        let id = lock(&self.run_id)?.clone().ok_or_else(|| {
            refuse(
                Status::GUATIAO_ERR_UNSUPPORTED,
                "agy was interrupted before it named its conversation, so it cannot go on",
            )
        })?;
        let argv: Vec<String> = self
            .respawn
            .argv
            .iter()
            .filter(|argument| {
                !argument.starts_with("--agent=") && !argument.starts_with("--conversation=")
            })
            .cloned()
            .chain([format!("--conversation={id}")])
            .collect();
        self.restart(argv, Some(id))
    }

    /// Ends agy and runs it on `argv`, whose conversation is `expected` or, with none, a new one.
    fn restart(&self, argv: Vec<String>, expected: Option<RunId>) -> Result<(), ProviderError> {
        let _ = self.current()?.kill();
        let terminal = spawn(
            &self.respawn.terminal,
            argv,
            &self.respawn.working_directory,
            &self.respawn.environment,
        )?;
        *lock(&self.live)? = crate::usage::Live::new(&self.respawn.environment, terminal.pid());
        *lock(&self.terminal)? = Arc::new(terminal);
        *lock(&self.output)? = lines(self.json_line_bytes, self.csi_bytes);
        *lock(&self.expected_run_id)? = expected;
        self.initialized.store(false, Ordering::Release);
        self.ended.store(false, Ordering::Release);
        self.eof.store(false, Ordering::Release);
        Ok(())
    }

    /// A session command. agy runs `/compact` as a turn of its own and ends the run with an error
    /// on `/clear` ("not available in print mode"), so a clear is a new agy on a new conversation:
    /// what the Run started with, less the conversation. A Run that resumed a conversation has no
    /// system prompt to start another with, so it refuses.
    pub(crate) fn command(&self, command: &SessionCommand) -> Result<(), ProviderError> {
        match command {
            SessionCommand::Compact { .. } => {
                self.compacting.store(true, Ordering::Release);
                self.checkpointed.store(false, Ordering::Release);
                self.deliver("/compact".to_owned())
            }
            SessionCommand::Clear => {
                if self
                    .respawn
                    .argv
                    .iter()
                    .any(|argument| argument.starts_with("--conversation="))
                {
                    return Err(refuse(
                        Status::GUATIAO_ERR_UNSUPPORTED,
                        "a resumed Antigravity conversation has no system prompt to start a new one with",
                    ));
                }
                let argv = self.respawn.argv.clone();
                lock(&self.held)?.clear();
                self.restart(argv, None)?;
                self.turn_running.store(false, Ordering::Release);
                self.clearing.store(true, Ordering::Release);
                Ok(())
            }
        }
    }

    /// Sends a message now, or when the conversation is named, running agy again first if a turn
    /// ended it.
    pub(crate) fn deliver(&self, text: String) -> Result<(), ProviderError> {
        if self.ended.load(Ordering::Acquire) && !self.tripped.load(Ordering::Acquire) {
            self.run_again()?;
            return self.hold(text);
        }
        if self.initialized.load(Ordering::Acquire) {
            self.send(&text)
        } else {
            self.hold(text)
        }
    }

    fn exited(&self, timeout_ms: i64) -> Result<Option<ExitInfo>, ProviderError> {
        let status = match self.current()?.exit_status(timeout_ms) {
            Ok(status) => status,
            Err(_) => return Ok(None),
        };
        Ok(ExitInfo::from_value(&status)
            .ok()
            .filter(|exit| !exit.running))
    }

    /// Why the Run ended without a `result`: the exit status and what agy last wrote.
    fn exit_reason(&self) -> Result<String, ProviderError> {
        let how = match self.exited(self.exit_wait_ms)? {
            Some(ExitInfo {
                code: Some(code), ..
            }) => format!("exited with code {}", exit_code_text(code)),
            Some(ExitInfo {
                signal: Some(signal),
                ..
            }) => format!("was ended by signal {signal}"),
            Some(_) => "exited".to_owned(),
            None => "closed its terminal".to_owned(),
        };
        let mut reason = format!("The Antigravity CLI {how} before completing the Run");
        let tail = lock(&self.tail)?;
        if !tail.is_empty() {
            reason.push_str("; its last output:\n");
            reason.push_str(&tail.iter().cloned().collect::<Vec<_>>().join("\n"));
        }
        Ok(reason)
    }

    fn remember_output(&self, line: &str) -> Result<(), ProviderError> {
        let mut tail = lock(&self.tail)?;
        if tail.len() >= self.tail_lines {
            tail.pop_front();
        }
        let mut end = line.len().min(self.tail_line_bytes);
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        tail.push_back(line[..end].to_owned());
        Ok(())
    }

    /// The limit a failed turn's words state, by the configured phrases; none when the list is
    /// empty or no phrase is there.
    fn inferred_limit(&self, text: &str) -> Option<LimitHit> {
        let phrases: Vec<&str> = self.limit_phrases.iter().map(String::as_str).collect();
        infer_limit(text, &phrases)
    }

    /// What the end of agy's output means: the turn an interrupt ended, a limit its last words
    /// name, or a failure.
    fn on_end(&self) -> Result<AgentEvent, ProviderError> {
        self.ended.store(true, Ordering::Release);
        self.turn_running.store(false, Ordering::Release);
        if self.interrupting.swap(false, Ordering::AcqRel) {
            return Ok(event(
                "completed",
                Some("the turn was interrupted".to_owned()),
            ));
        }
        let reason = self.exit_reason()?;
        eprintln!("ai6: {reason}");
        if let Some(hit) = self.inferred_limit(&reason) {
            let mut limited = event(LIMIT_EVENT, Some(reason));
            limited.limit = Some(hit);
            return Ok(limited);
        }
        Ok(event("failed", Some(reason)))
    }

    fn read_event(&self, timeout_ms: i64) -> Result<Option<AgentEvent>, ProviderError> {
        if self.tripped.load(Ordering::Acquire) {
            return Ok(None);
        }
        if let Some(event) = lock(&self.pending)?.pop_front() {
            return Ok(Some(event));
        }
        let deadline = std::time::Instant::now()
            + std::time::Duration::from_millis(u64::try_from(timeout_ms).unwrap_or(0));
        loop {
            let at_end = self.eof.load(Ordering::Acquire);
            let next = {
                let mut output = lock(&self.output)?;
                if at_end {
                    output.finish()
                } else {
                    output.next_line()
                }
            };
            match next {
                Some(StreamLine::Text(text)) => {
                    self.remember_output(&text)?;
                    return Ok(Some(event("output", Some(text))));
                }
                Some(StreamLine::Json { value, text, .. }) => {
                    let read = ObjectFields::<AgyLine>::deserialize(value).unwrap_or_default();
                    if let Some(found) = self.on_line(&read.0, text)? {
                        return Ok(Some(found));
                    }
                    continue;
                }
                None => {}
            }
            if at_end {
                if self.ended.load(Ordering::Acquire) {
                    return Ok(None);
                }
                return self.on_end().map(Some);
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            let mut bytes = [0_u8; 8192];
            let count = self.current()?.read(
                &mut bytes,
                i64::try_from(remaining.as_millis()).unwrap_or(i64::MAX),
            )?;
            if count == READ_TIMED_OUT {
                // A terminal may keep its output open after the harness exits.
                if self.exited(0)?.is_some() {
                    self.eof.store(true, Ordering::Release);
                    continue;
                }
                return Ok(None);
            }
            if count == 0 {
                self.eof.store(true, Ordering::Release);
                continue;
            }
            let count = usize::try_from(count).map_err(|_| {
                refuse(
                    Status::GUATIAO_ERR_INTERNAL,
                    "the agy terminal returned an invalid read count",
                )
            })?;
            lock(&self.output)?.push(&bytes[..count]);
        }
    }

    /// One JSON line of the stream; `None` for one that makes no event.
    fn on_line(&self, read: &AgyLine, line: Vec<u8>) -> Result<Option<AgentEvent>, ProviderError> {
        match read.event.text() {
            Some("init") => self.on_init(read.conversation_id.text(), line).map(Some),
            Some("step_update") => match read.step_update.object() {
                Some(step) => self.on_step(step, line),
                None => Ok(None),
            },
            Some("result") => self
                .on_result(read.result.object().unwrap_or(&TurnResult::default()), line)
                .map(Some),
            Some(other) => {
                let mut passed = event(other, None);
                passed.data = Some(line);
                Ok(Some(passed))
            }
            None => {
                let mut passed = event("output", String::from_utf8(line.clone()).ok());
                passed.data = Some(line);
                Ok(Some(passed))
            }
        }
    }

    /// Learns the conversation from its stream. A resume that names another conversation has
    /// started a new one, with none of the history asked for, so nothing is sent to it.
    fn on_init(&self, id: Option<&str>, line: Vec<u8>) -> Result<AgentEvent, ProviderError> {
        self.check_conversation(id)?;
        self.initialized.store(true, Ordering::Release);
        let held = std::mem::take(&mut *lock(&self.held)?);
        for message in &held {
            self.send(message)?;
        }
        if self.clearing.swap(false, Ordering::AcqRel) {
            let change = SessionChange {
                trigger: Some("manual".to_owned()),
                session_id: lock(&self.run_id)?.clone().map(String::from),
                ..SessionChange::default()
            };
            let mut pending = lock(&self.pending)?;
            pending.push_back(change.event(CLEARED_EVENT, None));
            pending.push_back(event("completed", None));
        }
        let mut init = event("init", None);
        init.data = Some(line);
        Ok(init)
    }

    fn check_conversation(&self, id: Option<&str>) -> Result<(), ProviderError> {
        let Some(id) = id else {
            return Ok(());
        };
        let run_id = RunId::try_from(id.to_owned())
            .map_err(|error| refuse(Status::GUATIAO_ERR_BAD_VALUE, error))?;
        let different = lock(&self.expected_run_id)?
            .as_ref()
            .is_some_and(|expected| expected != &run_id);
        // Kept even when it is the wrong one: `run_id` is how the Station learns that.
        *lock(&self.run_id)? = Some(run_id);
        if different {
            lock(&self.held)?.clear();
            let _ = self.current()?.kill();
            self.ended.store(true, Ordering::Release);
            self.tripped.store(true, Ordering::Release);
            return Err(refuse(
                Status::GUATIAO_ERR_BAD_VALUE,
                "agy resumed a different Run than requested",
            ));
        }
        Ok(())
    }

    fn on_step(&self, step: &Step, line: Vec<u8>) -> Result<Option<AgentEvent>, ProviderError> {
        let state = step.state.text().unwrap_or_default();
        match step.step_type.text() {
            Some("agent_response") => {
                let mut response = lock(&self.response)?;
                if let Some(delta) = step.text_delta.text() {
                    response.push_str(delta);
                }
                if state == "ACTIVE" {
                    return Ok(None);
                }
                let text = std::mem::take(&mut *response);
                let usage = decode_usage(&step.usage);
                if text.trim().is_empty() && usage.is_none() {
                    return Ok(None);
                }
                let mut said = event("text", Some(text).filter(|text| !text.trim().is_empty()));
                if let Some(call) = usage {
                    let mut spent = lock(&self.spent)?;
                    spent.input = spent.input.saturating_add(call.input);
                    spent.output = spent.output.saturating_add(call.output);
                    spent.cache_read = spent.cache_read.saturating_add(call.cache_read);
                    let mut report = UsageReport::new();
                    report.spend = Some(spent.clone());
                    said.report = Some(report);
                }
                said.data = Some(line);
                Ok(Some(said))
            }
            Some("tool") => self.on_tool_step(step, state, line),
            // What a compaction writes; agy's own compaction of a long conversation writes one too.
            Some("checkpoint") if state == "DONE" => {
                let asked = self.compacting.load(Ordering::Acquire);
                self.checkpointed.store(true, Ordering::Release);
                let change = SessionChange {
                    trigger: Some(if asked { "manual" } else { "auto" }.to_owned()),
                    ..SessionChange::default()
                };
                Ok(Some(change.event(COMPACTED_EVENT, None)))
            }
            _ => Ok(None),
        }
    }

    /// A tool step: the first update of each reports the call; an `ERROR` that says the call was
    /// refused goes on the turn's list.
    fn on_tool_step(
        &self,
        step: &Step,
        state: &str,
        line: Vec<u8>,
    ) -> Result<Option<AgentEvent>, ProviderError> {
        let name = tool_name(step);
        if state == "ERROR"
            && step
                .tool_info
                .object()
                .and_then(|info| info.error.object())
                .and_then(|error| error.message.text())
                .is_some_and(is_denial)
        {
            let mut denied = lock(&self.denied)?;
            if !denied.contains(&name) {
                denied.push(name.clone());
            }
        }
        let index = step.step_index.read;
        {
            let mut last = lock(&self.last_tool_step)?;
            if index.is_some() && *last == index {
                return Ok(None);
            }
            *last = index;
        }
        if let Some(ended) = self.tripped_by(step, &name)? {
            return Ok(Some(ended));
        }
        let mut called = event("tool", None);
        called.tools = vec![name];
        called.data = Some(line);
        Ok(Some(called))
    }

    /// The `failed` event that ends a restricted Run whose step calls what it may not, after
    /// closing it. The agent's tool list and the rules are meant to make this impossible; this
    /// backs them up.
    fn tripped_by(&self, step: &Step, name: &str) -> Result<Option<AgentEvent>, ProviderError> {
        let Some(restricted) = &self.restricted else {
            return Ok(None);
        };
        let tool = step.tool_name.text().unwrap_or_default();
        let allowed = restricted.tools.contains(&tool)
            && match server_of(step) {
                Some(server) => restricted.servers.iter().any(|allowed| allowed == server),
                None => tool != "call_mcp_tool",
            };
        if allowed {
            return Ok(None);
        }
        let reason = format!(
            "the restricted Antigravity CLI Run called {name}, which it may not use; the \
             Run was ended"
        );
        eprintln!("ai6: {reason}");
        let _ = self.current()?.kill();
        self.tripped.store(true, Ordering::Release);
        Ok(Some(event("failed", Some(reason))))
    }

    /// A turn's end. agy words a turn it could not do as a `result` with `status` `ERROR` and
    /// `error`, and exits with code 3; a soft-denied tool leaves `status` `SUCCESS`, exit code 0 and
    /// `denied_actions`, which a deny rule's refusal is not listed in, so the turn's own steps are
    /// what the denial reports. `finished_reason` (from agy 1.4.11) marks a cut-off answer.
    fn on_result(&self, result: &TurnResult, line: Vec<u8>) -> Result<AgentEvent, ProviderError> {
        self.check_conversation(result.conversation_id.text())?;
        self.turn_running.store(false, Ordering::Release);
        *lock(&self.last_tool_step)? = None;
        lock(&self.response)?.clear();
        let status = result.status.text().unwrap_or_default();
        let reason = result.finished_reason.text();
        let error = result.error.text();
        let mut denied = std::mem::take(&mut *lock(&self.denied)?);
        if denied.is_empty() {
            denied.extend(
                result
                    .denied_actions
                    .read
                    .as_ref()
                    .into_iter()
                    .flatten()
                    .filter_map(|action| action.object()?.display_name.text())
                    .map(str::to_owned),
            );
        }
        let mut closing = if status == "SUCCESS" && reason.is_none() {
            let mut completed = event("completed", result.response.read.clone());
            completed.data = Some(line);
            completed
        } else {
            let text = error
                .map(str::to_owned)
                .or_else(|| reason.map(|reason| format!("the turn ended early: {reason}")))
                .unwrap_or_else(|| format!("the turn ended with status {status}"));
            self.ended.store(status == "ERROR", Ordering::Release);
            let mut closing = if let Some(hit) = self.inferred_limit(&text) {
                let mut limited = event(LIMIT_EVENT, Some(text));
                limited.limit = Some(hit);
                limited
            } else {
                event("failed", Some(text))
            };
            closing.data = Some(line);
            closing
        };
        if self.interrupting.swap(false, Ordering::AcqRel) {
            closing.kind = "completed".to_owned();
            closing.limit = None;
        }
        let mut owed = VecDeque::new();
        if self.compacting.swap(false, Ordering::AcqRel)
            && !self.checkpointed.swap(false, Ordering::AcqRel)
            && closing.kind == "completed"
        {
            owed.push_back(SessionChange::default().event(
                COMPACT_FAILED_EVENT,
                Some("agy ended the turn without compacting the conversation".to_owned()),
            ));
        }
        if !denied.is_empty() {
            owed.push_back(event(DENIED_EVENT, Some(denied.join(", "))));
        }
        owed.push_back(closing);
        let first = owed.pop_front().unwrap_or_else(|| event("completed", None));
        lock(&self.pending)?.extend(owed);
        Ok(first)
    }
}

impl ai6::AgentSession for AntigravityRun {
    fn session_id(&self) -> Result<Option<String>, ProviderError> {
        Ok(lock(&self.run_id)?.clone().map(String::from))
    }

    /// A message while agy runs goes to it as the next turn, once it has named its conversation.
    /// After an interrupt ended it, it is run again on the same conversation.
    fn send_message(&self, message: AgentMessage) -> Result<(), ProviderError> {
        match SessionCommand::parse(&message.text)
            .map_err(|why| refuse(Status::GUATIAO_ERR_BAD_VALUE, why))?
        {
            Some(command) => self.command(&command),
            None => self.deliver(message.text),
        }
    }

    fn next_event(&self, timeout_ms: i64) -> Result<Option<AgentEvent>, ProviderError> {
        self.read_event(timeout_ms.max(0))
    }

    /// Ends agy, whose conversation stays on disk and resumes: it has no way to stop only a turn.
    /// The end of its output then reports the turn as interrupted. With no turn running it is left
    /// as it is.
    fn interrupt(&self) -> Result<(), ProviderError> {
        if !self.turn_running.load(Ordering::Acquire) {
            return Ok(());
        }
        self.interrupting.store(true, Ordering::Release);
        self.current()?.kill()
    }

    fn close(&self) -> Result<(), ProviderError> {
        let terminal = self.current()?;
        terminal.kill()?;
        // The caller may remove the working directory next; agy holds it until it has exited.
        let _ = terminal.exit_status(self.close_wait_ms);
        *lock(&self.files)? = None;
        Ok(())
    }
}

/// The name a tool call goes by in AI6's events: agy's own, or for a call through `call_mcp_tool`
/// the `mcp__<server>__<tool>` form AI6 names MCP tools by.
fn tool_name(step: &Step) -> String {
    let tool = step.tool_name.text().unwrap_or("unknown");
    let called = tool_parameters(step).and_then(|parameters| parameters.tool_name.text());
    match (server_of(step), called) {
        (Some(server), Some(called)) => format!("mcp__{server}__{called}"),
        _ => tool.to_owned(),
    }
}

fn tool_parameters(step: &Step) -> Option<&ToolParameters> {
    step.tool_info.object()?.parameters.object()
}

fn server_of(step: &Step) -> Option<&str> {
    tool_parameters(step)?.server_name.text()
}

/// A model call's usage, on the `DONE` update of its response step. `result` also has a total, but
/// that one runs across every launch of the conversation (agy 1.4.12), so the steps are what is
/// counted. `input_tokens` leaves out `cache_read_tokens`, and `output_tokens` holds the thinking.
fn decode_usage(usage: &Field<ObjectFields<TokenCounts>>) -> Option<Spend> {
    if !usage.present {
        return None;
    }
    let mut spend = Spend::new("");
    if let Some(usage) = usage.object() {
        spend.input = usage.input_tokens.read.unwrap_or(0);
        spend.output = usage.output_tokens.read.unwrap_or(0);
        spend.cache_read = usage.cache_read_tokens.read.unwrap_or(0);
    }
    Some(spend)
}

fn event(kind: &str, text: Option<String>) -> AgentEvent {
    AgentEvent {
        kind: kind.to_owned(),
        text,
        data: None,
        limit: None,
        tools: Vec::new(),
        report: None,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, ProviderError> {
    mutex
        .lock()
        .map_err(|_| refuse(Status::GUATIAO_ERR_INTERNAL, "run lock was poisoned"))
}
