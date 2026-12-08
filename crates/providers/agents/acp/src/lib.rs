//! The `acp` AgentHandler: any Agent Client Protocol agent runs as an Agent's handler, with
//! AI6's environment, accounts and green-ink gate.

#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

ai6::guatiao::providers!(AcpHandler);

use agent_client_protocol::schema::v1::{
    HttpHeader, McpServer, McpServerHttp, McpServerStdio, SessionConfigKind, SessionConfigOption,
    SessionConfigOptionCategory, SessionConfigSelectOption, SessionConfigSelectOptions,
    SessionModeState,
};
use std::collections::BTreeMap;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use ai6::directorates::q::terminal::{AgentTerminal, ExitInfo, STREAM_COLS, Spec, TerminalRun};
use ai6::directorates::section_00::acp::{
    AcpOptions, AcpRun, DEFAULT_MAX_TOOL_KINDS, DEFAULT_TEXT_FLUSH_BYTES, Elicitor, Exchange,
    GateDecider, GateElicitor, THEATER_SERVED_ENV, TerminalIo, UNBOUNDED_LINE_BYTES, UNBOUNDED_MS,
};
use ai6::directorates::section_00::agent::{
    AgentHandler, AgentResume, AgentStart, AssistantMode, clearance_runs_commands,
};
use ai6::directorates::section_00::gate::{CABLE_TOKEN_ENV, CABLE_URL_ENV};
use ai6::directorates::section_00::ledger_seed::{SeedRequest, Seeding, new_session_id, seed};
use ai6::directorates::section_00::loadout::{LoadoutSupport, RunLoadout};
use ai6::guatiao::library::{Object, ProviderError};
use ai6::guatiao::{FromValue, Provider, Schema, Status, ToValue};
use ai6::{
    AgentSession, Answer, ChoiceInfo, ConfigInfo, HarnessStdio, ModelInfo, SessionInfo,
    SessionList, StartOptions,
};
use coqui_acp::DescribeLimits;
use coqui_acp::lines::{Diagnostics, over_io};
use serde_json::{Map, Value};

/// What an `acp` handler is configured with, in the `station` record's `[providers.acp]` and
/// an Agent's `handler_settings`. Unknown keys are refused.
#[derive(Debug, Clone, ToValue, FromValue, Schema)]
#[map(crate = ::ai6::guatiao, deny_unknown_fields)]
pub struct AcpSettings {
    /// The program that speaks ACP on its standard input and output; an Agent sets it, and
    /// without one the handler starts no Run.
    #[schema(section = "agent")]
    pub command: Option<String>,
    /// Its arguments.
    #[schema(section = "agent")]
    #[map(default)]
    pub args: Vec<String>,
    /// Environment added under the Run's own (the Run wins).
    #[schema(section = "agent")]
    #[map(default)]
    pub env: BTreeMap<String, String>,
    /// A table passed beside AI6's launch data as `session/new._meta` (an adapter's options).
    #[schema(section = "agent")]
    #[map(with = ::ai6::guatiao_serde::adapt::object, default)]
    // typed-boundary: free-form an adapter's own `session/new._meta` keys, sent on unchanged
    pub meta: Map<String, Value>,
    /// The config option id for the model; default: the option of category `model`, else `model`.
    #[schema(section = "agent")]
    pub model_option: Option<String>,
    /// The config option id for the effort; default: the option of category `thought_level`,
    /// else `effort`.
    #[schema(section = "agent")]
    pub effort_option: Option<String>,
    /// The ACP version spoken; only `v1`.
    #[schema(section = "agent")]
    #[map(default = String::from("v1"))]
    pub protocol: String,
    /// How long `initialize` may take, in milliseconds.
    #[schema(section = "agent")]
    #[map(default = 20_000)]
    pub initialize_timeout_ms: u64,
    /// How long a request other than a prompt may take.
    #[schema(section = "agent")]
    #[map(default = 30_000)]
    pub request_timeout_ms: u64,
    /// How long the first prompt of a façade may take to start.
    #[schema(section = "agent")]
    #[map(default = 60_000)]
    pub start_timeout_ms: u64,
    /// How long close waits for the agent before its process is ended.
    #[schema(section = "agent")]
    #[map(default = 2_000)]
    pub close_grace_ms: u64,
    /// How long, in milliseconds, ending a Run that was not closed waits for the agent to take its
    /// `session/cancel` before its process is ended.
    #[schema(section = "agent")]
    #[map(default = 5_000)]
    pub abort_wait_ms: u64,
    /// How many of the agent's last non-protocol output lines are kept to explain its death.
    #[schema(section = "agent")]
    #[map(default = 20)]
    pub diagnostic_lines: usize,
    /// How long, in milliseconds, the report of a lost agent waits for its exit status.
    #[schema(section = "agent")]
    #[map(default = 1_000)]
    pub exit_wait_ms: i64,
    /// How often, in milliseconds, a silent agent's output is checked for a stop request.
    #[schema(section = "agent")]
    #[map(default = 200)]
    pub poll_ms: i64,
    /// Starts a `desk` Run with whatever tools the agent has: AI6 does not choose an ACP
    /// agent's tools, so it cannot keep commands from one, and without this the Run is
    /// refused. Reported as a weakening.
    #[schema(section = "agent")]
    #[map(default)]
    pub unconfined_desk: bool,
    /// Says the agent does its file and shell work through the client's `fs/*` and `terminal/*`
    /// requests when the client offers them, and never itself. On a remote Theater the Station
    /// answers those requests from the Theater, so a Run there starts only with this set: AI6 cannot
    /// tell such an agent from one that works on the Station's own machine, and without this the
    /// Run is refused. Reported as a weakening.
    #[schema(section = "agent")]
    #[map(default)]
    pub client_tools: bool,
    /// What marks a failed turn as a provider's usage or rate limit, found in its error without
    /// regard to case: such a Run stops as limited rather than failed, so its route or account
    /// is passed over until the limit is likely over.
    #[schema(section = "agent")]
    #[map(default = limit_phrases())]
    pub limit_phrases: Vec<String>,
    /// UTF-8 bytes of agent text gathered before they are delivered mid-message.
    #[schema(section = "agent")]
    #[map(default = DEFAULT_TEXT_FLUSH_BYTES)]
    pub text_flush_bytes: usize,
    /// The tool calls whose kind is kept, by which a later message about one that does not say
    /// its kind is judged; past it the oldest is forgotten, and such a message is of unknown kind.
    #[schema(section = "agent")]
    #[map(default = DEFAULT_MAX_TOOL_KINDS)]
    pub max_tool_kinds: usize,
    /// What asking the agent what a Run can start with keeps of its answer: options.
    #[schema(section = "agent")]
    #[map(default = DescribeLimits::new().options)]
    pub describe_options: usize,
    /// Values kept of each option.
    #[schema(section = "agent")]
    #[map(default = DescribeLimits::new().values)]
    pub describe_values: usize,
    /// Modes kept.
    #[schema(section = "agent")]
    #[map(default = DescribeLimits::new().modes)]
    pub describe_modes: usize,
    /// Runs kept of the agent's list, across its pages.
    #[schema(section = "agent")]
    #[map(default = DescribeLimits::new().sessions)]
    pub describe_runs: usize,
    /// UTF-8 bytes past which an identifier is dropped and other text cut.
    #[schema(section = "agent")]
    #[map(default = DescribeLimits::new().text)]
    pub describe_text_bytes: usize,
    /// Pages of the agent's run list asked for.
    #[schema(section = "agent")]
    #[map(default = DescribeLimits::new().pages)]
    pub describe_pages: usize,
}

impl AcpSettings {
    /// The program to run; empty until an Agent sets one.
    fn command(&self) -> &str {
        self.command.as_deref().unwrap_or_default()
    }
}

/// The words every handler reads a limit by, with the Grok CLI's own for running out of credits
/// (`402 Payment Required` with `personal-team-blocked:spending-limit`) and its free quota
/// (`subscription:free-usage-exhausted`).
fn limit_phrases() -> Vec<String> {
    ai6::DEFAULT_LIMIT_PHRASES
        .iter()
        .copied()
        .chain([
            "usage-exhausted",
            "spending-limit",
            "run out of credits",
            "402 payment required",
        ])
        .map(str::to_owned)
        .collect()
}

/// Runs an ACP agent for each Run.
#[derive(Provider)]
#[provider(
    AgentHandler,
    id = "acp",
    name = "Agent Client Protocol agent",
    crate = ::ai6::guatiao,
    config = AcpSettings
)]
pub struct AcpHandler {
    settings: Option<AcpSettings>,
}

fn refuse(message: impl std::fmt::Display) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, &message.to_string())
}

impl TryFrom<AcpSettings> for AcpHandler {
    type Error = ProviderError;

    fn try_from(settings: AcpSettings) -> Result<Self, Self::Error> {
        let Some(command) = &settings.command else {
            if !settings.args.is_empty()
                || !settings.env.is_empty()
                || !settings.meta.is_empty()
                || settings.unconfined_desk
                || settings.client_tools
            {
                return Err(refuse("acp handler settings: `command` is required"));
            }
            return Ok(Self { settings: None });
        };
        if command.trim().is_empty() {
            return Err(refuse("acp handler settings: `command` is empty"));
        }
        if settings.protocol != "v1" {
            return Err(refuse(format!(
                "acp handler settings: protocol {:?} is not supported; only \"v1\"",
                settings.protocol
            )));
        }
        Ok(Self {
            settings: Some(settings),
        })
    }
}

impl AcpHandler {
    fn settings(&self) -> Result<&AcpSettings, ProviderError> {
        self.settings.as_ref().ok_or_else(|| {
            refuse("the acp handler needs `handler_settings` with a `command` on its Agent")
        })
    }
}

/// The lines the agent wrote outside the protocol, kept to explain its death.
fn last_words(diagnostics: &Diagnostics) -> String {
    diagnostics
        .lock()
        .map(|lines| lines.iter().cloned().collect::<Vec<_>>().join(" | "))
        .unwrap_or_default()
}

/// What became of an agent whose connection ended: how its process ended and what it last wrote.
fn lost_agent(
    process: &Object<dyn TerminalRun>,
    diagnostics: &Diagnostics,
    exit_wait_ms: i64,
) -> Option<String> {
    let how = process
        .exit_status(exit_wait_ms)
        .ok()
        .and_then(|status| ExitInfo::from_value(&status).ok())
        .filter(|exit| !exit.running)
        .map(|exit| match (exit.code, exit.signal) {
            (Some(code), _) => format!("it exited with code {code}"),
            (None, Some(signal)) => format!("it was ended by signal {signal}"),
            (None, None) => "it exited".to_owned(),
        });
    let said = last_words(diagnostics);
    match (how, said.is_empty()) {
        (None, true) => None,
        (Some(how), true) => Some(how),
        (None, false) => Some(format!("it last wrote: {said}")),
        (Some(how), false) => Some(format!("{how}; it last wrote: {said}")),
    }
}

/// One HTTP MCP server entry in ACP's form.
fn http_server(name: &str, url: &str, token: &str) -> McpServer {
    McpServer::Http(McpServerHttp::new(name, url).headers(vec![HttpHeader::new(
        "Authorization",
        format!("Bearer {token}"),
    )]))
}

/// The MCP servers a Run's environment names: the Cable tools and an assistant's own.
fn mcp_servers(
    environment: &BTreeMap<String, String>,
    assistant: Option<&AssistantMode>,
    loadout: &RunLoadout,
    working_directory: &str,
) -> Result<Vec<McpServer>, ProviderError> {
    if environment.contains_key("AI6_THEATER_MCP_URL") {
        return Err(refuse(
            "a Theater's tools replace the agent's own shell and file tools, which an ACP agent cannot be made to do: \
             it works there through the client's fs and terminal requests (`client_tools`)",
        ));
    }
    let mut servers = Vec::new();
    if let (Some(url), Some(token)) = (
        environment.get(CABLE_URL_ENV),
        environment.get(CABLE_TOKEN_ENV),
    ) {
        servers.push(http_server("ai6-cables", url, token));
    }
    for server in assistant.iter().flat_map(|mode| &mode.mcp_servers) {
        if let (Some(url), Some(token)) = (
            environment.get(&format!("{}_URL", server.env_prefix)),
            environment.get(&format!("{}_TOKEN", server.env_prefix)),
        ) {
            servers.push(http_server(&server.name, url, token));
        }
    }
    for server in &loadout.mcp_servers {
        let command = server.command_in(working_directory);
        servers.push(McpServer::Stdio(
            McpServerStdio::new(server.name.clone(), &command[0]).args(command[1..].to_vec()),
        ));
    }
    Ok(servers)
}

/// The text before the first prompt: ACP v1 has no system prompt, so the Agent's context and
/// the limits of a restricted Run go in front of the task.
fn briefing(context: &[String], restricted: bool, prompt: &str) -> String {
    let mut parts: Vec<String> = context.to_vec();
    if restricted {
        parts.push(
            "This is a read-only Run: answer from what you are given. Do not edit, delete or move files, and do not run commands."
                .to_owned(),
        );
    }
    parts.push(prompt.to_owned());
    parts.retain(|part| !part.trim().is_empty());
    parts.join("\n\n")
}

struct Launch<'a> {
    environment: &'a BTreeMap<String, String>,
    working_directory: &'a str,
    model: Option<&'a String>,
    effort: Option<&'a String>,
    restricted: bool,
    assistant: Option<&'a AssistantMode>,
    /// The Run is a Mission's at a clearance that may not run commands.
    desk: bool,
    /// What the Mission's loadout hands the agent.
    loadout: &'a RunLoadout,
    prompt: Option<String>,
    resume: Option<String>,
}

impl AcpHandler {
    fn run(
        &self,
        launch: Launch<'_>,
        terminal: Object<dyn AgentTerminal>,
    ) -> Result<Object<dyn AgentSession>, ProviderError> {
        let settings = self.settings()?;
        if !launch.loadout.is_empty() {
            if launch.restricted || launch.desk {
                return Err(ProviderError::new(
                    Status::GUATIAO_ERR_UNSUPPORTED,
                    "a Run that reads and answers, or works at desk, takes no loadout: its MCP servers \
                     are applied at field clearance",
                ));
            }
            let theater = launch.environment.contains_key(THEATER_SERVED_ENV)
                || launch.environment.contains_key("AI6_THEATER_MCP_URL");
            let weakened = launch
                .loadout
                .check(&loadout_support(), theater)
                .map_err(|reason| ProviderError::new(Status::GUATIAO_ERR_UNSUPPORTED, &reason))?;
            for line in weakened {
                eprintln!("ai6: warning: ACP loadout: {line}");
            }
        }
        if launch.environment.contains_key(THEATER_SERVED_ENV) && !settings.client_tools {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_UNSUPPORTED,
                "this Run works on a remote Theater, and AI6 cannot tell whether this ACP agent \
                 does its file and shell work through the client's fs and terminal requests, which \
                 the Station answers from the Theater, or itself, on the Station's own machine: the \
                 Run was not started. Set client_tools = true in the Agent's handler_settings when \
                 the agent uses the client's tools",
            ));
        }
        if launch.desk && !settings.unconfined_desk {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_UNSUPPORTED,
                "this Agent works at desk clearance, which allows no command tool, and AI6 does \
                 not choose an ACP agent's tools, so the Run was not started: give the Agent \
                 field clearance, or set unconfined_desk = true in its handler_settings to start \
                 it with whatever tools the agent has",
            ));
        }
        let mut environment = settings.env.clone();
        environment.extend(launch.environment.clone());
        let mut argv = vec![settings.command.clone().unwrap_or_default()];
        argv.extend(settings.args.clone());
        let spec = Spec {
            argv,
            cwd: Some(launch.working_directory.to_owned()),
            env: Some(environment),
            rows: 24,
            cols: STREAM_COLS,
        };
        let process: Arc<Object<dyn TerminalRun>> =
            Arc::new(terminal.spawn(&spec.to_value().map_err(refuse)?)?);
        let io = TerminalIo::new(process.clone(), settings.poll_ms);
        let (lines, diagnostics) = over_io(
            io.clone(),
            io.clone(),
            settings.diagnostic_lines,
            UNBOUNDED_LINE_BYTES,
        )
        .map_err(|error| ProviderError::new(Status::GUATIAO_ERR_INTERNAL, &error.to_string()))?;
        let options = AcpOptions {
            cwd: launch.working_directory.to_owned(),
            mcp_servers: mcp_servers(
                launch.environment,
                launch.assistant,
                launch.loadout,
                launch.working_directory,
            )?,
            // typed-boundary: free-form the same `_meta` table, handed to the protocol's own type
            meta: serde::Deserialize::deserialize(serde_json::Value::Object(settings.meta.clone()))
                .map_err(|error| refuse(format!("invalid ACP metadata: {error}")))?,
            model: launch.model.cloned(),
            effort: launch.effort.cloned(),
            model_option: settings.model_option.clone(),
            effort_option: settings.effort_option.clone(),
            prompt: launch.prompt,
            resume: launch.resume,
            reattach: None,
            restricted: launch.restricted,
            authenticate: None,
            initialize_timeout_ms: settings.initialize_timeout_ms,
            request_timeout_ms: settings.request_timeout_ms,
            start_timeout_ms: settings.start_timeout_ms,
            close_grace_ms: settings.close_grace_ms,
            abort_wait_ms: settings.abort_wait_ms,
            decider: Arc::new(GateDecider::from_environment(
                launch.environment,
                launch.working_directory,
            )),
            elicitor: GateElicitor::from_environment(launch.environment)
                .map(|elicitor| Arc::new(elicitor) as Arc<dyn Elicitor>),
            close_on_drop: true,
            fail_on_disconnect: true,
            limit_phrases: settings.limit_phrases.clone(),
            disconnect_detail: Some({
                let (process, diagnostics) = (process.clone(), diagnostics.clone());
                let exit_wait_ms = settings.exit_wait_ms;
                Box::new(move || lost_agent(&process, &diagnostics, exit_wait_ms))
            }),
            text_flush_bytes: settings.text_flush_bytes,
            max_tool_kinds: settings.max_tool_kinds,
            extensions: None,
            ..AcpOptions::default()
        };
        let ended = process.clone();
        let stopper = io.clone();
        let on_close: Box<dyn FnOnce() + Send> = Box::new(move || {
            let _ = ended.kill();
            stopper.stop();
        });
        AcpRun::connect(lines, options, Some(on_close))
            .map(AcpRun::into_handle)
            .map_err(|error| {
                let said = last_words(&diagnostics);
                if said.is_empty() {
                    error
                } else {
                    ProviderError::new(
                        Status::GUATIAO_ERR_INTERNAL,
                        &format!("{error}; the agent last wrote: {said}"),
                    )
                }
            })
    }
}

/// A wait in milliseconds as `coqui_acp` takes it: [`UNBOUNDED_MS`] is none.
fn wait_of(ms: u64) -> Option<Duration> {
    (ms != UNBOUNDED_MS).then(|| Duration::from_millis(ms))
}

/// One value of a select option.
fn choice_of(entry: &SessionConfigSelectOption) -> ChoiceInfo {
    ChoiceInfo {
        id: entry.value.0.to_string(),
        name: Some(entry.name.clone()),
        description: entry.description.clone(),
    }
}

/// The values of a select option, from its values or its groups'.
fn values_of(option: &SessionConfigOption) -> Vec<ChoiceInfo> {
    let SessionConfigKind::Select(select) = &option.kind else {
        return Vec::new();
    };
    match &select.options {
        SessionConfigSelectOptions::Ungrouped(entries) => entries.iter().map(choice_of).collect(),
        SessionConfigSelectOptions::Grouped(groups) => groups
            .iter()
            .flat_map(|group| group.options.iter().map(choice_of))
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether `option` is a select of `category`.
fn selects(option: &SessionConfigOption, category: &SessionConfigOptionCategory) -> bool {
    matches!(option.kind, SessionConfigKind::Select(_))
        && option.category.as_ref() == Some(category)
}

/// The select option of `category`, the first the agent lists.
fn option_of<'a>(
    options: &'a [SessionConfigOption],
    category: &SessionConfigOptionCategory,
) -> Option<&'a SessionConfigOption> {
    options.iter().find(|option| selects(option, category))
}

/// A category as the handler names it.
fn category_name(category: &SessionConfigOptionCategory) -> Option<String> {
    match category {
        SessionConfigOptionCategory::Mode => Some("mode".to_owned()),
        SessionConfigOptionCategory::Model => Some("model".to_owned()),
        SessionConfigOptionCategory::ModelConfig => Some("model_config".to_owned()),
        SessionConfigOptionCategory::ThoughtLevel => Some("thought_level".to_owned()),
        SessionConfigOptionCategory::Other(name) => Some(name.clone()),
        _ => None,
    }
}

/// Models, efforts and other options, as [`options_of`] reads them.
type OptionParts = (
    Answer<Vec<ModelInfo>>,
    Answer<Vec<ChoiceInfo>>,
    Answer<Vec<ConfigInfo>>,
);

/// The models, efforts and other options among the options an agent listed. An agent that lists
/// its options and has none of a category leaves that part unknown, with a reason: only the
/// agent's own `NotSupported` is passed on as not supported.
fn options_of(options: &[SessionConfigOption]) -> OptionParts {
    let models = match option_of(options, &SessionConfigOptionCategory::Model) {
        Some(option) => Answer::known(
            values_of(option)
                .into_iter()
                .map(|choice| ModelInfo {
                    id: choice.id,
                    name: choice.name,
                    description: choice.description,
                    efforts: Vec::new(),
                })
                .collect(),
        ),
        None => Answer::unknown("the agent offers no model to choose before a Run"),
    };
    let efforts = match option_of(options, &SessionConfigOptionCategory::ThoughtLevel) {
        Some(option) => Answer::known(values_of(option)),
        None => Answer::unknown("the agent offers no effort to choose before a Run"),
    };
    let config = options
        .iter()
        .filter(|option| {
            !(selects(option, &SessionConfigOptionCategory::Model)
                || selects(option, &SessionConfigOptionCategory::ThoughtLevel))
        })
        .map(|option| ConfigInfo {
            id: option.id.0.to_string(),
            name: option.name.clone(),
            description: option.description.clone(),
            category: option.category.as_ref().and_then(category_name),
            current: match &option.kind {
                SessionConfigKind::Select(select) => Some(select.current_value.0.to_string()),
                SessionConfigKind::Boolean(flag) => Some(flag.current_value.to_string()),
                _ => None,
            },
            values: values_of(option),
        })
        .collect();
    (models, efforts, Answer::known(config))
}

/// A part of the agent's answer as the handler gives it: its own three outcomes, passed on.
fn passed<T, U>(answer: coqui_acp::Answer<T>, known: impl FnOnce(T) -> U) -> Answer<U> {
    match answer {
        coqui_acp::Answer::Known(value) => Answer::known(known(value)),
        coqui_acp::Answer::Unknown(reason) => Answer::unknown(reason),
        coqui_acp::Answer::NotSupported => Answer::NotSupported,
    }
}

/// The modes of the agent's `SessionModeState`.
fn modes_of(state: &SessionModeState) -> Vec<ChoiceInfo> {
    state
        .available_modes
        .iter()
        .map(|mode| ChoiceInfo {
            id: mode.id.0.to_string(),
            name: Some(mode.name.clone()),
            description: mode.description.clone(),
        })
        .collect()
}

/// The sessions of the agent's `session/list`.
fn sessions_of(list: &coqui_acp::SessionList) -> SessionList {
    SessionList {
        sessions: list
            .sessions
            .iter()
            .filter_map(|session| {
                Some(SessionInfo {
                    id: session.session_id.0.to_string(),
                    title: session.title.clone(),
                    directory: Some(session.cwd.to_str()?.to_owned()),
                    updated_at: session.updated_at.clone(),
                })
            })
            .collect(),
        incomplete: list.incomplete.clone(),
    }
}

/// What the agent said, as the handler gives it: each part keeps the outcome the agent gave.
fn start_options_of(described: coqui_acp::Description) -> StartOptions {
    let (models, efforts, config) = match described.options {
        coqui_acp::Answer::Known(options) => options_of(&options),
        coqui_acp::Answer::Unknown(reason) => (
            Answer::unknown(reason.clone()),
            Answer::unknown(reason.clone()),
            Answer::unknown(reason),
        ),
        coqui_acp::Answer::NotSupported => (
            Answer::NotSupported,
            Answer::NotSupported,
            Answer::NotSupported,
        ),
    };
    StartOptions {
        models,
        efforts,
        modes: passed(described.modes, |state| modes_of(&state)),
        config,
        sessions: passed(described.sessions, |list| sessions_of(&list)),
    }
}

impl AcpHandler {
    /// Starts the agent with exactly `environment` over the settings' own, as a Run would
    /// be, and asks what it offers before any Run; the agent is ended once it has answered.
    fn describe(&self, environment: BTreeMap<String, String>) -> Result<StartOptions, String> {
        let settings = self.settings().map_err(|error| error.to_string())?;
        let mut merged = settings.env.clone();
        merged.extend(environment);
        let mut child = Command::new(settings.command())
            .args(&settings.args)
            .env_clear()
            .envs(&merged)
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("{} could not be started: {error}", settings.command()))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "{} has no standard input or output",
                settings.command()
            ));
        };
        let described = over_io(stdout, stdin, 0, UNBOUNDED_LINE_BYTES)
            .map_err(|error| error.to_string())
            .and_then(|(lines, _)| {
                Exchange::new()
                    .client_info("ai6", env!("CARGO_PKG_VERSION"))
                    .initialize_timeout(wait_of(settings.initialize_timeout_ms))
                    .request_timeout(wait_of(settings.request_timeout_ms))
                    .describe_limits(
                        DescribeLimits::new()
                            .options(settings.describe_options)
                            .values(settings.describe_values)
                            .modes(settings.describe_modes)
                            .sessions(settings.describe_runs)
                            .text(settings.describe_text_bytes)
                            .pages(settings.describe_pages),
                    )
                    .describe(lines)
                    .map_err(|error| format!("the agent could not be asked: {error}"))
            });
        let _ = child.kill();
        let _ = child.wait();
        Ok(start_options_of(described?))
    }
}

impl AgentHandler for AcpHandler {
    /// What an ACP agent carries out is what it advertises (`compact`) and what ACP gives every
    /// client (`session/new` on the connection), which only a session knows: this says what the
    /// handler may do, and a session refuses a command its agent cannot carry out.
    fn session_commands(&self) -> Result<ai6::SessionCommands, ProviderError> {
        Ok(ai6::SessionCommands {
            compact: true,
            clear: true,
            unsupported_because: None,
        })
    }

    /// An ACP agent's usage is what its failed turns say: a refusal read as a limit is the only
    /// figure, and nothing reads it between turns.
    fn usage_support(&self) -> Result<ai6::UsageSupport, ProviderError> {
        Ok(ai6::UsageSupport::new(vec![ai6::UsageSource::Inferred], false).needs_turn(true))
    }

    /// An ACP agent speaks JSON-RPC on plain pipes.
    fn stdio(&self) -> Result<HarnessStdio, ProviderError> {
        Ok(HarnessStdio::Json)
    }

    /// The `command` of its settings; without settings there is none to name.
    fn program(&self) -> Result<Option<String>, ProviderError> {
        Ok(self
            .settings
            .as_ref()
            .map(|settings| settings.command().to_owned()))
    }

    /// What the agent offers before any Run, asked of it: its model, effort and other options,
    /// its modes and its sessions, each with the outcome the agent gave (it said, it could not
    /// tell and why, or it does not offer the question). An agent that cannot be started is
    /// unknown in every part, with the reason.
    fn start_options(
        &self,
        environment: BTreeMap<String, String>,
    ) -> Result<StartOptions, ProviderError> {
        Ok(self
            .describe(environment)
            .unwrap_or_else(StartOptions::unknown))
    }

    /// AI6 does not choose an ACP agent's tools, so it cannot keep commands from a `desk` Run.
    fn clearance_refusal(&self, clearance: String) -> Result<Option<String>, ProviderError> {
        let settings = self.settings()?;
        Ok(
            (!clearance_runs_commands(&clearance) && !settings.unconfined_desk).then(|| {
                "AI6 does not choose an ACP agent's tools, so it cannot keep commands from a Run \
             at this clearance, and the route's unconfined_desk is not set"
                    .to_owned()
            }),
        )
    }

    /// An ACP agent starts the stdio MCP servers `session/new` hands it; ACP has no way to deny one
    /// of a server's tools or to ask for a sandbox, which the agent applies, or not, itself.
    fn loadout_support(&self) -> Result<LoadoutSupport, ProviderError> {
        Ok(loadout_support())
    }

    /// `unconfined_desk`: a `desk` Run runs with the agent's own tools. `client_tools`: a Run on a
    /// remote Theater trusts the agent to work only through the client.
    fn weakenings(&self) -> Result<Vec<String>, ProviderError> {
        let Some(settings) = &self.settings else {
            return Ok(Vec::new());
        };
        let mut weakenings = Vec::new();
        if settings.unconfined_desk {
            weakenings.push(
                "unconfined_desk starts its desk Runs with whatever tools the ACP agent has, \
                 commands among them"
                    .to_owned(),
            );
        }
        if settings.client_tools {
            weakenings.push(
                "client_tools starts the ACP agent's Runs on a remote Theater on the word that it \
                 does its file and shell work only through the client's fs and terminal requests; \
                 one that does its own acts on the Station's machine"
                    .to_owned(),
            );
        }
        Ok(weakenings)
    }

    fn start(
        &self,
        request: AgentStart,
        terminal: Object<dyn AgentTerminal>,
    ) -> Result<Object<dyn AgentSession>, ProviderError> {
        let restricted = request.answer_only || request.assistant.is_some();
        let mut context = request
            .overlays
            .routed_context(&request.initial_context, false);
        if let Some(ledger) = &request.ledger {
            let session = ledger.session.clone().unwrap_or_else(new_session_id);
            let document = &ledger.document;
            let seeded = seed(
                document,
                &SeedRequest::new("acp", &request.working_directory, &session),
            )
            .map_err(refuse)?;
            match &seeded.seeding {
                Seeding::Context { text } => {
                    context.push(text.clone());
                    context.push(seeded.replay_note());
                }
                Seeding::Refused { reason } => {
                    return Err(ProviderError::new(Status::GUATIAO_ERR_UNSUPPORTED, reason));
                }
                _ => {}
            }
        }
        self.run(
            Launch {
                environment: &request.environment,
                working_directory: &request.working_directory,
                model: request.model.as_ref(),
                effort: request.effort.as_ref(),
                restricted,
                assistant: request.assistant.as_ref(),
                desk: !restricted && !clearance_runs_commands(&request.clearance),
                loadout: &request.loadout,
                prompt: Some(briefing(&context, restricted, &request.prompt)),
                resume: None,
            },
            terminal,
        )
    }

    fn resume(
        &self,
        request: AgentResume,
        terminal: Object<dyn AgentTerminal>,
    ) -> Result<Object<dyn AgentSession>, ProviderError> {
        let restricted = request.answer_only || request.assistant.is_some();
        self.run(
            Launch {
                environment: &request.environment,
                working_directory: &request.working_directory,
                model: request.model.as_ref(),
                effort: request.effort.as_ref(),
                restricted,
                assistant: request.assistant.as_ref(),
                desk: !restricted && !clearance_runs_commands(&request.clearance),
                loadout: &request.loadout,
                prompt: request.message.clone(),
                resume: Some(request.run_id.to_string()),
            },
            terminal,
        )
    }
}

/// What this handler applies of a loadout: the servers, nothing of their tools or a sandbox.
fn loadout_support() -> LoadoutSupport {
    let sandbox = "ACP has no sandbox the Station can ask an agent for: the agent applies its own, \
                   or none";
    LoadoutSupport {
        mcp: None,
        mcp_deny: Some("ACP has no way to deny an MCP server's tools to an agent".to_owned()),
        sandbox_write: Some(sandbox.to_owned()),
        sandbox_no_network: Some(sandbox.to_owned()),
        sandbox_hosts: Some(sandbox.to_owned()),
    }
}

#[cfg(test)]
mod route_tests {
    use super::*;

    fn handler(settings: &str) -> AcpHandler {
        let table: toml::Table = toml::from_str(settings).unwrap();
        let value = ai6::provider_settings::table_value(&table).unwrap();
        AcpHandler::try_from(AcpSettings::from_value(&value).unwrap()).unwrap()
    }

    #[test]
    fn an_acp_agents_usage_is_what_its_failed_turns_say() {
        let support = handler("command = \"x\"\n").usage_support().unwrap();
        assert_eq!(support.sources, [ai6::UsageSource::Inferred]);
        assert!(support.needs_turn, "a Station never asks it to read one");
    }

    #[test]
    fn it_cannot_hold_a_run_to_a_plan_however_it_is_set() {
        for settings in [
            "command = \"grok\"
",
            "command = \"grok\"
unconfined_desk = true
",
        ] {
            let refused = handler(settings).read_only_refusal().unwrap();
            assert!(refused.is_some(), "{settings}");
        }
    }

    #[test]
    fn it_refuses_desk_unless_unconfined_and_keeps_its_limit_words() {
        let confined = handler("command = \"grok\"\n");
        assert!(
            confined
                .clearance_refusal("desk".to_owned())
                .unwrap()
                .is_some()
        );
        assert_eq!(
            confined.clearance_refusal("field".to_owned()).unwrap(),
            None
        );
        let unconfined = handler("command = \"grok\"\nunconfined_desk = true\n");
        assert_eq!(
            unconfined.clearance_refusal("desk".to_owned()).unwrap(),
            None
        );
        assert!(
            confined
                .settings()
                .unwrap()
                .limit_phrases
                .iter()
                .any(|phrase| phrase == "usage-exhausted"),
            "the Grok CLI's words count by default"
        );
        let run = |text: &str| {
            let settings = confined.settings().unwrap();
            let phrases: Vec<&str> = settings.limit_phrases.iter().map(String::as_str).collect();
            ai6::infer_limit(text, &phrases).is_some()
        };
        assert!(
            run("Rate limited: try again later"),
            "the shared words count by default"
        );
        assert!(
            !run("503 No capacity available"),
            "a shortage of capacity is no quota"
        );
        assert!(
            run("Internal error: API error (status 402 Payment Required): \
                 personal-team-blocked:spending-limit: You have run out of credits"),
            "Grok out of credits is a limit"
        );
        let own = handler("command = \"x\"\nlimit_phrases = [\"out of credits\"]\n");
        assert_eq!(
            own.settings().unwrap().limit_phrases,
            ["out of credits"],
            "a setting replaces them"
        );
    }
}

#[cfg(test)]
mod option_tests {
    use agent_client_protocol::schema::v1::{SessionConfigOption, SessionModeState};
    use serde_json::json;

    use super::*;

    /// What an agent lists, in the wire form the protocol writes it.
    fn listed() -> Vec<SessionConfigOption> {
        serde_json::from_value(json!([
            {"id": "model", "name": "Model", "category": "model", "type": "select",
             "currentValue": "fast", "options": [
                {"value": "fast", "name": "Fast", "description": "quick"},
                {"value": "deep", "name": "Deep"}]},
            {"id": "tier", "name": "Tier", "category": "model", "type": "select",
             "currentValue": "a", "options": [
                {"group": "g1", "name": "One", "options": [
                    {"value": "a", "name": "A"}, {"value": "b", "name": "B", "description": "bee"}]},
                {"group": "g2", "name": "Two", "options": [{"value": "c", "name": "C"}]}]},
            {"id": "effort", "name": "Effort", "category": "thought_level", "type": "select",
             "currentValue": "low", "options": [
                {"value": "low", "name": "Low"}, {"value": "high", "name": "High", "description": "more"}]},
            {"id": "mode", "name": "Mode", "description": "how it works", "category": "mode",
             "type": "select", "currentValue": "plan", "options": [{"value": "plan", "name": "Plan"}]},
            {"id": "verbose", "name": "Verbose", "type": "boolean", "currentValue": true},
            {"id": "quiet", "name": "Quiet", "category": "model", "type": "boolean", "currentValue": false},
            {"id": "custom", "name": "Custom", "category": "x_custom", "type": "select",
             "currentValue": "z", "options": [{"value": "z", "name": "Z"}]},
            {"id": "bare", "name": "Bare", "type": "select", "currentValue": "q", "options": []}
        ]))
        .unwrap()
    }

    #[test]
    fn options_and_modes_are_read_as_recorded() {
        let (models, efforts, config) = super::options_of(&listed());
        let modes: SessionModeState = serde_json::from_value(json!({
            "currentModeId": "ask",
            "availableModes": [
                {"id": "ask", "name": "Ask", "description": "asks first"},
                {"id": "code", "name": "Code"}]
        }))
        .unwrap();
        let text = format!(
            "models: {models:#?}\nefforts: {efforts:#?}\nconfig: {config:#?}\nmodes: {:#?}\n",
            modes_of(&modes)
        );
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/options.txt");
        if std::env::var_os("AI6_BLESS").is_some() {
            std::fs::write(&path, &text).unwrap();
        }
        assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    }
}
