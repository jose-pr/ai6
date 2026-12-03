//! The ACP client: [`AcpRun`] drives one agent connection as an [`AgentSession`], over
//! `coqui_acp`. This module adds what is AI6's: the launch extension and its event stream, the
//! sequence numbers a reattaching Station acknowledges, what a restricted Run may use, and
//! the words of `limit`, `blocked` and `failed` events.

use agent_client_protocol::UntypedMessage;
use agent_client_protocol::schema::v1::McpServer;
use coqui_acp::sdk::{Client as Role, ConnectTo};
use coqui_acp::{Builder, Client, Event, Session};
use guatiao::Status;
use guatiao::library::{Object, ProviderError};
use serde::{Deserialize, Deserializer, Serialize};

use crate::wire::OpaqueJson;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::super::session_command::{SessionChange, SessionCommand};
use super::{
    AcpMeta, EVENT_NOTIFICATION, EVENTS_CAPABILITY, Elicitor, EventAck, PermissionDecider,
    PermissionDecision, PermissionRequest, RESTRICTED_KINDS, RefuseAll, UNBOUNDED_MS,
};
use coqui_acp_api::{LimitHit, Spend, UsageReport, infer_limit};
use coqui_acp_provider::{
    AgentEvent, AgentMessage, AgentSession, CANCELLED_EVENT, LIMIT_EVENT, TURN_CANCELLED,
};

use super::super::session_command::{CLEARED_EVENT, COMPACTED_EVENT};

/// The method of the notification that acknowledges a runner's event.
const ACK_NOTIFICATION: &str = "_ai6/ack";

/// How often a wait for the operation to start looks at the connection.
const START_POLL: Duration = Duration::from_millis(50);

/// An `authenticate` call to make before the first run request.
pub use coqui_acp::Authenticate;

/// How [`AcpRun::connect`] opens and drives a Run. Every number is a setting, none has
/// a floor.
pub struct AcpOptions {
    /// The agent's working directory (`session/new.cwd`).
    pub cwd: String,
    /// MCP servers for the run, as ACP's `mcpServers` entries.
    pub mcp_servers: Vec<McpServer>,
    /// The `_meta` of the run request (the launch extension, an adapter's options).
    pub meta: AcpMeta,
    /// The requested model, set through the agent's model config option.
    pub model: Option<String>,
    /// The requested reasoning effort, set through the agent's thought-level config option.
    pub effort: Option<String>,
    /// The config option id for the model; default: the option whose category is `model`,
    /// else `model`.
    pub model_option: Option<String>,
    /// The config option id for the effort; default: the option whose category is
    /// `thought_level`, else `effort`.
    pub effort_option: Option<String>,
    /// The first turn: sent as `session/prompt` once the run exists.
    pub prompt: Option<String>,
    /// A run to resume (`session/resume`, else `session/load`) instead of a new one.
    pub resume: Option<String>,
    /// Reattach to a live run by `session/load`, whatever else the agent offers, asking
    /// it to replay what follows this event sequence number (`0` for all it kept).
    pub reattach: Option<u64>,
    /// Whether the Run only reads and answers: every permission request for a tool that
    /// edits, deletes, moves or executes is refused, and a tool of those kinds that runs
    /// without leave ends the Run.
    pub restricted: bool,
    /// Sent before the run request, when the agent needs it.
    pub authenticate: Option<Authenticate>,
    /// How long `initialize` may take.
    pub initialize_timeout_ms: u64,
    /// How long a request other than `session/prompt` may take.
    pub request_timeout_ms: u64,
    /// How long the operation of a façade may take to start, after the first prompt; a
    /// start that fails is reported as soon as it does.
    pub start_timeout_ms: u64,
    /// How long `close` waits for the agent before ending its process.
    pub close_grace_ms: u64,
    /// How long ending a run that was not closed (dropped, or after a failure) waits for the agent to
    /// take its `session/cancel` before the agent's process is ended.
    pub abort_wait_ms: u64,
    /// Answers permission requests.
    pub decider: Arc<dyn PermissionDecider>,
    /// Answers the agent's `elicitation/create` form requests and advertises `elicitation.form`
    /// when set.
    pub elicitor: Option<Arc<dyn Elicitor>>,
    /// Most fields accepted in one elicitation form.
    pub max_elicitation_fields: usize,
    /// Most choices accepted on one elicitation field.
    pub max_elicitation_options: usize,
    /// Whether dropping the run without closing it closes the agent's run. A Station
    /// reattaching to a runner's Run sets it off, so a lost connection ends nothing.
    pub close_on_drop: bool,
    /// Whether a connection that ends mid-turn without being closed is a `failed` event. A
    /// runner's Run is not failed by its link dropping: the Station attaches again.
    pub fail_on_disconnect: bool,
    /// What marks a failed prompt as a provider's usage or rate limit, found in its error without
    /// regard to case. Empty counts no failure as a limit. A lost connection is never one.
    pub limit_phrases: Vec<String>,
    /// Says what became of the agent, for that `failed` event: an exit status, its last words.
    pub disconnect_detail: Option<DisconnectDetail>,
    /// UTF-8 bytes of agent text gathered before they are delivered mid-message.
    pub text_flush_bytes: usize,
    /// The tool calls whose kind is kept, by which a later message about one that does not say
    /// its kind is judged; past it the oldest is forgotten, and such a message is of unknown kind.
    pub max_tool_kinds: usize,
    /// Answers the agent's extension notifications other than [`EVENT_NOTIFICATION`]; without
    /// one they are dropped.
    pub extensions: Option<Arc<dyn ExtensionHandler>>,
}

/// Asked at most once, when a connection has ended mid-turn without being closed.
pub type DisconnectDetail = Box<dyn FnOnce() -> Option<String> + Send>;

/// What a Run does with the agent's extension notifications (methods starting with `_`)
/// other than [`EVENT_NOTIFICATION`]. They are handed over as they are read, by whoever reads
/// the Run's events, so a handler returns at once and does its work elsewhere.
pub trait ExtensionHandler: Send + Sync {
    /// `method` and `params` as the agent sent them; `reply` notifies the agent back on the same
    /// connection for as long as the Run holds it.
    fn handle(&self, message: &UntypedMessage, reply: Notifier);
}

/// Sends notifications to an agent on the connection a Run holds; once the Run is
/// gone, nothing is sent.
#[derive(Clone)]
pub struct Notifier(Arc<SendNotification>);

/// Sends one notification and says whether the connection took it.
type SendNotification = dyn Fn(UntypedMessage) -> bool + Send + Sync;

impl Notifier {
    /// A notifier that hands each notification to `send`, which says whether it was taken.
    pub fn new(send: impl Fn(UntypedMessage) -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(send))
    }

    fn of(run: &Arc<Session>) -> Self {
        let run = Arc::downgrade(run);
        Self::new(move |message| {
            run.upgrade()
                .is_some_and(|run| run.notify(message.method, message.params).is_ok())
        })
    }

    /// Sends `method` with `params`; whether the connection took it.
    pub fn notify(&self, method: &str, params: impl Serialize) -> bool {
        UntypedMessage::new(method, params).is_ok_and(|message| (self.0)(message))
    }
}

/// The default of [`AcpOptions::text_flush_bytes`]: 64 KiB.
pub const DEFAULT_TEXT_FLUSH_BYTES: usize = 64 * 1024;

/// The default of [`AcpOptions::max_tool_kinds`].
pub const DEFAULT_MAX_TOOL_KINDS: usize = 4096;

impl Default for AcpOptions {
    fn default() -> Self {
        Self {
            cwd: String::new(),
            mcp_servers: Vec::new(),
            meta: AcpMeta::default(),
            model: None,
            effort: None,
            model_option: None,
            effort_option: None,
            prompt: None,
            resume: None,
            reattach: None,
            restricted: false,
            authenticate: None,
            initialize_timeout_ms: 20_000,
            request_timeout_ms: 30_000,
            start_timeout_ms: 60_000,
            close_grace_ms: 2_000,
            abort_wait_ms: 5_000,
            decider: Arc::new(RefuseAll),
            elicitor: None,
            max_elicitation_fields: 64,
            max_elicitation_options: 256,
            close_on_drop: true,
            fail_on_disconnect: true,
            disconnect_detail: None,
            limit_phrases: Vec::new(),
            text_flush_bytes: DEFAULT_TEXT_FLUSH_BYTES,
            max_tool_kinds: DEFAULT_MAX_TOOL_KINDS,
            extensions: None,
        }
    }
}

/// A limit in milliseconds as `coqui_acp` takes it: [`UNBOUNDED_MS`] is none.
pub(crate) fn duration_of(ms: u64) -> Option<Duration> {
    (ms != UNBOUNDED_MS).then(|| Duration::from_millis(ms))
}

/// An event with the sequence number its agent spooled it under, when it has one.
type Queued = (Option<u64>, AgentEvent);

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

/// A turn stopped by a limit read from its failure text: the hit holds what the text states, and
/// nothing else is known of the window.
fn limit_event(text: String, mut hit: LimitHit) -> AgentEvent {
    hit.observed_at = unix_now();
    AgentEvent {
        limit: Some(hit),
        ..event(LIMIT_EVENT, Some(text))
    }
}

/// What a failed turn says, the agent leaving as one wording whichever side of its send it left
/// on: a send to an agent already gone surfaces the channel's own error, which says nothing a
/// person can use.
fn leave_wording(text: String) -> String {
    const SEND_GONE: &str = "send failed because receiver is gone";
    let Some(at) = text.find(SEND_GONE) else {
        return text;
    };
    let detail = text[at + SEND_GONE.len()..].trim_start_matches(':').trim();
    match detail {
        "" => "the agent closed its connection".to_owned(),
        detail => format!("the agent closed its connection: {detail}"),
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_secs()).ok())
        .unwrap_or(0)
}

/// Whether an event ends its turn: `blocked` does only as the agent's own cancel.
pub(crate) fn ends_turn(event: &AgentEvent) -> bool {
    turn_ending(&event.kind, event.text.as_deref())
}

fn turn_ending(kind: &str, text: Option<&str>) -> bool {
    matches!(
        kind,
        "completed" | "failed" | LIMIT_EVENT | CANCELLED_EVENT | "blown"
    ) || (kind == "blocked" && text == Some(TURN_CANCELLED))
}

#[derive(Deserialize)]
struct TurnMarker {
    event: Option<TurnEnd>,
}

#[derive(Deserialize)]
struct TurnEnd {
    kind: String,
    #[serde(default, deserialize_with = "optional_member")]
    text: Option<String>,
}

/// The runner's binding details from the AI6 start marker.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunStartInfo {
    /// The ACP ID of the binding.
    #[serde(default, deserialize_with = "optional_member")]
    pub session_id: Option<String>,
    /// The provider's ID for the Run.
    #[serde(default, deserialize_with = "optional_member")]
    pub provider_id: Option<String>,
    /// The runner's terminal provider.
    #[serde(default, deserialize_with = "optional_member")]
    pub terminal: Option<String>,
    /// The runner's handler provider.
    #[serde(default, deserialize_with = "optional_member")]
    pub handler: Option<String>,
    /// The most recent event already in the runner's spool at attachment.
    #[serde(default, deserialize_with = "optional_member")]
    pub last: Option<u64>,
}

#[derive(Deserialize)]
struct EventMessage {
    #[serde(flatten)]
    start: RunStartInfo,
    #[serde(default, deserialize_with = "optional_member")]
    seq: Option<u64>,
    #[serde(default, deserialize_with = "event_body")]
    event: Option<serde_json::Result<AgentEvent>>,
}

fn optional_member<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    // The original wire reader treated an unreadable optional member as absent.
    Ok(OpaqueJson::deserialize(deserializer)?.read())
}

fn event_body<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<serde_json::Result<AgentEvent>>, D::Error> {
    let raw = OpaqueJson::deserialize(deserializer)?;
    Ok((!raw.is_null()).then(|| raw.decode()))
}

#[derive(Deserialize)]
struct RestrictedInput {
    #[serde(default, deserialize_with = "optional_member")]
    variant: Option<String>,
    #[serde(default, deserialize_with = "optional_member")]
    tool_name: Option<String>,
}

/// Whether a restricted Run lets the agent have what it asked for: reading, and the tools of
/// the Run's own MCP servers. Nothing else, whatever its kind: the Grok CLI reports `monitor`,
/// which runs any command, as `other`.
fn restricted_allows(asked: &PermissionRequest, servers: &[String]) -> bool {
    if matches!(asked.kind.as_deref(), Some("read" | "search" | "think")) {
        return true;
    }
    let of_a_server = |name: &str, prefix: &str| {
        servers
            .iter()
            .any(|server| name.starts_with(&format!("{prefix}{server}__")))
    };
    // The Grok CLI names the tool in the input of its `UseTool`, and lets the model write the title
    // of a subagent; another agent has no such input and names it in the title.
    let input = asked
        .raw_input
        .as_ref()
        .and_then(|raw| RestrictedInput::deserialize(raw).ok());
    match input.as_ref().and_then(|input| input.variant.as_deref()) {
        Some(variant) => {
            variant == "UseTool"
                && input
                    .as_ref()
                    .and_then(|input| input.tool_name.as_deref())
                    .is_some_and(|name| of_a_server(name, ""))
        }
        None => asked
            .title
            .as_deref()
            .is_some_and(|title| of_a_server(title, "mcp__")),
    }
}

/// The decider of a restricted Run. `coqui_acp` already refuses the kinds that change
/// something; this refuses the rest that is not reading or the Run's own tools.
struct Restricting {
    inner: Arc<dyn PermissionDecider>,
    servers: Vec<String>,
}

impl PermissionDecider for Restricting {
    fn decide(&self, request: &PermissionRequest) -> PermissionDecision {
        if restricted_allows(request, &self.servers) {
            self.inner.decide(request)
        } else {
            PermissionDecision::Deny(format!(
                "a restricted Run may not use a tool of the kind {}",
                request.kind.as_deref().unwrap_or("unknown")
            ))
        }
    }
}

/// What `next_event` and the events it reads share.
#[derive(Default)]
struct State {
    /// Read from the agent and not yet handed out.
    queue: VecDeque<Queued>,
    /// The identity the Station records: the provider ID a façade reports, else the
    /// ACP run ID.
    provider_id: Option<String>,
    /// The parameters of the notification that said the operation started.
    start_info: Option<RunStartInfo>,
    /// The newest runner sequence number handed out by `next_event`.
    delivered: u64,
    /// The one handed out and not yet acknowledged: the caller acknowledges it by asking for
    /// the next, once it has dealt with it.
    unacked: Option<u64>,
    /// A completed, failed or limit event ended the current turn.
    finished: bool,
    /// This side asked the agent to cancel the current turn.
    cancelling: bool,
    /// A façade's `session/prompt` failed.
    prompt_failed: Option<String>,
    /// The limit the agent stated for the turn it refused, which the failure that follows is.
    stated_limit: Option<LimitHit>,
    /// The commands the agent advertises, in its latest list.
    commands: Vec<Advertised>,
    /// Set while the turn in flight is a compaction this side asked for.
    compacting: bool,
    /// A prompt was sent and no event has ended its turn yet.
    turn_open: bool,
}

/// A command the agent advertises, by the name it is typed with.
struct Advertised {
    /// Lower case, without a leading slash.
    name: String,
    /// Whether the agent gave a hint for text typed after the name, which a focus is.
    takes_input: bool,
}

impl State {
    fn push(&mut self, seq: Option<u64>, event: AgentEvent) {
        if ends_turn(&event) {
            self.finished = true;
            self.turn_open = false;
        }
        self.queue.push_back((seq, event));
    }

    /// What a façade's `_ai6/event` notification says.
    fn extension(&mut self, message: Result<EventMessage, serde_json::Error>) {
        match message {
            Ok(EventMessage {
                start,
                seq,
                event: body,
            }) => {
                if let Some(provider) = &start.provider_id {
                    self.provider_id = Some(provider.clone());
                }
                match body {
                    None => self.start_info = Some(start),
                    Some(Ok(agent_event)) => self.push(seq, agent_event),
                    Some(Err(error)) => self.push(
                        None,
                        event("notice", Some(format!("unreadable event: {error}"))),
                    ),
                }
            }
            Err(error) => self.push(
                None,
                event("notice", Some(format!("unreadable event: {error}"))),
            ),
        }
    }
}

fn provider_error(message: impl AsRef<str>) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_INTERNAL, message.as_ref())
}

/// One ACP connection to an agent, driven as an [`AgentSession`].
pub struct AcpRun {
    run: Arc<Session>,
    /// Whoever reads the agent's events holds this, as the single reader.
    reader: Mutex<()>,
    state: Mutex<State>,
    events_capability: bool,
    limit_phrases: Vec<String>,
    extensions: Option<Arc<dyn ExtensionHandler>>,
    /// How long a clear waits for a running turn to end after its cancel.
    interrupt_wait: Duration,
}

impl AcpRun {
    /// Connects over `transport`, opens (or resumes) the run and sends the first prompt.
    /// `on_close` runs when the Run ends or fails to open: it ends the agent's process.
    ///
    /// # Errors
    ///
    /// The agent's refusal or silence, in a sentence: an `initialize`, authentication or
    /// run error, an agent without the capability the Run needs, a start timeout.
    pub fn connect(
        transport: impl ConnectTo<Role> + 'static,
        mut options: AcpOptions,
        on_close: Option<Box<dyn FnOnce() + Send>>,
    ) -> Result<Self, ProviderError> {
        let waits =
            options.prompt.is_some() || (options.resume.is_some() && options.reattach.is_none());
        let start_timeout = duration_of(options.start_timeout_ms);
        let has_prompt = options.prompt.is_some();
        let mut run = Self::builder(&options)?;
        if let Some(detail) = options.disconnect_detail.take() {
            run = run.disconnect_detail(detail);
        }
        if let Some(on_close) = on_close {
            run = run.on_close(on_close);
        }
        let run = run
            .connect(transport)
            .map_err(|error| provider_error(error.to_string()))?;
        let events_capability = run.extension_active();
        let opened = Self {
            reader: Mutex::new(()),
            state: Mutex::new(State {
                provider_id: if events_capability { None } else { run.id() },
                turn_open: has_prompt,
                ..State::default()
            }),
            run: Arc::new(run),
            events_capability,
            limit_phrases: options.limit_phrases,
            extensions: options.extensions,
            interrupt_wait: duration_of(options.abort_wait_ms).unwrap_or(Duration::from_secs(5)),
        };
        if events_capability && waits {
            // A façade starts its operation on the first prompt, and a resumed one says it is
            // running before the Run is handed out; what the start says is the start's.
            opened
                .await_start(has_prompt, start_timeout)
                .map_err(provider_error)?;
        }
        Ok(opened)
    }

    fn builder(options: &AcpOptions) -> Result<Builder, ProviderError> {
        let mut builder = Client::builder(options.cwd.clone())
            .client_info("ai6", env!("CARGO_PKG_VERSION"))
            .turn_end_by(EVENTS_CAPABILITY)
            .ends_turn(|method, params| {
                method == EVENT_NOTIFICATION
                    && TurnMarker::deserialize(params)
                        .ok()
                        .and_then(|marker| marker.event)
                        .is_some_and(|event| turn_ending(&event.kind, event.text.as_deref()))
            })
            .initialize_timeout(duration_of(options.initialize_timeout_ms))
            .request_timeout(duration_of(options.request_timeout_ms))
            .close_grace(duration_of(options.close_grace_ms))
            .abort_wait(Duration::from_millis(options.abort_wait_ms))
            // The reader is the Station, which keeps up; no bound on what waits for it.
            .max_pending_events(usize::MAX)
            .text_flush(options.text_flush_bytes)
            .max_tool_kinds(options.max_tool_kinds)
            .close_on_drop(options.close_on_drop)
            .fail_on_disconnect(options.fail_on_disconnect);
        for server in &options.mcp_servers {
            builder = builder.mcp_server(
                serde_json::to_value(server).map_err(|error| provider_error(error.to_string()))?,
            );
        }
        let mut meta = options.meta.clone();
        if options.resume.is_some()
            && let Some(after) = options.reattach.filter(|after| *after != u64::MAX)
        {
            meta.after = Some(after);
        }
        for (key, value) in meta
            .sdk()
            .map_err(|error| provider_error(error.to_string()))?
        {
            builder = builder.meta(key, value);
        }
        if let Some(model) = &options.model {
            builder = builder.model(model.clone());
        }
        if let Some(effort) = &options.effort {
            builder = builder.effort(effort.clone());
        }
        if let Some(id) = &options.model_option {
            builder = builder.model_option(id.clone());
        }
        if let Some(id) = &options.effort_option {
            builder = builder.effort_option(id.clone());
        }
        if let Some(prompt) = &options.prompt {
            builder = builder.prompt(prompt.clone());
        }
        if let Some(authenticate) = &options.authenticate {
            builder = builder.authenticate(authenticate.clone());
        }
        builder = match (&options.resume, options.reattach) {
            (Some(id), Some(_)) => builder.load(id.clone()),
            (Some(id), None) => builder.resume(id.clone()),
            (None, _) => builder,
        };
        if options.restricted {
            builder = builder
                .refuse_kinds(RESTRICTED_KINDS)
                .decider(Arc::new(Restricting {
                    inner: options.decider.clone(),
                    servers: options
                        .mcp_servers
                        .iter()
                        .filter_map(|server| match server {
                            McpServer::Http(server) => Some(server.name.clone()),
                            McpServer::Sse(server) => Some(server.name.clone()),
                            McpServer::Stdio(server) => Some(server.name.clone()),
                            _ => None,
                        })
                        .collect(),
                }));
        } else {
            builder = builder.decider(options.decider.clone());
        }
        if let Some(elicitor) = &options.elicitor {
            builder = builder
                .elicitor(elicitor.clone())
                .max_elicitation_fields(options.max_elicitation_fields)
                .max_elicitation_options(options.max_elicitation_options);
        }
        Ok(builder)
    }

    /// Reads events until the operation says it started. With a prompt, its failure is the
    /// answer; a resumed operation that never says is let through.
    fn await_start(&self, prompted: bool, timeout: Option<Duration>) -> Result<(), String> {
        let deadline = timeout.and_then(|timeout| Instant::now().checked_add(timeout));
        let mut drained = false;
        loop {
            {
                let state = self
                    .state
                    .lock()
                    .map_err(|_| "ACP state lock was poisoned")?;
                if let Some(failed) = &state.prompt_failed
                    && prompted
                {
                    return Err(failed.clone());
                }
                if state.start_info.is_some() {
                    return Ok(());
                }
            }
            if self.run.connection_lost() {
                // What the agent said before it left is read before its leaving: it may have
                // started, or said why it could not.
                if !drained {
                    while self.pump(Duration::ZERO) {}
                    drained = true;
                    continue;
                }
                return if prompted {
                    Err("the agent closed its connection before the operation started".to_owned())
                } else {
                    Ok(())
                };
            }
            let wait = match deadline {
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return if prompted {
                            Err(format!(
                                "the operation did not start within {} ms",
                                timeout.map_or(0, |timeout| timeout.as_millis())
                            ))
                        } else {
                            Ok(())
                        };
                    }
                    left.min(START_POLL)
                }
                None => START_POLL,
            };
            self.pump(wait);
        }
    }

    /// Reads one event from the agent, if one comes within `wait`, and turns it into what the
    /// Station hears.
    fn pump(&self, wait: Duration) -> bool {
        let Some(event) = self.run.next_event(wait) else {
            return false;
        };
        self.absorb(event);
        true
    }

    /// Drains what has arrived, when no one else is reading.
    fn catch_up(&self) {
        if let Ok(_reader) = self.reader.try_lock() {
            while self.pump(Duration::ZERO) {}
        }
    }

    /// The limit a failed turn's text states, by the configured words; none when the list is empty.
    fn inferred_limit(&self, text: &str) -> Option<LimitHit> {
        let phrases: Vec<&str> = self.limit_phrases.iter().map(String::as_str).collect();
        infer_limit(text, &phrases)
    }

    fn absorb(&self, incoming: Event) {
        if let Event::Extension { method, params } = &incoming
            && method != EVENT_NOTIFICATION
        {
            if let Some(handler) = &self.extensions {
                handler.handle(
                    &UntypedMessage {
                        method: method.clone(),
                        params: params.clone(),
                    },
                    Notifier::of(&self.run),
                );
            }
            return;
        }
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        match incoming {
            Event::Text(text) => state.push(None, event("text", Some(text))),
            Event::Tool { title, name, .. } => {
                let mut tool = event("tool", Some(title.clone()));
                tool.tools.push(name.unwrap_or(title));
                state.push(None, tool);
            }
            Event::Cost { amount, currency } => {
                if currency.eq_ignore_ascii_case("USD") {
                    let mut spend = Spend::new("");
                    spend.cost_micro_usd = Some((amount * 1_000_000.0).round().max(0.0) as u64);
                    let mut usage = UsageReport::new();
                    usage.spend = Some(spend);
                    let mut carried = event("usage", None);
                    carried.report = Some(usage);
                    state.push(None, carried);
                } else {
                    state.push(
                        None,
                        event(
                            "notice",
                            Some(format!(
                                "the agent reported its cost in {currency}, which is not converted"
                            )),
                        ),
                    );
                }
            }
            Event::Notice(text) => state.push(None, event("notice", Some(text))),
            Event::Permission {
                tool,
                allowed,
                reason,
            } => {
                let text = if allowed {
                    format!("permission granted for {tool}")
                } else {
                    format!(
                        "permission refused for {tool}: {}",
                        reason.unwrap_or_default()
                    )
                };
                state.push(None, event("permission", Some(text)));
            }
            Event::Completed { .. } => {
                // The agent says nothing a host could read of a compaction beyond its turn ending
                // well, so that end is the report.
                if std::mem::take(&mut state.compacting) {
                    let change = SessionChange {
                        trigger: Some("manual".to_owned()),
                        ..SessionChange::default()
                    };
                    state.push(None, change.event(COMPACTED_EVENT, None));
                }
                state.push(None, event("completed", None));
            }
            Event::Commands(list) => {
                state.commands = list
                    .into_iter()
                    .map(|command| Advertised {
                        name: command.name.trim_start_matches('/').to_lowercase(),
                        takes_input: command.input_hint.is_some(),
                    })
                    .collect();
            }
            Event::Limited(stated) => match LimitHit::deserialize(stated) {
                Ok(hit) => state.stated_limit = Some(hit),
                Err(error) => state.push(
                    None,
                    event(
                        "notice",
                        Some(format!(
                            "the agent's limit report could not be read: {error}"
                        )),
                    ),
                ),
            },
            Event::Failed(text) => {
                let text = leave_wording(text);
                // The agent's own statement of the limit comes first; its words are read only when
                // it stated none. A lost connection's failure may quote the agent's last words,
                // which are no provider's answer: only a turn's own failure counts as a limit.
                let hit = state.stated_limit.take().or_else(|| {
                    (!self.events_capability && !self.run.connection_lost())
                        .then(|| self.inferred_limit(&text))
                        .flatten()
                });
                let failed = match hit {
                    Some(hit) => limit_event(text, hit),
                    None => event("failed", Some(text)),
                };
                state.push(None, failed);
            }
            Event::Cancelled => {
                // An interrupted turn ends as a native handler's does; one the agent gave up by
                // itself is another matter.
                if state.cancelling {
                    state.push(None, event("completed", None));
                } else {
                    state.push(
                        None,
                        event(CANCELLED_EVENT, Some(TURN_CANCELLED.to_owned())),
                    );
                }
            }
            Event::OutputLost { lines, bytes } => state.push(
                None,
                event(
                    "failed",
                    Some(format!(
                        "the agent's output was lost while no one was connected ({lines} lines, \
                         {bytes} bytes), so what this Run shows has a gap"
                    )),
                ),
            ),
            Event::Blocked(text) => state.push(
                None,
                event(
                    "blocked",
                    Some(format!("a permission request was refused: {text}")),
                ),
            ),
            Event::PromptFailed(text) => {
                let text = leave_wording(text);
                state.prompt_failed = Some(text.clone());
                let stated = state.stated_limit.take();
                if !state.finished {
                    state.push(
                        None,
                        match stated {
                            Some(hit) => limit_event(text, hit),
                            None => event("failed", Some(text)),
                        },
                    );
                }
            }
            Event::Extension { method, params } if method == EVENT_NOTIFICATION => {
                state.extension(EventMessage::deserialize(params));
            }
            _ => {}
        }
    }

    fn take(&self) -> Result<Option<AgentEvent>, ProviderError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| provider_error("ACP state lock was poisoned"))?;
        Ok(state.queue.pop_front().map(|(seq, event)| {
            if let Some(seq) = seq {
                state.delivered = state.delivered.max(seq);
                state.unacked = Some(seq);
            }
            event
        }))
    }

    /// Acknowledges the event last handed out, if it has not been: asking for another says
    /// the caller is done with it.
    fn acknowledge_taken(&self) {
        let taken = self
            .state
            .lock()
            .ok()
            .and_then(|mut state| state.unacked.take());
        if let (Some(seq), Some(id)) = (taken, self.run.id())
            && let Ok(params) = serde_json::to_value(EventAck {
                session_id: id,
                seq,
            })
        {
            let _ = self.run.notify(ACK_NOTIFICATION, params);
        }
    }
}

impl AcpRun {
    /// The prompt that compacts, once the agent is known to advertise `compact`; the turn it
    /// starts is reported as a compaction when it ends.
    fn compaction(&self, focus: Option<String>) -> Result<String, ProviderError> {
        self.catch_up();
        let mut state = self
            .state
            .lock()
            .map_err(|_| provider_error("ACP state lock was poisoned"))?;
        let Some(advertised) = state
            .commands
            .iter()
            .find(|command| command.name == "compact")
        else {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_UNSUPPORTED,
                "the agent advertises no compact command",
            ));
        };
        let focus = focus
            .map(|focus| focus.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|focus| !focus.is_empty() && advertised.takes_input);
        state.compacting = true;
        Ok(match focus {
            Some(focus) => format!("/compact {focus}"),
            None => "/compact".to_owned(),
        })
    }

    /// Interrupts a turn still running and waits for it to end: a new session does not cancel the
    /// old one's turn. What the interrupted turn reports is dropped, since the clear ends it.
    fn end_turn(&self) -> Result<(), ProviderError> {
        let open = |run: &Self| {
            run.state
                .lock()
                .map(|state| state.turn_open)
                .unwrap_or(false)
        };
        if !open(self) {
            return Ok(());
        }
        let queued = {
            let mut state = self
                .state
                .lock()
                .map_err(|_| provider_error("ACP state lock was poisoned"))?;
            state.cancelling = true;
            state.queue.len()
        };
        self.run
            .cancel()
            .map_err(|_| provider_error("the ACP connection is closed"))?;
        let reader = self
            .reader
            .lock()
            .map_err(|_| provider_error("ACP event lock was poisoned"))?;
        let deadline = Instant::now() + self.interrupt_wait;
        while open(self) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ProviderError::new(
                    Status::GUATIAO_ERR_UNSUPPORTED,
                    "the agent did not end its running turn to clear the session",
                ));
            }
            self.pump(left.min(START_POLL));
        }
        drop(reader);
        if let Ok(mut state) = self.state.lock() {
            state.queue.truncate(queued);
            state.cancelling = false;
        }
        Ok(())
    }

    /// A clear: a new session on the connection the agent is already running on. It is a turn
    /// of its own, ended at once.
    fn clear(&self) -> Result<(), ProviderError> {
        self.catch_up();
        self.end_turn()?;
        let id = self.run.new_session().map_err(|error| {
            ProviderError::new(
                Status::GUATIAO_ERR_UNSUPPORTED,
                &format!("the agent opened no new session: {error}"),
            )
        })?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| provider_error("ACP state lock was poisoned"))?;
        state.provider_id = Some(id.clone());
        state.finished = false;
        state.cancelling = false;
        let change = SessionChange {
            trigger: Some("manual".to_owned()),
            session_id: Some(id),
            ..SessionChange::default()
        };
        state.push(None, change.event(CLEARED_EVENT, None));
        state.push(None, event("completed", None));
        Ok(())
    }
}

impl AgentSession for AcpRun {
    fn session_id(&self) -> Result<Option<String>, ProviderError> {
        self.catch_up();
        Ok(self
            .state
            .lock()
            .map_err(|_| provider_error("ACP state lock was poisoned"))?
            .provider_id
            .clone())
    }

    fn send_message(&self, message: AgentMessage) -> Result<(), ProviderError> {
        // A facade is a handler's session, which reads the command itself. Any other agent
        // carries out what it advertises (`compact`) and what ACP gives every client (a new
        // session on the same connection).
        let mut text = message.text;
        if !self.events_capability {
            match SessionCommand::parse(&text)
                .map_err(|why| ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, &why))?
            {
                Some(SessionCommand::Clear) => return self.clear(),
                Some(SessionCommand::Compact { focus }) => text = self.compaction(focus)?,
                None => {}
            }
        }
        if let Ok(mut state) = self.state.lock() {
            state.finished = false;
            state.turn_open = true;
            state.cancelling = false;
        }
        self.run
            .send(text)
            .map_err(|_| provider_error("the ACP connection is closed"))
    }

    fn next_event(&self, timeout_ms: i64) -> Result<Option<AgentEvent>, ProviderError> {
        let _reader = self
            .reader
            .lock()
            .map_err(|_| provider_error("ACP event lock was poisoned"))?;
        self.acknowledge_taken();
        let wait = Duration::from_millis(timeout_ms.max(0).unsigned_abs());
        let deadline = Instant::now().checked_add(wait);
        loop {
            if let Some(event) = self.take()? {
                return Ok(Some(event));
            }
            let left = deadline.map_or(wait, |deadline| {
                deadline.saturating_duration_since(Instant::now())
            });
            if !self.pump(left) {
                return self.take();
            }
        }
    }

    fn interrupt(&self) -> Result<(), ProviderError> {
        if let Ok(mut state) = self.state.lock() {
            state.cancelling = true;
        }
        self.run
            .cancel()
            .map_err(|_| provider_error("the ACP connection is closed"))
    }

    fn close(&self) -> Result<(), ProviderError> {
        // What was taken is acknowledged, so nothing is left to replay.
        self.acknowledge_taken();
        self.run.close();
        Ok(())
    }
}

impl AcpRun {
    /// The IDs and runner details from the notification that said the operation started.
    pub fn start_info(&self) -> Option<RunStartInfo> {
        self.catch_up();
        self.state
            .lock()
            .ok()
            .and_then(|state| state.start_info.clone())
    }

    /// The newest runner sequence number `next_event` has handed out; `0` before any.
    pub fn last_seq(&self) -> u64 {
        self.state
            .lock()
            .map(|state| state.delivered)
            .unwrap_or_default()
    }

    /// Whether the connection ended without this side closing it: the agent, or the link to
    /// it, is gone.
    pub fn connection_lost(&self) -> bool {
        self.run.connection_lost()
    }

    /// This run as the object handle a Station holds.
    pub fn into_handle(self) -> Object<dyn AgentSession> {
        self.into_object()
    }
}

#[cfg(test)]
mod leave_wording_tests {
    use super::leave_wording;

    #[test]
    fn an_agent_gone_before_the_send_is_worded_as_one_gone_after_it() {
        assert_eq!(
            leave_wording(
                concat!(
                    "the agent's connection failed: Internal error: send failed because ",
                    "receiver is gone: it exited with code 7"
                )
                .to_owned()
            ),
            "the agent closed its connection: it exited with code 7"
        );
        assert_eq!(
            leave_wording("Internal error: send failed because receiver is gone".to_owned()),
            "the agent closed its connection"
        );
        assert_eq!(leave_wording("rate limited".to_owned()), "rate limited");
    }
}
