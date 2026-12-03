//! Claude Code's stream-json implementation of AI6's AgentHandler contract.

#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

ai6::guatiao::providers!(ClaudeHandler);

mod loadout;
mod terminal;

#[cfg(test)]
mod fixed;

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use ai6::directorates::m::assistant::SKILLS_PLUGIN;
use ai6::directorates::m::identity::RunId;
use ai6::directorates::q::terminal::{AgentTerminal, exit_code_text};
use ai6::directorates::section_00::agent::{
    AgentHandler, AgentResume, AgentStart, Answer, AssistantMode, ChoiceInfo, ModelInfo,
    RunOverlays, RunRecordFile, RunRecordQuery, StartOptions, clearance_reads_only,
    clearance_runs_commands,
};
use ai6::directorates::section_00::assistant::{SCRIPT_ENVIRONMENT, credential_dir_var};
use ai6::directorates::section_00::denied::DenyList;
use ai6::directorates::section_00::gate::{GATE_PROGRAM_ENV, WEB_GATE_ARGS};
use ai6::directorates::section_00::ledger_seed::{
    CLAUDE, SeedRequest, discard_transcript, new_session_id, write_transcript,
};
use ai6::directorates::section_00::listing;
use ai6::directorates::section_00::loadout::LoadoutSupport;
use ai6::directorates::section_00::programs;
use ai6::directorates::section_00::records;
use ai6::guatiao::library::{Object, ProviderError};
use ai6::guatiao::{FromValue, Provider, Schema, Status, ToValue};
use ai6::micro_usd;
use ai6::{
    AgentEvent, AgentMessage, AgentSession, Bucket, BucketStatus, DENIED_EVENT, LIMIT_EVENT,
    LimitHit, Refill, SessionChange, SessionCommand, Spend, UsageReport, UsageSource, UsageSupport,
    infer_limit,
};
use coqui_acp_claude::harness::event::{Content, Event as ClaudeEvent};
use coqui_acp_claude::harness::mode::Mode as NeutralMode;
use coqui_acp_claude::{
    ClaudeLaunch, ClaudeSession as Session, ClaudeSettings as DriverSettings, Error as ClaudeError,
    SessionStart,
};
use serde_json::{Value, json};

use terminal::{Link, TerminalSpawn};

/// Claude Code AgentHandler configuration.
#[derive(Debug, Clone, ToValue, FromValue, Schema)]
#[map(crate = ::ai6::guatiao, deny_unknown_fields)]
pub struct ClaudeConfig {
    /// Executable visible to the AI6-owned terminal environment.
    #[map(default = String::from("claude"))]
    pub executable: String,
    /// Bytes of one line of Claude Code's output the Run holds before handing over what it
    /// has. Default 67108864 (64 MiB).
    #[map(default = 64 * 1024 * 1024)]
    pub json_line_bytes: u64,
    /// Bytes of one terminal control sequence before it is dropped. Default 64.
    #[map(default = 64)]
    pub csi_bytes: u64,
    /// How many of the last non-JSON lines a failed Run quotes. Default 8.
    #[map(default = 8)]
    pub tail_lines: u64,
    /// Bytes of each of those lines a failed Run quotes. Default 512.
    #[map(default = 512)]
    pub tail_line_bytes: u64,
    /// Milliseconds a closing Run waits for Claude Code to have exited. Default 2000.
    #[map(default = 2_000)]
    pub close_wait_ms: u64,
    /// Milliseconds the end of the output waits for Claude Code's exit status. Default 1000.
    #[map(default = 1_000)]
    pub exit_wait_ms: u64,
    /// Milliseconds a listing of the models an account may use waits for Claude Code to answer.
    /// Default 30000.
    #[map(default = 30_000)]
    pub models_wait_ms: u64,
    /// Milliseconds a starting Run waits for Claude Code to answer its `initialize` request.
    /// Claude Code answers only after its `SessionStart` hooks have run, so a slow host or a
    /// user with several hooks needs more. Default 30000.
    #[map(default = 30_000)]
    pub initialize_wait_ms: u64,
    /// Claude Code permission rules added to the allow list of a Mission's tools. A rule for a
    /// tool the list keeps out (`WebFetch(domain:example.com)`, or `Bash` at `desk`) offers that
    /// tool and lifts its default denial. Each rule starts with a letter.
    #[schema(section = "agent")]
    #[map(default)]
    pub allowed_tools: Vec<String>,
    /// Permission rules added to the deny list; a deny rule beats an allow rule.
    #[schema(section = "agent")]
    #[map(default)]
    pub denied_tools: Vec<String>,
}

impl Default for ClaudeConfig {
    fn default() -> Self {
        Self {
            executable: String::from("claude"),
            json_line_bytes: 64 * 1024 * 1024,
            csi_bytes: 64,
            tail_lines: 8,
            tail_line_bytes: 512,
            close_wait_ms: 2_000,
            exit_wait_ms: 1_000,
            models_wait_ms: 30_000,
            initialize_wait_ms: 30_000,
            allowed_tools: Vec::new(),
            denied_tools: Vec::new(),
        }
    }
}

/// What an Agent's `handler_settings` change about a Mission's tools, on top of [`FIELD_ALLOWED`]
/// and [`FIELD_DENIED`] and, at `desk`, [`DESK_DENIED`]. Answer-only and assistant Runs ignore
/// them. Unknown keys are refused.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ClaudeSettings {
    /// Claude Code permission rules added to the allow list. A rule for a tool the list keeps
    /// out (`WebFetch(domain:example.com)`, or `Bash` at `desk`) offers that tool and lifts its
    /// default denial.
    allowed_tools: Vec<String>,
    /// Claude Code permission rules added to the deny list; a deny rule beats an allow rule.
    denied_tools: Vec<String>,
}

impl ClaudeSettings {
    /// Reads an Agent's settings. Each rule must start with a letter, so that none is read as
    /// another option of the variadic flag it goes in.
    fn of(config: &ClaudeConfig) -> Result<Self, String> {
        let settings = Self {
            allowed_tools: config.allowed_tools.clone(),
            denied_tools: config.denied_tools.clone(),
        };
        for rule in settings.allowed_tools.iter().chain(&settings.denied_tools) {
            if !rule.starts_with(|first: char| first.is_ascii_alphabetic()) {
                return Err(format!("{rule:?} is not a Claude Code permission rule"));
            }
        }
        Ok(settings)
    }
}

/// The `request_id` of the `initialize` request that lists models.
const MODELS_REQUEST: &str = "ai6-models";

/// The format of Claude Code's Run transcript.
pub const RECORD_FORMAT: &str = "claude-code-jsonl";

/// Claude Code's transcript of the Run `query` names, when it is on this host.
fn claude_record(query: &RunRecordQuery) -> Option<RunRecordFile> {
    if !records::file_safe(&query.run_id) {
        return None;
    }
    let root = records::configured_dir(&query.environment, "CLAUDE_CONFIG_DIR", ".claude")?;
    let name = format!("{}.jsonl", query.run_id);
    let path = records::find_file(&root.join("projects"), 1, &|file| file == name)?;
    Some(RunRecordFile {
        path: path.to_string_lossy().into_owned(),
        format: RECORD_FORMAT.to_owned(),
    })
}

/// The efforts `--effort` takes (Claude Code 2.1.318); a model takes them only where it says so.
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The `initialize` control request that makes Claude Code list its models.
fn models_request() -> Value {
    json!({
        "type": "control_request",
        "request_id": MODELS_REQUEST,
        "request": {"subtype": "initialize"}
    })
}

/// The models in Claude Code's answer to `initialize`, as `coqui_acp_claude` reads them; unknown
/// when the answer has none. The answer's `account` is never read.
fn models_of(answer: &Value) -> Answer<Vec<ModelInfo>> {
    let response = &answer["response"];
    if response["subtype"] != "success" {
        return Answer::unknown("Claude Code refused the request to list its models");
    }
    let Some(models) = coqui_acp_claude::models_of(&response["response"]) else {
        return Answer::unknown("this Claude Code does not list its models");
    };
    let raw = response["response"]["models"].as_array();
    Answer::known(
        models
            .into_iter()
            .map(|model| {
                let resolved = model
                    .resolved
                    .as_deref()
                    .filter(|resolved| *resolved != model.id);
                let description = match (model.description.as_deref(), resolved) {
                    (Some(text), Some(resolved)) => {
                        Some(format!("{text} (resolves to {resolved})"))
                    }
                    (Some(text), None) => Some(text.to_owned()),
                    (None, Some(resolved)) => Some(format!("resolves to {resolved}")),
                    (None, None) => None,
                };
                // A model that says it takes effort and names no levels takes the CLI's own.
                let takes_effort = raw
                    .into_iter()
                    .flatten()
                    .any(|entry| entry["value"] == model.id && entry["supportsEffort"] == true);
                let efforts = if !model.efforts.is_empty() {
                    model.efforts
                } else if takes_effort {
                    EFFORTS.iter().map(|effort| (*effort).to_owned()).collect()
                } else {
                    Vec::new()
                };
                ModelInfo {
                    name: (model.name != model.id).then_some(model.name),
                    id: model.id,
                    description,
                    efforts,
                }
            })
            .collect(),
    )
}

/// What Claude Code can start with: its models from `initialize` (each with the efforts it
/// takes), the efforts its command line takes, the modes `coqui-acp-claude` maps to its
/// permission modes, and nothing else, since it has no other option to choose and no command
/// that lists its sessions.
fn start_options_of(models: Answer<Vec<ModelInfo>>) -> StartOptions {
    StartOptions {
        models,
        efforts: Answer::known(EFFORTS.iter().map(|id| ChoiceInfo::of(*id)).collect()),
        modes: Answer::known(
            NeutralMode::ALL
                .into_iter()
                .map(|mode| ChoiceInfo {
                    id: mode.id().to_owned(),
                    name: Some(mode.name().to_owned()),
                    description: Some(mode.description().to_owned()),
                })
                .collect(),
        ),
        config: Answer::NotSupported,
        sessions: Answer::NotSupported,
    }
}

/// Starts and resumes Claude Code streams for AI6 Agent Runs.
#[derive(Provider)]
#[provider(
    AgentHandler,
    id = "claude",
    name = "Claude Code",
    crate = ::ai6::guatiao,
    config = ClaudeConfig
)]
pub struct ClaudeHandler {
    config: ClaudeConfig,
    settings: ClaudeSettings,
}

impl TryFrom<ClaudeConfig> for ClaudeHandler {
    type Error = ProviderError;

    fn try_from(config: ClaudeConfig) -> Result<Self, Self::Error> {
        if config.executable.trim().is_empty() {
            return Err(refuse(
                Status::GUATIAO_ERR_BAD_VALUE,
                "Claude executable is empty",
            ));
        }
        let settings = ClaudeSettings::of(&config).map_err(|reason| {
            refuse(
                Status::GUATIAO_ERR_BAD_VALUE,
                format!("handler_settings: {reason}"),
            )
        })?;
        Ok(Self { config, settings })
    }
}

impl AgentHandler for ClaudeHandler {
    /// Claude Code states its usage only in a turn's events: a `result` carries the process's
    /// running spend and a `rate_limit_event` a window. Nothing reads it between turns, so a
    /// Station keeps a timed retry for a limited account instead of polling.
    fn usage_support(&self) -> Result<UsageSupport, ProviderError> {
        Ok(UsageSupport::new(vec![UsageSource::Reported], true).needs_turn(true))
    }

    /// Claude Code with `-p` and stream-json reads JSON lines from standard input, which must not
    /// be a terminal: on one it exits at once.
    fn stdio(&self) -> Result<ai6::HarnessStdio, ProviderError> {
        Ok(ai6::HarnessStdio::Json)
    }

    /// `/compact` and `/clear` are slash commands Claude Code runs as user turns in stream-json
    /// input, in the process that holds the conversation.
    fn session_commands(&self) -> Result<ai6::SessionCommands, ProviderError> {
        Ok(ai6::SessionCommands {
            compact: true,
            clear: true,
            unsupported_because: None,
        })
    }

    fn read_only_refusal(&self) -> Result<Option<String>, ProviderError> {
        Ok(None)
    }

    fn program(&self) -> Result<Option<String>, ProviderError> {
        Ok(Some(self.config.executable.clone()))
    }

    /// Claude Code takes stdio MCP servers (`--mcp-config`) and filters a server's tools by rule; its
    /// sandbox, where one runs (macOS, Linux and WSL2 with `bwrap` and `socat`), limits the commands
    /// a Run starts to the profile's writes and hosts.
    fn loadout_support(&self) -> Result<LoadoutSupport, ProviderError> {
        Ok(loadout::support(std::env::var_os("PATH")))
    }

    /// stream-json's user message takes base64 `image` blocks beside its text.
    fn image_input(&self) -> Result<Option<String>, ProviderError> {
        Ok(None)
    }

    /// Claude Code keeps each Run as `projects/<directory>/<run>.jsonl` under its
    /// configuration directory (`CLAUDE_CONFIG_DIR`, else `~/.claude`), one JSON object per
    /// line.
    fn run_record(&self, query: RunRecordQuery) -> Result<Option<RunRecordFile>, ProviderError> {
        Ok(claude_record(&query))
    }

    /// Claude Code's sandbox runs on macOS (Seatbelt, built in) and on Linux and WSL2 with
    /// `bwrap` and `socat` on the harness's `PATH`; on native Windows it runs commands
    /// unsandboxed (code.claude.com/docs/en/sandboxing). WSL1 passes this check and is caught
    /// by `failIfUnavailable`, which makes Claude Code exit at start.
    fn assistant_scripts(
        &self,
        environment: BTreeMap<String, String>,
    ) -> Result<Option<String>, ProviderError> {
        Ok(script_sandbox_missing(
            std::env::consts::OS,
            environment
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("PATH"))
                .map(|(_, path)| std::ffi::OsString::from(path))
                .or_else(|| std::env::var_os("PATH")),
        ))
    }

    /// An assistant's web tools are offered only to the hosts its network lists, and its scripts
    /// run in the sandbox with those hosts and no other.
    fn assistant_network(&self) -> Result<Option<String>, ProviderError> {
        Ok(None)
    }

    /// Under `--restricted`, Claude Code 2.1.311 loads skills only from a `--plugin-dir`
    /// plugin, which holds exactly the assistant's.
    fn assistant_skills(&self) -> Result<Option<String>, ProviderError> {
        Ok(None)
    }

    /// Each rule of `allowed_tools` that a default list does not hold. A rule the settings deny as
    /// well allows nothing, so it is not one. A rule for what only `desk` keeps out is one however
    /// the Agent is configured, since any Agent can come to work at `desk`.
    fn weakenings(&self) -> Result<Vec<String>, ProviderError> {
        let denied = &self.settings.denied_tools;
        Ok(self
            .settings
            .allowed_tools
            .iter()
            .filter(|rule| !denied.contains(rule))
            .filter_map(|rule| {
                if DESK_DENIED.contains(&rule_tool(rule)) {
                    Some(format!(
                        "allowed_tools adds {rule} to what its desk Runs may call"
                    ))
                } else if FIELD_ALLOWED.contains(&rule.as_str()) {
                    None
                } else {
                    Some(format!(
                        "allowed_tools adds {rule} to what its field Runs may call"
                    ))
                }
            })
            .collect())
    }

    /// Claude Code answers an `initialize` control request with the models its account may
    /// pick (`models[].value`, `displayName`, `resolvedModel`, the efforts each takes), before
    /// any model turn and with no network. The list follows the kind of login the environment
    /// gives it (an API key, a subscription, a gateway), not a check of the account's standing.
    /// Its efforts and permission modes are what its command line takes; it has no other
    /// option to choose and no command that lists its sessions, so those are not supported.
    fn start_options(
        &self,
        environment: BTreeMap<String, String>,
    ) -> Result<StartOptions, ProviderError> {
        let wait = std::time::Duration::from_millis(self.config.models_wait_ms);
        let asked = listing::ask(
            &self.config.executable,
            &[
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
            ],
            &environment,
            wait,
            |harness| {
                harness.send(&models_request())?;
                harness.next_where(|line| {
                    line["type"] == "control_response"
                        && line["response"]["request_id"] == MODELS_REQUEST
                })
            },
        );
        Ok(start_options_of(match asked {
            Ok(answer) => models_of(&answer),
            Err(reason) => Answer::unknown(reason),
        }))
    }

    fn start(
        &self,
        request: AgentStart,
        terminal: Object<dyn AgentTerminal>,
    ) -> Result<Object<dyn ai6::AgentSession>, ProviderError> {
        let minimum_version = request
            .environment
            .get(THEATER_PLUGIN_MIN_VERSION_ENV)
            .cloned();
        let mut argv = Vec::new();
        let private = add_context(
            &mut argv,
            &request
                .overlays
                .with_routing(&request.initial_context, true),
            request.assistant.as_ref(),
        )?;
        add_launch_options(
            &mut argv,
            request.model.as_deref(),
            request.effort.as_deref(),
        );
        add_budget(&mut argv, request.max_cost_micro_usd);
        if let Some(turns) = request
            .environment
            .get(TRIAL_MAX_TURNS_ENV)
            .and_then(|turns| turns.parse::<std::num::NonZeroU32>().ok())
        {
            argv.extend(["--max-turns".to_owned(), turns.to_string()]);
        }
        let mode = Mode {
            project_settings: request.project_settings,
            project_mcp: request.project_mcp,
            answer_only: request.answer_only,
            commands: clearance_runs_commands(&request.clearance),
            reads_only: clearance_reads_only(&request.clearance),
        };
        add_settings(
            &mut argv,
            &request.environment,
            &request.working_directory,
            mode,
            &self.settings,
            request.assistant.as_ref(),
            &request.overlays,
        )?;
        loadout::apply(
            &mut argv,
            &request.loadout,
            &request.environment,
            &request.working_directory,
            request.answer_only
                || request.assistant.is_some()
                || clearance_reads_only(&request.clearance),
        )?;
        // Where a transcript was written, so a start that fails leaves none behind.
        let mut written = None;
        let (session, expected_run_id) = if let Some(ledger) = &request.ledger {
            let config_dir = records::configured_dir(
                &request.environment,
                "CLAUDE_CONFIG_DIR",
                ".claude",
            )
            .ok_or_else(|| {
                refuse(
                    Status::GUATIAO_ERR_INTERNAL,
                    "Claude Code's configuration directory (`CLAUDE_CONFIG_DIR` or `HOME`) is not set",
                )
            })?;
            let session = ledger.session.clone().unwrap_or_else(new_session_id);
            let expected = RunId::try_new(session.clone())
                .map_err(|error| refuse(Status::GUATIAO_ERR_BAD_VALUE, error.to_string()))?;
            let document = &ledger.document;
            let seed = SeedRequest::new(CLAUDE, &request.working_directory, &session);
            write_transcript(document, &seed, &config_dir)
                .map_err(|why| refuse(Status::GUATIAO_ERR_BAD_VALUE, why))?;
            written = Some((session.clone(), config_dir));
            (SessionStart::Resume(session), Some(expected))
        } else {
            (SessionStart::Chosen, None)
        };
        let started = open(Opening {
            config: &self.config,
            terminal,
            flags: argv,
            cwd: &request.working_directory,
            environment: harness_environment(
                &request.environment,
                request.answer_only || request.assistant.is_some(),
                request.assistant.as_ref(),
            ),
            session,
            expected_run_id,
            restricted: restriction(request.answer_only, request.assistant.as_ref()),
            private,
            minimum_version,
        });
        let operation = match started {
            Ok(operation) => operation,
            Err(error) => {
                if let Some((session, config_dir)) = &written {
                    discard_transcript(CLAUDE, session, config_dir);
                }
                return Err(error);
            }
        };
        // An empty prompt is the Station holding the first message until the hook that turns this Run's tools to
        // its Theater is in force; it sends the message itself then.
        if !request.prompt.is_empty()
            && let Err(error) = operation.send(&request.prompt)
        {
            let _ = operation.close();
            if let Some((session, config_dir)) = &written {
                discard_transcript(CLAUDE, session, config_dir);
            }
            return Err(error);
        }
        Ok(operation.into_object())
    }

    fn resume(
        &self,
        request: AgentResume,
        terminal: Object<dyn AgentTerminal>,
    ) -> Result<Object<dyn ai6::AgentSession>, ProviderError> {
        let minimum_version = request
            .environment
            .get(THEATER_PLUGIN_MIN_VERSION_ENV)
            .cloned();
        let expected_run_id = request.run_id.clone();
        let mut argv = Vec::new();
        // Claude Code 2.1.310 reuses the system prompt it recorded with the Run
        // (`--system-prompt-snapshot`, on by default) until the Run is compacted; after
        // that, or with the snapshot off, it builds the prompt from this launch's flags.
        let private = add_context(
            &mut argv,
            &request
                .overlays
                .with_routing(&request.initial_context, true),
            request.assistant.as_ref(),
        )?;
        add_launch_options(
            &mut argv,
            request.model.as_deref(),
            request.effort.as_deref(),
        );
        add_budget(&mut argv, request.max_cost_micro_usd);
        // Flags, not the Run's record, decide the tools: Claude Code 2.1.316 resumed a Run
        // started with `Bash` and without it on the flags of each launch, either way round.
        let mode = Mode {
            project_settings: request.project_settings,
            project_mcp: request.project_mcp,
            answer_only: request.answer_only,
            commands: clearance_runs_commands(&request.clearance),
            reads_only: clearance_reads_only(&request.clearance),
        };
        add_settings(
            &mut argv,
            &request.environment,
            &request.working_directory,
            mode,
            &self.settings,
            request.assistant.as_ref(),
            &request.overlays,
        )?;
        loadout::apply(
            &mut argv,
            &request.loadout,
            &request.environment,
            &request.working_directory,
            request.answer_only
                || request.assistant.is_some()
                || clearance_reads_only(&request.clearance),
        )?;
        let operation = open(Opening {
            config: &self.config,
            terminal,
            flags: argv,
            cwd: &request.working_directory,
            environment: harness_environment(
                &request.environment,
                request.answer_only || request.assistant.is_some(),
                request.assistant.as_ref(),
            ),
            session: SessionStart::Resume(request.run_id.to_string()),
            expected_run_id: Some(expected_run_id),
            restricted: restriction(request.answer_only, request.assistant.as_ref()),
            private,
            minimum_version,
        })?;
        if let Some(message) = request.message
            && let Err(error) = operation.send(&message)
        {
            let _ = operation.close();
            return Err(error);
        }
        Ok(operation.into_object())
    }
}

/// Gives Claude Code the Run's standing context: `parts`, then the assistant mode's context file
/// when it has one, as one `--append-system-prompt-file`. A command line holds 32,767 characters
/// on Windows and a charge's logbook alone can pass that, so the text goes through a file in a
/// directory of its own (owner-only), which the returned guard removes when the Run ends.
/// `None` when there is no context.
fn add_context(
    argv: &mut Vec<String>,
    parts: &[String],
    assistant: Option<&AssistantMode>,
) -> Result<Option<tempfile::TempDir>, ProviderError> {
    let mut text = parts.join("\n\n");
    if let Some(path) = assistant.and_then(|mode| mode.context_file.as_ref()) {
        let file = std::fs::read(path).map_err(|error| {
            refuse(
                Status::GUATIAO_ERR_INTERNAL,
                format!("the assistant's context file: {error}"),
            )
        })?;
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&String::from_utf8_lossy(&file));
    }
    if text.is_empty() {
        return Ok(None);
    }
    let directory = tempfile::Builder::new()
        .prefix("ai6-claude-")
        .tempdir()
        .map_err(|error| {
            refuse(
                Status::GUATIAO_ERR_INTERNAL,
                format!("the Run's private directory: {error}"),
            )
        })?;
    #[cfg(unix)]
    std::fs::set_permissions(
        directory.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .map_err(|error| {
        refuse(
            Status::GUATIAO_ERR_INTERNAL,
            format!("the Run's private directory: {error}"),
        )
    })?;
    let path = directory.path().join("context.md");
    write_private(&path, text.as_bytes()).map_err(|error| {
        refuse(
            Status::GUATIAO_ERR_INTERNAL,
            format!("the Run's context file: {error}"),
        )
    })?;
    argv.extend([
        "--append-system-prompt-file".to_owned(),
        path.to_string_lossy().into_owned(),
    ]);
    Ok(Some(directory))
}

/// Writes `bytes` to a new file only its owner may read.
fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)
}

/// Adds the model and effort, each as one `--flag=VALUE` argument: a value that starts with `-`
/// is then never read as another option.
fn add_launch_options(argv: &mut Vec<String>, model: Option<&str>, effort: Option<&str>) {
    if let Some(model) = model {
        argv.push(format!("--model={model}"));
    }
    if let Some(effort) = effort {
        argv.push(format!("--effort={effort}"));
    }
}

/// The environment variable that names the plugin whose hook turns Claude Code's shell tools to the Theater: the
/// take-over. The Station writes the plugin and its hook command; Claude Code only loads it.
const THEATER_PLUGIN_ENV: &str = "AI6_THEATER_PLUGIN_DIR";

/// The oldest Claude Code whose hook refuses a call when it fails, which the Station names beside the plugin: an
/// older one lets a call go on when the hook cannot start, so a Run on it is refused.
const THEATER_PLUGIN_MIN_VERSION_ENV: &str = "AI6_THEATER_PLUGIN_MIN_VERSION";

/// Claude's shell tools: with the take-over they stay on in remote-hands mode, since the plugin's hook runs each
/// command in the Theater.
const SHELL_TOOLS: [&str; 2] = ["Bash", "PowerShell"];

/// Claude's own shell and file tools, turned off in remote-hands mode so that nothing the
/// harness does lands on the Station (the shell tools only when there is no take-over).
const OWN_TOOLS: [&str; 8] = [
    "Bash",
    "PowerShell",
    "Edit",
    "Write",
    "NotebookEdit",
    "Read",
    "Glob",
    "Grep",
];

/// The built-in tools a Mission's Run is offered at `field` and `00` (`--tools`), and at `desk`
/// less [`DESK_DENIED`]. `dontAsk` does not stop a tool that
/// needs no approval: without this list Claude Code 2.1.316 ran `Agent`, `CronCreate` and
/// `SendMessage` under it, and fetched `docs.python.org` with `WebFetch`, its rules empty. By
/// default it offers the four `Task` tools in place of `TodoWrite`
/// (code.claude.com/docs/en/tools-reference, "Task tool availability"), so both are named.
const FIELD_TOOLS: [&str; 13] = [
    "Read",
    "Glob",
    "Grep",
    "Edit",
    "Write",
    "NotebookEdit",
    "Bash",
    "PowerShell",
    "TodoWrite",
    "TaskCreate",
    "TaskGet",
    "TaskList",
    "TaskUpdate",
];

/// A Mission Run's allow rules at `field` and `00`, besides its own MCP servers, and at `desk`
/// less [`DESK_DENIED`]. `Edit(/**)` is rooted at the
/// working directory for a rule given as a flag, and covers `Write` and `NotebookEdit`
/// (code.claude.com/docs/en/permissions, "Read and Edit").
const FIELD_ALLOWED: [&str; 11] = [
    "Read",
    "Glob",
    "Grep",
    "Edit(/**)",
    "Bash",
    "PowerShell",
    "TodoWrite",
    "TaskCreate",
    "TaskGet",
    "TaskList",
    "TaskUpdate",
];

/// What a field Run is denied by name, besides not being offered it: a deny rule beats any
/// allow rule the user's or a pinned project's settings hold.
const FIELD_DENIED: [&str; 3] = ["WebFetch", "WebSearch", "Agent"];

/// What a `desk` Run is denied besides [`FIELD_DENIED`]: anything that runs a command, and
/// the Theater's own writing tools, which take any path on the Theater where `Edit(/**)` stays in the working
/// directory. A rule in `allowed_tools` lifts each, as a weakening.
const DESK_DENIED: [&str; 6] = [
    "Bash",
    "PowerShell",
    "mcp__ai6-theater__exec",
    "mcp__ai6-theater__fs_write",
    "mcp__ai6-theater__edit",
    "mcp__ai6-theater__apply_patch",
];

/// Every tool an answer-only Run is denied by name, besides `--tools=` turning the
/// built-in ones off: Claude's own tools, its web and sub-agent tools, and any MCP tool.
const ANSWER_ONLY_DENIED: &str = "Bash,PowerShell,Edit,Write,NotebookEdit,Read,Glob,Grep,\
                                  WebFetch,WebSearch,Task,Agent,TodoWrite,mcp__*";

/// Turns off Claude Code's server-side advisor tool, which the API runs outside any MCP
/// server and which neither `--restricted`, `--tools=` nor a deny rule removes
/// (code.claude.com/docs/en/advisor; read by Claude Code 2.1.310 from its environment).
const DISABLE_ADVISOR_ENV: &str = "CLAUDE_CODE_DISABLE_ADVISOR_TOOL";

/// Turns off Claude Code's auto memory, which would keep notes under the user's own
/// `~/.claude/projects/` beside the assistant's memory in her repository
/// (code.claude.com/docs/en/memory, read 2026-10-27).
const DISABLE_AUTO_MEMORY_ENV: &str = "CLAUDE_CODE_DISABLE_AUTO_MEMORY";

/// Stops Claude Code loading any `CLAUDE.md` memory file, the user's own among them: with
/// `--setting-sources user` alone the global one still reached the model
/// (Claude Code 2.1.326, probed against the loopback stand-in).
const DISABLE_CLAUDE_MDS_ENV: &str = "CLAUDE_CODE_DISABLE_CLAUDE_MDS";

/// Turns WebFetch off altogether (code.claude.com/docs/en/env-vars, Claude Code 2.1.285 or
/// later), beside leaving it out of `--tools`.
const DISABLE_WEB_FETCH_ENV: &str = "CLAUDE_CODE_DISABLE_WEB_FETCH";

/// Milliseconds Claude Code's MCP client waits for a tool call (default 60 s, which would end a
/// longer `theater_run`); the Station names the longest call in `AI6_THEATER_MCP_TIMEOUT_MS`.
const MCP_TOOL_TIMEOUT_ENV: &str = "MCP_TOOL_TIMEOUT";

/// Turns off every connection Claude Code makes besides the model's and its MCP servers':
/// telemetry (event logging to api.anthropic.com), feature-flag fetches, update checks and
/// feedback. Measured with Claude Code 2.1.335 on Linux in a namespace with only loopback: with
/// `ANTHROPIC_BASE_URL` on loopback it still dialled api.anthropic.com:443 at start, and with this
/// set it dialled nothing (`DISABLE_TELEMETRY` alone left one attempt under an OAuth login).
const DISABLE_NONESSENTIAL_TRAFFIC_ENV: &str = "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC";

/// The harness's environment: `environment`, with the advisor turned off for a restricted
/// (answer-only or assistant) Run, instruction files off for an answer-only one, auto memory off
/// and nonessential traffic off ([`DISABLE_NONESSENTIAL_TRAFFIC_ENV`], unless the environment
/// sets it) for an assistant, and WebFetch off for an assistant whose network reaches no host. A Run with
/// the Theater tools gets [`MCP_TOOL_TIMEOUT_ENV`] set to the longest call, unless the Agent's own
/// environment sets it.
fn harness_environment(
    environment: &BTreeMap<String, String>,
    restricted: bool,
    assistant: Option<&AssistantMode>,
) -> BTreeMap<String, String> {
    let mut environment = environment.clone();
    if has_endpoint(&environment, "AI6_THEATER_MCP")
        && let Some(timeout) = environment.get("AI6_THEATER_MCP_TIMEOUT_MS").cloned()
    {
        environment
            .entry(MCP_TOOL_TIMEOUT_ENV.to_owned())
            .or_insert(timeout);
    }
    if is_trial(&environment) {
        environment.insert(DISABLE_WEB_FETCH_ENV.to_owned(), "1".to_owned());
    }
    if restricted {
        environment.insert(DISABLE_ADVISOR_ENV.to_owned(), "1".to_owned());
    }
    if restricted && assistant.is_none() {
        environment.insert(DISABLE_CLAUDE_MDS_ENV.to_owned(), "1".to_owned());
    }
    if let Some(mode) = assistant {
        environment.insert(DISABLE_AUTO_MEMORY_ENV.to_owned(), "1".to_owned());
        // The Agent's own environment wins, so an operator can turn it back on.
        environment
            .entry(DISABLE_NONESSENTIAL_TRAFFIC_ENV.to_owned())
            .or_insert_with(|| "1".to_owned());
        if mode.network.reaches_nothing() {
            environment.insert(DISABLE_WEB_FETCH_ENV.to_owned(), "1".to_owned());
        }
    }
    environment
}

/// What a restricted (answer-only or assistant) Run may call: its MCP servers' tools, and
/// the built-in tools its mode offers ([`offered_tools`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Allowed {
    servers: Vec<String>,
    builtins: Vec<&'static str>,
}

/// What a restricted Run may call, `None` for a Run that is not restricted.
fn restriction(answer_only: bool, assistant: Option<&AssistantMode>) -> Option<Allowed> {
    match assistant {
        Some(mode) => Some(Allowed {
            servers: mode
                .mcp_servers
                .iter()
                .map(|server| server.name.clone())
                .collect(),
            builtins: offered_tools(mode),
        }),
        None => answer_only.then(Allowed::default),
    }
}

/// The built-in tools an assistant's mode offers: the file tools with directories to write,
/// `Bash` with interpreters, `WebFetch` when the network reaches a host, `WebSearch` only
/// when it is open (a search takes no host list), and `Skill` with skills.
fn offered_tools(mode: &AssistantMode) -> Vec<&'static str> {
    let mut tools = Vec::new();
    if !mode.files.is_empty() {
        tools.extend(ASSISTANT_FILE_TOOLS.split(','));
    }
    if !mode.interpreters.is_empty() {
        tools.push("Bash");
    }
    if !mode.network.reaches_nothing() {
        tools.push("WebFetch");
    }
    if mode.network.open() {
        tools.push("WebSearch");
    }
    if !mode.skills.is_empty() {
        tools.push(SKILL_TOOL);
    }
    tools
}

/// The built-in tool that loads a skill, offered to an assistant with skills.
const SKILL_TOOL: &str = "Skill";

/// What AI6 decided about the Run's settings.
#[derive(Clone, Copy)]
struct Mode {
    project_settings: bool,
    project_mcp: bool,
    answer_only: bool,
    /// Whether the clearance allows a command tool ([`clearance_runs_commands`]).
    commands: bool,
    /// Whether the Run is held to reading until its plan passes ([`clearance_reads_only`]).
    reads_only: bool,
}

/// Every built-in tool an assistant Run is denied by name, besides `--tools=` turning the
/// built-in ones off. Unlike [`ANSWER_ONLY_DENIED`] it leaves MCP tools alone: the assistant's
/// servers are how it works.
const ASSISTANT_DENIED: &str = "Bash,PowerShell,Edit,Write,NotebookEdit,Read,Glob,Grep,\
                                WebFetch,WebSearch,Task,Agent,TodoWrite,Skill";

/// The built-in tools of an assistant whose mode names directories to write.
const ASSISTANT_FILE_TOOLS: &str = "Read,Write,Edit,Glob,Grep";

/// The rules that deny writing any path with a name starting with `.` (`.git`,
/// `.gitattributes`, `.claude`), whatever the allow rules say. Measured with Claude Code
/// 2.1.310 on Windows against a loopback stand-in for the API: Write and Edit to `.git/config`,
/// `.GIT/config`, `.git./config`, `PERSONAL\.git\config`, `.gitattributes`, `notes/.hidden`
/// and `scratch/.x` were refused, and so were writes through 8.3 short names (`GIT~1\config`,
/// `GITATT~1`), even after a read.
const DOT_PATHS_DENIED: [&str; 2] = ["Edit(**/.*)", "Edit(**/.*/**)"];

/// Model credentials Claude Code reads (code.claude.com/docs/en/env-vars), removed from every
/// script's environment even when the harness's own environment does not name them.
const MODEL_CREDENTIALS: [&str; 3] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
];

/// Adds the settings flags: assistant ([`add_assistant`]), answer-only ([`add_answer_only`]),
/// or the project settings AI6 allowed, the Station's MCP servers and the green ink gate.
fn add_settings(
    argv: &mut Vec<String>,
    environment: &BTreeMap<String, String>,
    working_directory: &str,
    mode: Mode,
    settings: &ClaudeSettings,
    assistant: Option<&AssistantMode>,
    overlays: &RunOverlays,
) -> Result<(), ProviderError> {
    if let Some(assistant) = assistant {
        add_assistant(argv, environment, working_directory, assistant)?;
    } else if mode.answer_only {
        add_answer_only(argv);
    } else if mode.reads_only {
        add_project_settings(argv, false, false);
        add_read_only_tools(argv, environment);
        add_mcp(argv, environment);
        add_overlay_skills(argv, overlays);
        add_mission_settings(argv, environment, overlays);
    } else {
        add_project_settings(argv, mode.project_settings, mode.project_mcp);
        add_field_tools(argv, environment, settings, mode.commands);
        add_mcp(argv, environment);
        add_overlay_skills(argv, overlays);
        add_mission_settings(argv, environment, overlays);
    }
    Ok(())
}

/// Whether the launch has a native overlay skill to load: a plugin directory and a skill for it.
fn loads_overlay_skills(overlays: &RunOverlays) -> bool {
    overlays.plugin_dir.is_some() && overlays.skills.iter().any(|skill| skill.native)
}

/// Loads a Mission's overlay skills: `Skill` joins `--tools`, closed by the next flag, each skill is
/// allowed as `Skill(ai6:<name>)`, and the Station's plugin directory is `--plugin-dir`. Claude Code
/// 2.1.318 listed and launched the plugin's skills with this under `dontAsk`, at `field` and `desk`,
/// and with no `Skill` in `--tools` it answered `No such tool available`.
fn add_overlay_skills(argv: &mut Vec<String>, overlays: &RunOverlays) {
    let Some(dir) = overlays
        .plugin_dir
        .as_ref()
        .filter(|_| loads_overlay_skills(overlays))
    else {
        return;
    };
    let mut add_to = |flag: &str, added: &str| {
        if let Some(at) = argv.iter().position(|arg| arg == flag)
            && let Some(list) = argv.get_mut(at + 1)
        {
            if !list.is_empty() {
                list.push(',');
            }
            list.push_str(added);
        }
    };
    add_to("--tools", SKILL_TOOL);
    let rules: Vec<String> = overlays
        .skills
        .iter()
        .filter(|skill| skill.native)
        .map(|skill| format!("{SKILL_TOOL}({SKILLS_PLUGIN}:{})", skill.name))
        .collect();
    add_to("--allowedTools", &rules.join(","));
    argv.extend(["--plugin-dir".to_owned(), dir.clone()]);
}

/// The one `--settings` a Mission's Run gets: the green ink gate when it has a Station to ask,
/// and, with overlay skills, no skill's injected command: a skill Claude Code ships or the user's
/// directory holds is not one the Station checked, and its command would run before the gate saw it.
fn add_mission_settings(
    argv: &mut Vec<String>,
    environment: &BTreeMap<String, String>,
    overlays: &RunOverlays,
) {
    let mut settings = gate_of(environment).unwrap_or_else(|| json!({}));
    add_overlay_hooks(&mut settings, environment, overlays);
    if loads_overlay_skills(overlays) {
        settings["disableSkillShellExecution"] = json!(true);
    }
    if settings.as_object().is_some_and(|map| !map.is_empty()) {
        argv.extend(["--settings".to_owned(), settings.to_string()]);
    }
}

/// Adds the hooks of the Run's overlays that are on to `settings`: one entry per Claude Code event,
/// running `ai6 overlay-hook` with that event's hooks, which runs them as the specification says and
/// answers in what Claude Code reads. They sit beside the green ink gate, whose deny stands over any
/// of their answers; an overlay's allow is never passed on.
fn add_overlay_hooks(
    settings: &mut Value,
    environment: &BTreeMap<String, String>,
    overlays: &RunOverlays,
) {
    use ai6::directorates::section_00::overlay_hook::claude_event_named;
    if overlays.hooks.is_empty() {
        return;
    }
    let Some(program) = hook_program(environment) else {
        return;
    };
    let mut events: Vec<(&str, Vec<&ai6::RunHook>)> = Vec::new();
    for hook in &overlays.hooks {
        let Some(name) = claude_event_named(&hook.event) else {
            continue;
        };
        match events.iter_mut().find(|(held, _)| *held == name) {
            Some((_, group)) => group.push(hook),
            None => events.push((name, vec![hook])),
        }
    }
    settings["disableAllHooks"] = json!(false);
    for (name, group) in events {
        let limit: u64 = group.iter().map(|hook| hook.timeout).sum::<u64>() + 5;
        let tool = matches!(name, "PreToolUse" | "PostToolUse");
        let mut command = json!({
            "type": "command",
            "command": program,
            "args": ["overlay-hook", "--harness", "claude-code", "--hooks", json!(group).to_string()],
            "timeout": limit,
        });
        if group.iter().any(|hook| hook.refuse) {
            command["onFailure"] = json!("block");
        }
        let mut entry = json!({ "hooks": [command] });
        if tool {
            entry["matcher"] = json!("*");
        }
        let list = &mut settings["hooks"][name];
        if !list.is_array() {
            *list = json!([]);
        }
        if let Some(list) = list.as_array_mut() {
            list.push(entry);
        }
    }
}

/// An assistant Run, built from its mode's parts: answer-only's restrictions
/// (`--restricted`, only the user's settings) with exactly the mode's MCP servers connected
/// (`--strict-mcp-config`) and their tools allowed without a prompt (`--allowedTools
/// mcp__<name>`), and only the built-in tools [`offered_tools`] names (`--tools`; none is
/// `--tools=`), each other one denied by name.
///
/// With any built-in tool the Run runs under `--permission-mode dontAsk`, which denies
/// every call no rule allows (code.claude.com/docs/en/permissions):
///
/// - `files`: the file tools, which `--restricted` confines to the working directory; reading
///   is allowed anywhere there, writing only under each directory (`Edit(/<dir>/**)`, relative
///   to the working directory; Edit rules cover Write), never to a path with a name starting
///   with `.`.
/// - `interpreters`: `Bash`, allowed only as `Bash(<interpreter> *)`, inside the sandbox
///   [`script_settings`] describes.
/// - network `limited` with hosts: `WebFetch`, allowed as `WebFetch(domain:<host>)` for each
///   host (which also lets the sandbox's scripts reach it); `open`: `WebFetch(domain:*)` and
///   `WebSearch`. WebFetch runs outside the sandbox, so its rules are its only limit.
/// - `skills`: `Skill`, each skill allowed as `Skill(ai6:<name>)`, and the mode's `skills_dir`
///   as `--plugin-dir`: under `--restricted`, Claude Code 2.1.311 loads no skill from the
///   working directory, the user's directory or an installed plugin, and does load a
///   `--plugin-dir` plugin's. Only the skills installed there can load, since an allow rule
///   does not keep another skill out. Without `skill_commands`, `disableSkillShellExecution`
///   keeps a skill's injected commands from running.
///
/// Every setting the parts call for goes in one `--settings` value. A `context_file` is joined
/// to the standing context by [`add_context`].
fn add_assistant(
    argv: &mut Vec<String>,
    environment: &BTreeMap<String, String>,
    working_directory: &str,
    mode: &AssistantMode,
) -> Result<(), ProviderError> {
    mode.validate()
        .map_err(|reason| refuse(Status::GUATIAO_ERR_BAD_VALUE, reason))?;
    let mut servers = serde_json::Map::new();
    let mut allowed = Vec::new();
    for server in &mode.mcp_servers {
        if !has_endpoint(environment, &server.env_prefix) {
            return Err(refuse(
                Status::GUATIAO_ERR_BAD_VALUE,
                format!(
                    "the environment carries no URL and token for MCP server {:?}",
                    server.name
                ),
            ));
        }
        servers.insert(server.name.clone(), http_server(&server.env_prefix));
        allowed.push(format!("mcp__{}", server.name));
    }
    let offered = offered_tools(mode);
    if let Some(found) = managed_settings_at(std::env::consts::OS, std::path::Path::exists) {
        eprintln!(
            "ai6: warning: Claude Code managed settings at {} apply to Moneypenny's harness too: they \
             merge with AI6's sandbox and permissions, and `allowManagedHooksOnly` there would \
             drop the WebFetch gate",
            found.display()
        );
    }
    // Under `dontAsk` Claude Code 2.1.310 still fetches its own documentation domains
    // (docs.python.org, developer.mozilla.org) when no rule names them, and WebFetch runs
    // outside the sandbox, so a hook gates every WebFetch: a `limited` mode to its listed
    // hosts, both off the deny list, by name and by the addresses a name resolves to.
    let web_gate = if offered.contains(&"WebFetch") {
        Some(hook_program(environment).ok_or_else(|| {
            refuse(
                Status::GUATIAO_ERR_UNSUPPORTED,
                "no program to run as the assistant's WebFetch gate",
            )
        })?)
    } else {
        None
    };
    let mut denied: Vec<String> = ASSISTANT_DENIED
        .split(',')
        .filter(|tool| !offered.contains(tool))
        .map(str::to_owned)
        .collect();
    argv.push("--restricted".to_owned());
    if offered.is_empty() {
        argv.push("--tools=".to_owned());
    } else {
        argv.extend([
            "--tools".to_owned(),
            offered.join(","),
            "--permission-mode".to_owned(),
            "dontAsk".to_owned(),
        ]);
    }
    if !mode.files.is_empty() {
        denied.extend(DOT_PATHS_DENIED.map(str::to_owned));
        allowed.extend(["Read".to_owned(), "Glob".to_owned(), "Grep".to_owned()]);
        allowed.extend(mode.files.iter().map(|path| format!("Edit(/{path}/**)")));
    }
    allowed.extend(
        mode.interpreters
            .iter()
            .map(|interpreter| format!("Bash({interpreter} *)")),
    );
    if mode.network.open() {
        allowed.extend(["WebFetch(domain:*)".to_owned(), "WebSearch".to_owned()]);
    } else if !mode.network.reaches_nothing() {
        allowed.extend(
            mode.network
                .allowed_hosts
                .iter()
                .map(|host| format!("WebFetch(domain:{host})")),
        );
    }
    allowed.extend(
        mode.skills
            .iter()
            .map(|name| format!("{SKILL_TOOL}({SKILLS_PLUGIN}:{name})")),
    );
    argv.extend([
        "--disallowedTools".to_owned(),
        denied.join(","),
        "--allowedTools".to_owned(),
        allowed.join(","),
        "--setting-sources".to_owned(),
        "user".to_owned(),
        "--strict-mcp-config".to_owned(),
        "--mcp-config".to_owned(),
        json!({ "mcpServers": servers }).to_string(),
    ]);
    let skills_dir = mode.skills_dir.as_ref().filter(|_| !mode.skills.is_empty());
    if let Some(dir) = skills_dir {
        argv.extend(["--plugin-dir".to_owned(), dir.clone()]);
    }
    let mut settings = serde_json::Map::new();
    if !mode.interpreters.is_empty() {
        settings.extend(script_settings(mode, working_directory, environment)?);
    }
    if skills_dir.is_some() && !mode.skill_commands {
        settings.insert("disableSkillShellExecution".to_owned(), Value::Bool(true));
    }
    if let Some(program) = web_gate {
        // A limited network allows exactly its hosts; an open one allows any but the denied.
        let allow = if mode.network.open() {
            Vec::new()
        } else {
            mode.network.allowed_hosts.clone()
        };
        settings.extend(web_gate_settings(&program, &allow, &mode.network.denied));
    }
    if !settings.is_empty() {
        argv.extend(["--settings".to_owned(), Value::Object(settings).to_string()]);
    }
    Ok(())
}

/// The paths a sandboxed script may read on `os`, besides the working directory and the
/// install directories of its interpreters: the system's programs and libraries, only the
/// files under `/etc` that an interpreter, its resolver and TLS need, and the device files a
/// program opens. Anything else stays unreadable under `denyRead: ["/"]`: the Station's
/// configuration and secrets under `/etc`, `/opt`, `/var`, the home directory, `/proc` of other
/// processes. Measured for `python3` (stdlib, `ssl`, `sqlite3`, `os.urandom`, HTTPS through the
/// sandbox's proxy) on Linux with Claude Code 2.1.310; the macOS list is inferred. Other
/// platforms have no sandbox and never reach here.
fn script_read_roots(os: &str) -> &'static [&'static str] {
    match os {
        "macos" => &[
            "/usr",
            "/bin",
            "/sbin",
            "/System",
            "/Library/Developer/CommandLineTools",
            "/private/var/db/xcode_select_link",
            "/private/var/select",
            "/private/etc/ssl",
            "/private/etc/hosts",
            "/private/etc/resolv.conf",
            "/private/etc/localtime",
            "/private/etc/passwd",
            "/private/etc/group",
            "/private/etc/services",
            "/private/etc/protocols",
            "/dev/null",
            "/dev/zero",
            "/dev/random",
            "/dev/urandom",
            "/dev/tty",
        ],
        // Linux and WSL2. The two `/tmp` entries are the sandbox's own network relay sockets (a
        // script reaches its proxy only through them; measured with Claude Code 2.1.310), where
        // they are when the Run has no `CLAUDE_CODE_TMPDIR` of its own: re-opened by name,
        // so the rest of `/tmp`, AI6's own IPC sockets among it, stays unreadable.
        "linux" => &[
            "/usr",
            "/bin",
            "/sbin",
            "/lib",
            "/lib64",
            "/etc/ld.so.cache",
            "/etc/ld.so.conf",
            "/etc/ld.so.conf.d",
            "/etc/ssl",
            "/etc/pki",
            "/etc/crypto-policies",
            "/etc/ca-certificates",
            "/etc/localtime",
            "/etc/hosts",
            "/etc/resolv.conf",
            "/etc/nsswitch.conf",
            "/etc/host.conf",
            "/etc/gai.conf",
            "/etc/services",
            "/etc/protocols",
            "/etc/passwd",
            "/etc/group",
            "/etc/alternatives",
            "/dev/null",
            "/dev/zero",
            "/dev/random",
            "/dev/urandom",
            "/dev/tty",
            "/tmp/claude-http-*.sock",
            "/tmp/srt-mux-*.sock",
        ],
        _ => &[],
    }
}

/// The Claude Code settings that confine an assistant's scripts (code.claude.com/docs/en/
/// sandboxing and /settings-reference): the sandbox on, Claude Code exiting at start when it
/// cannot run it (`failIfUnavailable`), every command still checked against the allow rules
/// (`autoAllowBashIfSandboxed: false`) and none retried outside it
/// (`allowUnsandboxedCommands: false`). Reads are denied everywhere (`denyRead: ["/"]`) but the
/// working directory, the system paths an interpreter needs ([`script_read_roots`]) and the
/// interpreters' own install directories, with the Station's own paths denied again
/// ([`programs::station_paths`]). Scripts write only the mode's directories, never `read_only`, `.claude`
/// or a `.git` under the working directory (which an unsandboxed git could act on); reach only
/// the mode's hosts (every host under `open`) less the deny list's names and addresses
/// (`deniedDomains`); see no environment variable but [`SCRIPT_ENVIRONMENT`]
/// (`credentials.envVars`); and read no directory a credential variable names
/// (`credentials.files`). The file tools are kept to the working directory too
/// (`blockReadsOutsideWorkingDirectories`). With `unsandboxed` the sandbox is off and none of
/// these applies to scripts.
///
/// Refused: a deny list with a network or a category wider than one address while scripts
/// reach a host, since the sandbox's proxy matches `deniedDomains` by name and by single
/// address, not by network; and a variable of the environment `credentials.envVars` cannot
/// name, which would reach scripts.
fn script_settings(
    mode: &AssistantMode,
    working_directory: &str,
    environment: &BTreeMap<String, String>,
) -> Result<serde_json::Map<String, Value>, ProviderError> {
    let permissions = json!({ "blockReadsOutsideWorkingDirectories": true });
    if mode.unsandboxed {
        return Ok(object(
            json!({ "sandbox": { "enabled": false }, "permissions": permissions }),
        ));
    }
    let denied = DenyList::parse(&mode.network.denied)
        .map_err(|reason| refuse(Status::GUATIAO_ERR_BAD_VALUE, reason))?;
    let ranges = denied.ranges();
    if !mode.network.reaches_nothing() && !ranges.is_empty() {
        let named: Vec<String> = ranges.iter().map(|entry| format!("{entry:?}")).collect();
        return Err(refuse(
            Status::GUATIAO_ERR_UNSUPPORTED,
            format!(
                "Claude Code's sandbox proxy refuses hosts by name and by single address, not by \
                 network, so scripts cannot be kept from {}; deny single addresses and host \
                 names, or run no interpreter",
                named.join(", ")
            ),
        ));
    }
    if let Some(name) = environment.keys().find(|name| !variable_name(name)) {
        return Err(refuse(
            Status::GUATIAO_ERR_BAD_VALUE,
            format!(
                "the harness's environment has {name:?}, which Claude Code's sandbox cannot hide \
                 from scripts (credentials.envVars takes letters, digits and '_')"
            ),
        ));
    }
    let root = std::path::Path::new(working_directory);
    let under = |path: &str| root.join(path).to_string_lossy().into_owned();
    let mut deny_write: Vec<String> = mode.read_only.iter().map(|path| under(path)).collect();
    deny_write.push(under(".claude"));
    // A script could plant a `.git/config` with `core.fsmonitor` or a hook that the Station's
    // own unsandboxed git would run; her repositories' git directories live outside the
    // working directory, so nothing here needs a writable `.git`.
    deny_write.push(under(".git"));
    deny_write.extend(mode.files.iter().map(|dir| under(&format!("{dir}/.git"))));
    let interpreters: Vec<&str> = mode.interpreters.iter().map(String::as_str).collect();
    let program_dirs = programs::program_dirs(&interpreters, root, environment);
    let mut allow_read: Vec<String> = vec![working_directory.to_owned()];
    allow_read.extend(
        script_read_roots(std::env::consts::OS)
            .iter()
            .map(|dir| (*dir).to_owned()),
    );
    allow_read.extend(
        program_dirs
            .iter()
            .map(|dir| dir.to_string_lossy().into_owned()),
    );
    // With a temporary directory of the Run's own, Claude Code 2.1.310 puts the sandbox's
    // network relay sockets there instead of `/tmp`: they are re-opened by name, since
    // re-opening the whole directory read-only covers the writable `$TMPDIR` under it and
    // `bwrap` then fails to start.
    if let Some(temp) = environment
        .get("CLAUDE_CODE_TMPDIR")
        .filter(|temp| std::path::Path::new(temp.as_str()).is_absolute())
    {
        let temp = std::path::Path::new(temp.as_str());
        for socket in ["claude-http-*.sock", "srt-mux-*.sock"] {
            allow_read.push(temp.join(socket).to_string_lossy().into_owned());
        }
    }
    let mut deny_read = vec!["/".to_owned()];
    deny_read.extend(
        programs::station_paths(root, &program_dirs, &mode.station_paths)
            .iter()
            .map(|path| path.to_string_lossy().into_owned()),
    );
    // Claude Code 2.1.310 does not open the sandbox to `WebFetch(domain:*)` given in
    // `--allowedTools`, so an open network names every host here itself.
    let hosts: Vec<&str> = match mode.network.policy.as_str() {
        "open" => vec!["*"],
        "limited" => mode
            .network
            .allowed_hosts
            .iter()
            .map(String::as_str)
            .collect(),
        _ => Vec::new(),
    };
    let mut hidden: std::collections::BTreeSet<&str> = MODEL_CREDENTIALS.into_iter().collect();
    hidden.extend(environment.keys().map(String::as_str).filter(|name| {
        !SCRIPT_ENVIRONMENT
            .iter()
            .any(|kept| kept.eq_ignore_ascii_case(name))
    }));
    let files: Vec<Value> = environment
        .iter()
        .filter(|(name, _)| credential_dir_var(name))
        .map(|(_, path)| json!({ "path": path, "mode": "deny" }))
        .collect();
    Ok(object(json!({
        "sandbox": {
            "enabled": true,
            "failIfUnavailable": true,
            "autoAllowBashIfSandboxed": false,
            "allowUnsandboxedCommands": false,
            "filesystem": {
                "allowWrite": mode.files.iter().map(|path| under(path)).collect::<Vec<_>>(),
                "denyWrite": deny_write,
                "denyRead": deny_read,
                "allowRead": allow_read,
            },
            "network": {
                "allowedDomains": hosts,
                "deniedDomains": denied.names_and_addresses(),
                "strictAllowlist": true,
            },
            "credentials": {
                "envVars": hidden
                    .into_iter()
                    .map(|name| json!({ "name": name, "mode": "deny" }))
                    .collect::<Vec<_>>(),
                "files": files,
            },
        },
        "permissions": permissions,
    })))
}

/// The members of a JSON object built with `json!`.
fn object(value: Value) -> serde_json::Map<String, Value> {
    match value {
        Value::Object(members) => members,
        _ => serde_json::Map::new(),
    }
}

/// The Claude Code settings that keep an assistant's WebFetch to `allow` and off `deny`: a
/// `PreToolUse` hook on `WebFetch` running `PROGRAM assistant web-gate [--hosts …] [--deny …]`,
/// which denies a fetch the deployment does not allow
/// (`ai6::directorates::section_00::gate::web_fetch_gate`), with hooks on whatever the user's
/// settings say and a hook that fails to run blocking the fetch (`onFailure`, Claude Code
/// 2.1.295 or later), as the green ink gate's. An empty `allow` (an open network) allows every
/// host but the denied ones.
fn web_gate_settings(
    program: &str,
    allow: &[String],
    deny: &[String],
) -> serde_json::Map<String, Value> {
    let mut args: Vec<String> = WEB_GATE_ARGS.map(str::to_owned).to_vec();
    if !allow.is_empty() {
        args.extend(["--hosts".to_owned(), allow.join(",")]);
    }
    if !deny.is_empty() {
        args.extend(["--deny".to_owned(), deny.join(",")]);
    }
    object(json!({
        "disableAllHooks": false,
        "hooks": {
            "PreToolUse": [{
                "matcher": "WebFetch",
                "hooks": [{
                    "type": "command",
                    "command": program,
                    "args": args,
                    "timeout": 60,
                    "onFailure": "block"
                }]
            }]
        }
    }))
}

/// The program a harness hook runs as AI6's gate: `AI6_GREEN_INK_GATE` from the Run
/// environment (which only the Agent's roster can set) when not blank, else the executable
/// hosting this handler (`ai6` on a Station or field runner).
fn hook_program(environment: &BTreeMap<String, String>) -> Option<String> {
    environment
        .get(GATE_PROGRAM_ENV)
        .filter(|program| !program.trim().is_empty())
        .cloned()
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .map(|path| path.to_string_lossy().into_owned())
        })
}

/// The file-based Claude Code managed settings on `os` that `exists` finds, the first of
/// `managed-settings.json` and `managed-settings.d` in its system directory
/// (code.claude.com/docs/en/managed-settings). Settings delivered by MDM or the claude.ai
/// console are not files here and are not found.
fn managed_settings_at(
    os: &str,
    exists: impl Fn(&std::path::Path) -> bool,
) -> Option<std::path::PathBuf> {
    let dir = match os {
        "macos" => "/Library/Application Support/ClaudeCode",
        "linux" => "/etc/claude-code",
        "windows" => r"C:\Program Files\ClaudeCode",
        _ => return None,
    };
    ["managed-settings.json", "managed-settings.d"]
        .into_iter()
        .map(|name| std::path::Path::new(dir).join(name))
        .find(|path| exists(path))
}

/// Why Claude Code's sandbox cannot run on `os` with programs found on `path`, or `None` when
/// it can.
fn script_sandbox_missing(os: &str, path: Option<std::ffi::OsString>) -> Option<String> {
    match os {
        "macos" => None,
        "linux" => {
            let missing: Vec<&str> = ["bwrap", "socat"]
                .into_iter()
                .filter(|program| {
                    !path.as_ref().is_some_and(|path| {
                        std::env::split_paths(path).any(|dir| dir.join(program).is_file())
                    })
                })
                .collect();
            (!missing.is_empty()).then(|| {
                format!(
                    "Claude Code's sandbox needs bubblewrap (bwrap) and socat on the harness's \
                     PATH, and {} is not there",
                    missing.join(" and ")
                )
            })
        }
        "windows" => Some(
            "Claude Code runs commands unsandboxed on native Windows; its sandbox runs on \
             macOS, Linux and WSL2"
                .to_owned(),
        ),
        other => Some(format!("Claude Code has no sandbox on {other}")),
    }
}

/// Whether `name` is a variable `credentials.envVars` accepts: a letter or `_`, then
/// letters, digits and `_`.
fn variable_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A Run that only reads its prompt and answers: `--restricted` (Claude Code 2.1.248 or
/// later: no shell or code tools, no WebFetch, only managed settings and AI6's), no built-in
/// tool at all (`--tools=`), the tools above denied by name, no MCP server (an empty strict
/// MCP config) and only the user's settings file besides. An older Claude Code that does not
/// know a flag refuses to start, which ends the Run without an answer.
fn add_answer_only(argv: &mut Vec<String>) {
    argv.extend([
        "--restricted".to_owned(),
        "--tools=".to_owned(),
        "--disallowedTools".to_owned(),
        ANSWER_ONLY_DENIED.to_owned(),
        "--setting-sources".to_owned(),
        "user".to_owned(),
        "--strict-mcp-config".to_owned(),
        "--mcp-config".to_owned(),
        json!({ "mcpServers": {} }).to_string(),
    ]);
}

/// Whether `environment` carries an MCP endpoint's URL and token under `prefix`.
fn has_endpoint(environment: &BTreeMap<String, String>, prefix: &str) -> bool {
    environment.contains_key(&format!("{prefix}_URL"))
        && environment.contains_key(&format!("{prefix}_TOKEN"))
}

/// One HTTP MCP server entry whose URL and bearer token come from the environment, so the
/// token never appears in the command line.
fn http_server(prefix: &str) -> Value {
    json!({
        "type": "http",
        "url": format!("${{{prefix}_URL}}"),
        "headers": { "Authorization": format!("Bearer ${{{prefix}_TOKEN}}") }
    })
}

/// Set by the Station on a trial Run: the turn cap the Run is held to.
const TRIAL_MAX_TURNS_ENV: &str = "AI6_TRIAL_MAX_TURNS";

/// The tools a trial never has, by name.
const TRIAL_DENIED: [&str; 2] = ["WebFetch", "WebSearch"];

/// Whether `environment` is a trial Run's.
fn is_trial(environment: &BTreeMap<String, String>) -> bool {
    environment.contains_key(TRIAL_MAX_TURNS_ENV)
}

/// The tool a permission rule is for: `WebFetch` for `WebFetch(domain:example.com)`.
fn rule_tool(rule: &str) -> &str {
    rule.split('(').next().unwrap_or(rule).trim()
}

/// A field Run's tools, each list closed by the next flag since all are variadic: under
/// `--permission-mode dontAsk` a call no rule allows is denied, with no prompt nobody is there to
/// answer (code.claude.com/docs/en/permissions). In remote-hands mode, when the Station serves a
/// Theater's tools, Claude's own shell and file tools are neither offered nor allowed and stay
/// denied whatever the settings say, so that nothing the harness does lands on the Station. With
/// `commands` false, the clearance's, the tools of [`DESK_DENIED`] are neither offered nor allowed
/// and are denied by name, unless a rule of the settings names one.
fn add_field_tools(
    argv: &mut Vec<String>,
    environment: &BTreeMap<String, String>,
    settings: &ClaudeSettings,
    commands: bool,
) {
    // A trial keeps no web tool whatever the Agent's settings allow: its network is the sandbox's.
    let trial_settings;
    let settings = if is_trial(environment) {
        trial_settings = ClaudeSettings {
            allowed_tools: Vec::new(),
            denied_tools: settings
                .denied_tools
                .iter()
                .cloned()
                .chain(TRIAL_DENIED.iter().map(|tool| (*tool).to_owned()))
                .collect(),
        };
        &trial_settings
    } else {
        settings
    };
    let remote_hands = has_endpoint(environment, "AI6_THEATER_MCP");
    let taken_over = remote_hands && environment.contains_key(THEATER_PLUGIN_ENV);
    let own = |tool: &str| {
        remote_hands && OWN_TOOLS.contains(&tool) && !(taken_over && SHELL_TOOLS.contains(&tool))
    };
    let kept_out = |tool: &str| !commands && DESK_DENIED.contains(&tool);
    let mut offered: Vec<&str> = FIELD_TOOLS
        .iter()
        .copied()
        .filter(|tool| !own(tool) && !kept_out(tool))
        .collect();
    for tool in settings.allowed_tools.iter().map(|rule| rule_tool(rule)) {
        if !tool.starts_with("mcp__") && !own(tool) && !offered.contains(&tool) {
            offered.push(tool);
        }
    }
    let desk_denied = DESK_DENIED.iter().copied().filter(|tool| {
        kept_out(tool) && !own(tool) && (remote_hands || !tool.starts_with("mcp__"))
    });
    let mut denied: Vec<&str> = FIELD_DENIED
        .iter()
        .copied()
        .chain(desk_denied)
        .filter(|tool| {
            !settings
                .allowed_tools
                .iter()
                .any(|rule| rule_tool(rule) == *tool)
        })
        .collect();
    if remote_hands {
        denied.extend(OWN_TOOLS.iter().filter(|tool| own(tool)));
    }
    denied.extend(settings.denied_tools.iter().map(String::as_str));
    let mut allowed = Vec::new();
    for (prefix, rule) in [
        ("AI6_CABLE_MCP", "mcp__ai6-cables"),
        ("AI6_THEATER_MCP", "mcp__ai6-theater"),
    ] {
        if has_endpoint(environment, prefix) {
            allowed.push(rule);
        }
    }
    allowed.extend(
        FIELD_ALLOWED
            .iter()
            .copied()
            .filter(|rule| !own(rule_tool(rule)) && !kept_out(rule_tool(rule))),
    );
    allowed.extend(settings.allowed_tools.iter().map(String::as_str));
    argv.extend([
        "--tools".to_owned(),
        offered.join(","),
        "--permission-mode".to_owned(),
        "dontAsk".to_owned(),
        "--disallowedTools".to_owned(),
        denied.join(","),
        "--allowedTools".to_owned(),
        allowed.join(","),
    ]);
}

/// The tools of a Run held to reading until its plan passes: reading and searching, and AI6's
/// Cable server, whose only tool it then has is `submit_plan`. Reading is allowed as `Read(/**)`,
/// which Claude Code roots at the working directory when given as a flag and applies to `Glob` and
/// `Grep` too, so nothing outside the checkout is read (Claude Code 2.1.326, probed against the
/// loopback stand-in). What could change anything is denied by name, and no setting adds to the
/// list: `allowed_tools` is a field Run's. A resume at the
/// Mission's clearance builds the field list again, since each launch passes its own flags
/// (`--resume` keeps the conversation, not the tools).
fn add_read_only_tools(argv: &mut Vec<String>, environment: &BTreeMap<String, String>) {
    let mut allowed = vec![READ_WITHIN_CHECKOUT];
    if has_endpoint(environment, "AI6_CABLE_MCP") {
        allowed.insert(0, "mcp__ai6-cables");
    }
    let denied = FIELD_DENIED
        .iter()
        .chain(READ_ONLY_DENIED.iter())
        .copied()
        .collect::<Vec<_>>();
    argv.extend([
        "--tools".to_owned(),
        "Read,Glob,Grep".to_owned(),
        "--permission-mode".to_owned(),
        "dontAsk".to_owned(),
        "--disallowedTools".to_owned(),
        denied.join(","),
        "--allowedTools".to_owned(),
        allowed.join(","),
    ]);
}

/// The allow rule for reading under the working directory only.
const READ_WITHIN_CHECKOUT: &str = "Read(/**)";

/// What a Run held to reading is denied besides [`FIELD_DENIED`]: everything that writes or runs.
const READ_ONLY_DENIED: [&str; 14] = [
    "Edit",
    "Write",
    "NotebookEdit",
    "Bash",
    "PowerShell",
    "TodoWrite",
    "TaskCreate",
    "TaskGet",
    "TaskList",
    "TaskUpdate",
    "mcp__ai6-theater__exec",
    "mcp__ai6-theater__fs_write",
    "mcp__ai6-theater__edit",
    "mcp__ai6-theater__apply_patch",
];

/// Adds the Station's MCP servers: Cable tools, and, when the Station serves a Theater's tools
/// (remote-hands mode), those. [`add_field_tools`] allows them by server.
fn add_mcp(argv: &mut Vec<String>, environment: &BTreeMap<String, String>) {
    let mut servers = serde_json::Map::new();
    if has_endpoint(environment, "AI6_CABLE_MCP") {
        servers.insert("ai6-cables".to_owned(), http_server("AI6_CABLE_MCP"));
    }
    if has_endpoint(environment, "AI6_THEATER_MCP") {
        servers.insert("ai6-theater".to_owned(), http_server("AI6_THEATER_MCP"));
    }
    if !servers.is_empty() {
        let config = json!({ "mcpServers": servers });
        argv.extend(["--mcp-config".to_owned(), config.to_string()]);
    }
    if has_endpoint(environment, "AI6_THEATER_MCP")
        && let Some(plugin) = environment.get(THEATER_PLUGIN_ENV)
    {
        argv.push(format!("--plugin-dir={plugin}"));
    }
}

/// The Claude Code settings that hold a shell command taking a governed step until green ink
/// covers it: a `PreToolUse` hook on the shell tools running `PROGRAM green-ink gate
/// --cable-url URL`. The URL is in the hook's own arguments so a project's settings (`env`)
/// cannot point the gate at another endpoint; the token stays in the environment, out of every
/// command line, and a redirected token only makes the gate hold. A hook that fails to run
/// blocks the command (`onFailure`, Claude Code 2.1.295 or later), and hooks stay on whatever
/// the project's settings say.
fn gate_settings(program: &str, cable_url: &str) -> Value {
    json!({
        "disableAllHooks": false,
        "hooks": {
            "PreToolUse": [{
                "matcher": "Bash|PowerShell",
                "hooks": [{
                    "type": "command",
                    "command": program,
                    "args": ["green-ink", "gate", "--cable-url", cable_url],
                    "timeout": 60,
                    "onFailure": "block"
                }]
            }]
        }
    })
}

/// The green ink gate when the Run has a Station to ask (its Cable endpoint). The gate is the
/// `ai6` program hosting this handler, or the one `AI6_GREEN_INK_GATE` names.
fn gate_of(environment: &BTreeMap<String, String>) -> Option<Value> {
    let cable_url = environment
        .get("AI6_CABLE_MCP_URL")
        .filter(|_| has_endpoint(environment, "AI6_CABLE_MCP"))?;
    hook_program(environment).map(|program| gate_settings(&program, cable_url))
}

/// Keeps the working directory's own settings out of the harness unless AI6 allowed them:
/// only the user's settings file loads (`--setting-sources user`, so no project or local
/// hooks), and only the MCP servers AI6 passes (`--strict-mcp-config`, so no `.mcp.json`).
/// AI6's `--settings` and `--mcp-config` apply either way.
fn add_project_settings(argv: &mut Vec<String>, allowed: bool, mcp: bool) {
    if !allowed {
        argv.extend(["--setting-sources".to_owned(), "user".to_owned()]);
    }
    if !(allowed && mcp) {
        argv.push("--strict-mcp-config".to_owned());
    }
}

/// Gives Claude Code its own spend ceiling for this process (print mode only).
fn add_budget(argv: &mut Vec<String>, max_cost_micro_usd: Option<u64>) {
    if let Some(micro) = max_cost_micro_usd {
        argv.extend([
            "--max-budget-usd".to_owned(),
            format!("{}.{:06}", micro / 1_000_000, micro % 1_000_000),
        ]);
    }
}

/// The usage a `result` event reports: `usage` token counts and `total_cost_usd`, both
/// running totals for the Claude Code process.
fn decode_usage(value: &Value) -> Option<Spend> {
    if value.get("type").and_then(Value::as_str)? != "result" {
        return None;
    }
    let usage = value.get("usage");
    let cost = value.get("total_cost_usd").and_then(Value::as_f64);
    if usage.is_none() && cost.is_none() {
        return None;
    }
    let count = |key: &str| {
        usage
            .and_then(|usage| usage.get(key))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    let mut spend = Spend::new("");
    spend.input = count("input_tokens");
    spend.output = count("output_tokens");
    spend.cache_read = count("cache_read_input_tokens");
    spend.cache_write = count("cache_creation_input_tokens");
    spend.cost_micro_usd = cost.map(micro_usd);
    Some(spend)
}

/// What an event tells of the account's usage: the Claude Code process's running spend on a
/// `result`, and the window of a `rate_limit_event`.
fn decode_report(value: &Value) -> Option<UsageReport> {
    let spend = decode_usage(value);
    let buckets = decode_quota(value);
    if spend.is_none() && buckets.is_empty() {
        return None;
    }
    let mut report = UsageReport::new();
    report.spend = spend;
    report.buckets = buckets;
    Some(report)
}

/// Everything `open` needs to start Claude Code.
struct Opening<'a> {
    config: &'a ClaudeConfig,
    terminal: Object<dyn AgentTerminal>,
    /// The flags after those the driver always passes, as AI6 builds them.
    flags: Vec<String>,
    cwd: &'a str,
    environment: BTreeMap<String, String>,
    session: SessionStart,
    /// The Run a resumed launch must report.
    expected_run_id: Option<RunId>,
    /// For a restricted (answer-only or assistant) Run, what it may call.
    restricted: Option<Allowed>,
    /// The oldest Claude Code the Run may use, when its tools are taken over by a hook.
    minimum_version: Option<String>,
    /// The directory of the context file in `flags`, removed when the Run is dropped.
    private: Option<tempfile::TempDir>,
}

/// Starts Claude Code on the Station's terminal through `coqui-acp-claude`, and waits for it to
/// answer its `initialize` request.
fn open(opening: Opening<'_>) -> Result<ClaudeRun, ProviderError> {
    let Opening {
        config,
        terminal,
        flags,
        cwd,
        environment,
        session,
        expected_run_id,
        restricted,
        private,
        minimum_version,
    } = opening;
    let mut launch = ClaudeLaunch::new(cwd);
    launch.executable = config.executable.clone().into();
    launch.session = session;
    // AI6 reads the stream's whole messages, and decides each permission by flags and settings.
    launch.partial_messages = false;
    launch.permission_prompts = false;
    launch.extra_args = flags.into_iter().map(OsString::from).collect();

    let link = Arc::new(Link::default());
    let shared = Arc::new(Shared::new(restricted, expected_run_id, Arc::clone(&link)));
    let mut settings = DriverSettings::new();
    settings.max_line = config.json_line_bytes;
    settings.tail_lines = usize::try_from(config.tail_lines).unwrap_or(usize::MAX);
    settings.tail_line_bytes = usize::try_from(config.tail_line_bytes).unwrap_or(usize::MAX);
    settings.exit_wait = Duration::from_millis(config.exit_wait_ms);
    settings.close_wait = Duration::from_millis(config.close_wait_ms);
    settings.version_wait = Duration::ZERO;
    settings.initialize_timeout = Duration::from_millis(config.initialize_wait_ms);
    {
        let shared = Arc::clone(&shared);
        settings.on_line = Some(Arc::new(move |value| shared.line(value)));
    }
    let mut limits = ai6::station::limits::TerminalOutputLimits::default();
    limits.json_line_bytes = ai6::Limit::at(config.json_line_bytes);
    limits.csi_bytes = ai6::Limit::at(config.csi_bytes);
    let spawner = TerminalSpawn {
        terminal,
        environment,
        limits,
        link,
    };
    let sink = Arc::clone(&shared);
    let session = match Session::start(&launch, &spawner, settings, move |event| sink.tell(event)) {
        Ok(session) => Some(session),
        // It ended, or refused to start, before it answered: the Run reports how, as one that
        // ends later does.
        Err(ClaudeError::Harness(reason)) => {
            shared.ended(&reason);
            None
        }
        Err(ClaudeError::Refused(why)) => {
            return Err(refuse(Status::GUATIAO_ERR_UNSUPPORTED, why));
        }
        Err(other) => {
            return Err(refuse(
                Status::GUATIAO_ERR_INTERNAL,
                polished(&other.to_string()),
            ));
        }
    };
    if let (Some(minimum), Some(running)) = (&minimum_version, &session) {
        let found = running.version();
        if found
            .as_deref()
            .is_none_or(|found| older_than(found, minimum))
        {
            running.close();
            return Err(refuse(
                Status::GUATIAO_ERR_UNSUPPORTED,
                format!(
                    "Claude Code {} cannot take over its tools: its hook must refuse a call when it fails, \n                     which needs {minimum} or later",
                    found.as_deref().unwrap_or("of an unknown version"),
                ),
            ));
        }
    }
    Ok(ClaudeRun {
        session,
        shared,
        _private: private,
    })
}

/// Whether the Claude Code version `found` (`2.1.326`, as it reports itself) is older than `minimum`. A version that
/// is not dotted numbers counts as older: nothing is known of its hooks.
fn older_than(found: &str, minimum: &str) -> bool {
    fn numbers(version: &str) -> Option<Vec<u64>> {
        let words = version.split_whitespace().next()?;
        let mut parts = words
            .split('.')
            .map(|part| part.parse::<u64>().ok())
            .collect::<Option<Vec<_>>>()?;
        parts.resize(parts.len().max(3), 0);
        Some(parts)
    }
    match (numbers(found), numbers(minimum)) {
        (Some(found), Some(minimum)) => found < minimum,
        _ => true,
    }
}

/// An exit reason in the words of a Run: how the driver words it, with a negative exit code also
/// as Windows names it.
fn polished(reason: &str) -> String {
    let mut text = reason
        .replace("before completing the session", "before completing the Run")
        .replace("closed its output", "closed its terminal");
    const CODE: &str = "exited with code ";
    if let Some(at) = text.find(CODE) {
        let start = at + CODE.len();
        let digits = text[start..]
            .char_indices()
            .find(|(index, c)| !(c.is_ascii_digit() || (*index == 0 && *c == '-')))
            .map_or(text.len(), |(index, _)| start + index);
        if let Ok(code) = text[start..digits].parse::<i64>() {
            text.replace_range(start..digits, &exit_code_text(code));
        }
    }
    text
}

/// What a Run's reader thread and its caller share.
struct Shared {
    events: Mutex<VecDeque<AgentEvent>>,
    arrived: Condvar,
    /// The provider ID, once Claude has reported it.
    run_id: Mutex<Option<RunId>>,
    /// The session a resumed launch must report, until a clear the Station asked for gives the
    /// Run another.
    expected_run_id: Mutex<Option<RunId>>,
    /// Set when the Station asked for a clear, until Claude Code's `conversation_reset` answers it.
    clear_asked: AtomicBool,
    /// Why the Run ended on a line Claude wrote, for the caller of `next_event` to be told once.
    refused: Mutex<Option<ProviderError>>,
    /// For a restricted (answer-only or assistant) Run, what it may call.
    restricted: Option<Allowed>,
    /// Set once a restricted Run called a tool it may not, and was ended: nothing it
    /// wrote after that is read.
    tripped: AtomicBool,
    /// Set once the end of Claude Code was reported as a `failed` event, or needs none.
    ended_reported: AtomicBool,
    link: Arc<Link>,
}

impl Shared {
    fn new(restricted: Option<Allowed>, expected_run_id: Option<RunId>, link: Arc<Link>) -> Self {
        Self {
            events: Mutex::new(VecDeque::new()),
            arrived: Condvar::new(),
            run_id: Mutex::new(None),
            expected_run_id: Mutex::new(expected_run_id),
            clear_asked: AtomicBool::new(false),
            refused: Mutex::new(None),
            restricted,
            tripped: AtomicBool::new(false),
            ended_reported: AtomicBool::new(false),
            link,
        }
    }

    fn push(&self, event: AgentEvent) {
        if let Ok(mut events) = self.events.lock() {
            events.push_back(event);
            self.arrived.notify_all();
        }
    }

    /// The `failed` event that ends a restricted Run whose `seen` event calls a tool outside
    /// its servers (`mcp__<server>__<tool>`) and the built-in tools its mode offers, after
    /// closing it; `None` when it calls none. The flags it was started with are meant to make
    /// this impossible; this backs them up. Which paths, commands and hosts a built-in tool may
    /// reach is the permission rules' and the sandbox's to enforce.
    fn tripped(&self, seen: &AgentEvent, value: &Value) -> Option<AgentEvent> {
        let allowed = self.restricted.as_ref()?;
        let mut forbidden = seen
            .tools
            .iter()
            .filter(|tool| {
                !(allowed
                    .servers
                    .iter()
                    .any(|server| tool.starts_with(&format!("mcp__{server}__")))
                    || allowed.builtins.iter().any(|builtin| builtin == *tool))
            })
            .cloned()
            .collect::<Vec<_>>();
        for block in unexpected_blocks(value) {
            if !forbidden.contains(&block) {
                forbidden.push(block);
            }
        }
        if forbidden.is_empty() {
            return None;
        }
        let reason = format!(
            "the restricted Claude Code Run called {}, which it may not use; the Run \
             was ended",
            forbidden.join(", ")
        );
        eprintln!("ai6: {reason}");
        self.link.kill();
        self.tripped.store(true, Ordering::Release);
        self.ended_reported.store(true, Ordering::Release);
        Some(event("failed", Some(reason)))
    }

    /// Takes one line Claude Code wrote, before the driver reads it; `false` ends Claude Code.
    fn line(&self, value: &Value) -> bool {
        if self.tripped.load(Ordering::Acquire) {
            return false;
        }
        if let Some(id) = value.get("session_id").and_then(Value::as_str) {
            let run_id = match RunId::try_from(id.to_string()) {
                Ok(run_id) => run_id,
                Err(error) => return self.refuse(refuse(Status::GUATIAO_ERR_BAD_VALUE, error)),
            };
            let different = self
                .expected_run_id
                .lock()
                .map(|expected| {
                    expected
                        .as_ref()
                        .is_some_and(|expected| expected != &run_id)
                })
                .unwrap_or(false);
            // Kept even when it is the wrong one: `run_id` is how the Station learns that.
            if let Ok(mut known) = self.run_id.lock() {
                *known = Some(run_id);
            }
            if different {
                return self.refuse(refuse(
                    Status::GUATIAO_ERR_BAD_VALUE,
                    "Claude resumed a different Run than requested",
                ));
            }
        }
        let kind = value.get("type").and_then(Value::as_str);
        // The clear the Station asked for makes a new session: the next id is the Run's.
        if kind == Some("conversation_reset")
            && self.clear_asked.swap(false, Ordering::AcqRel)
            && let Ok(mut expected) = self.expected_run_id.lock()
        {
            *expected = None;
        }
        if kind == Some("control_response") {
            control_answered(value);
        }
        if let Some(changed) = session_event(value) {
            self.push(changed);
            return true;
        }
        if matches!(kind, Some("user" | "control_response")) {
            return true;
        }
        let text = self
            .link
            .last
            .lock()
            .map(|last| last.clone())
            .unwrap_or_default();
        if let Some(event) = decode_event(value, text) {
            if let Some(ended) = self.tripped(&event, value) {
                self.push(ended);
                return false;
            }
            if let Some(denied) = decode_denials(value) {
                self.push(denied);
            }
            self.push(event);
        }
        true
    }

    /// Ends the Run on a line it should not have written; the caller of `next_event` is told why.
    fn refuse(&self, error: ProviderError) -> bool {
        if let Ok(mut refused) = self.refused.lock() {
            refused.get_or_insert(error);
        }
        self.ended_reported.store(true, Ordering::Release);
        // Waking the caller is how it learns.
        if let Ok(_events) = self.events.lock() {
            self.arrived.notify_all();
        }
        false
    }

    /// Takes what the driver tells of Claude Code.
    fn tell(&self, told: ClaudeEvent) -> bool {
        match told {
            ClaudeEvent::Output(text) => self.push(AgentEvent {
                kind: "output".to_owned(),
                text: Some(text),
                data: None,
                limit: None,
                tools: Vec::new(),
                report: None,
            }),
            ClaudeEvent::Exited(reason) => self.ended(&reason),
            _ => {}
        }
        true
    }

    /// The end of Claude Code ends the Run once, with the reason.
    fn ended(&self, reason: &str) {
        if !self.ended_reported.swap(true, Ordering::AcqRel) {
            let reason = polished(reason);
            eprintln!("ai6: {reason}");
            self.push(event("failed", Some(reason)));
        }
    }
}

/// A started Claude Code, as one of AI6's Runs.
struct ClaudeRun {
    /// `None` for a Claude Code that ended before it was started: its Run only reports that.
    session: Option<Session>,
    shared: Arc<Shared>,
    /// Holds the Run's private directory until the Run is dropped.
    _private: Option<tempfile::TempDir>,
}

impl ClaudeRun {
    fn command(&self, command: &SessionCommand) -> Result<(), ProviderError> {
        // A resumed Run holds the session it was asked for; a clear gives it another, which is
        // then the one it holds.
        if *command == SessionCommand::Clear {
            self.shared.clear_asked.store(true, Ordering::Release);
        }
        match &self.session {
            Some(session) => session
                .prompt(&[Content::Text(command_text(command))])
                .map_err(|error| refuse(Status::GUATIAO_ERR_INTERNAL, error)),
            None => Ok(()),
        }
    }

    fn send(&self, text: &str) -> Result<(), ProviderError> {
        match &self.session {
            Some(session) => session
                .prompt(&contents(text))
                .map_err(|error| refuse(Status::GUATIAO_ERR_INTERNAL, error)),
            None => Ok(()),
        }
    }
}

/// The user message that asks Claude Code for `command`: its own slash command, which stream-json
/// input runs as a turn of its own (`/compact` ends in a `compact_boundary`, `/clear` in a
/// `conversation_reset`, each followed by a `result`).
fn command_text(command: &SessionCommand) -> String {
    match command {
        SessionCommand::Compact { focus } => {
            let focus = focus
                .as_deref()
                .map(|focus| focus.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|focus| !focus.is_empty());
            match focus {
                Some(focus) => format!("/compact {focus}"),
                None => "/compact".to_owned(),
            }
        }
        SessionCommand::Clear => "/clear".to_owned(),
    }
}

/// What a line of Claude Code's says of a conversation changing, as the event that reports
/// it: `system/compact_boundary` (with the tokens before and after), a `system/status` that
/// reports a compaction failed, and `conversation_reset`. Any other line is no change.
fn session_event(value: &Value) -> Option<AgentEvent> {
    let kind = value.get("type").and_then(Value::as_str)?;
    let subtype = value.get("subtype").and_then(Value::as_str);
    match (kind, subtype) {
        ("system", Some("compact_boundary")) => {
            let meta = value.get("compact_metadata");
            let number = |key: &str| meta.and_then(|meta| meta.get(key)).and_then(Value::as_u64);
            Some(
                SessionChange {
                    trigger: meta
                        .and_then(|meta| meta.get("trigger"))
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    tokens_before: number("pre_tokens"),
                    tokens_after: number("post_tokens"),
                    session_id: None,
                }
                .event(ai6::COMPACTED_EVENT, None),
            )
        }
        ("system", Some("status"))
            if value.get("compact_result").and_then(Value::as_str) == Some("failed") =>
        {
            let why = value
                .get("compact_error")
                .and_then(Value::as_str)
                .unwrap_or("Claude Code did not compact the conversation");
            Some(SessionChange::default().event(ai6::COMPACT_FAILED_EVENT, Some(why.to_owned())))
        }
        ("conversation_reset", _) => Some(
            SessionChange {
                trigger: value
                    .get("trigger")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                ..SessionChange::default()
            }
            .event(ai6::CLEARED_EVENT, None),
        ),
        _ => None,
    }
}

/// A message in AI6's content form as the driver's blocks: the images it carries, then its text.
fn contents(text: &str) -> Vec<Content> {
    match ai6::MessageContent::decode(text) {
        Some(content) => content
            .images
            .iter()
            .map(|image| Content::Image {
                mime_type: image.media_type.clone(),
                data: image.data.clone(),
            })
            .chain([Content::Text(content.text)])
            .collect(),
        None => vec![Content::Text(text.to_owned())],
    }
}

/// Logs a `control_response` that reports an error; a success needs nothing. Claude Code
/// 2.1.310 answers an interrupt with `success` (`{"still_queued":[]}`) even when no turn is
/// running, and a request it does not support with `error` and its reason.
fn control_answered(value: &Value) {
    let Some(response) = value.get("response") else {
        return;
    };
    if response.get("subtype").and_then(Value::as_str) == Some("error") {
        let error = response
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("no reason given");
        eprintln!("ai6: Claude Code refused a control request: {error}");
    }
}

impl ai6::AgentSession for ClaudeRun {
    fn session_id(&self) -> Result<Option<String>, ProviderError> {
        Ok(lock(&self.shared.run_id)?.clone().map(String::from))
    }

    fn send_message(&self, message: AgentMessage) -> Result<(), ProviderError> {
        match SessionCommand::parse(&message.text)
            .map_err(|why| refuse(Status::GUATIAO_ERR_BAD_VALUE, why))?
        {
            Some(command) => self.command(&command),
            None => self.send(&message.text),
        }
    }

    fn next_event(&self, timeout_ms: i64) -> Result<Option<AgentEvent>, ProviderError> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
        let mut events = lock(&self.shared.events)?;
        loop {
            if let Some(event) = events.pop_front() {
                return Ok(Some(event));
            }
            if let Some(error) = lock(&self.shared.refused)?.take() {
                return Err(error);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            events = self
                .shared
                .arrived
                .wait_timeout(events, remaining)
                .map_err(|_| refuse(Status::GUATIAO_ERR_INTERNAL, "run lock was poisoned"))?
                .0;
        }
    }

    /// Stops the running turn with stream-json's `interrupt` control request, in the Agent
    /// SDK's shape; the `control_response` Claude answers with is read and dropped.
    fn interrupt(&self) -> Result<(), ProviderError> {
        match &self.session {
            Some(session) => session
                .interrupt()
                .map_err(|error| refuse(Status::GUATIAO_ERR_INTERNAL, error)),
            None => Ok(()),
        }
    }

    /// Ends Claude Code. The caller may remove the working directory next, which it holds until
    /// it has exited, so this waits for that.
    fn close(&self) -> Result<(), ProviderError> {
        // The exit this causes is no failure, and the Station's log does not say it is one.
        self.shared.ended_reported.store(true, Ordering::Release);
        if let Some(session) = &self.session {
            session.close();
        }
        Ok(())
    }
}

/// A user message in stream-json's shape: its text, after the images a message in AI6's
/// content form carries, each as a base64 `image` block.
/// A user message as the driver writes it, for the tests that hold its shape.
#[cfg(test)]
fn user_input(text: &str) -> Value {
    let blocks = coqui_acp_claude::user_blocks(&contents(text)).unwrap();
    json!({"type": "user", "message": {"role": "user", "content": blocks}})
}

fn event(kind: &str, text: Option<String>) -> AgentEvent {
    AgentEvent {
        kind: kind.to_string(),
        text,
        data: None,
        limit: None,
        tools: Vec::new(),
        report: None,
    }
}

/// Recognises Claude Code's refusal to continue until a quota resets: the driver's reading of the line
/// ([`coqui_acp_claude::limit_of_line`]), with the wait the words state and the one limit that follows the
/// work and not the account.
fn decode_limit(value: &Value) -> Option<(LimitHit, Option<String>)> {
    let mut limit = coqui_acp_claude::limit_of_line(value)?;
    let text = limit.text.clone();
    // A wait the words state (`retry after 90 seconds`) is the refusal's own.
    limit.retry_after = text
        .as_deref()
        .and_then(|words| {
            infer_limit(
                words,
                &["429", "usage limit", "limit reached", "hit your limit"],
            )
        })
        .and_then(|stated| stated.retry_after);
    Some((limit, text))
}

/// The quota a `rate_limit_event` reports, whatever its status: the window
/// (`rateLimitType`), the status, `resetsAt`, and `utilization` as thousandths when it is a
/// fraction between 0 and 1.
fn decode_quota(value: &Value) -> Vec<Bucket> {
    if value.get("type").and_then(Value::as_str) != Some("rate_limit_event") {
        return Vec::new();
    }
    let Some(info) = value.get("rate_limit_info") else {
        return Vec::new();
    };
    let mut bucket = Bucket::new(
        info.get("rateLimitType")
            .and_then(Value::as_str)
            .unwrap_or("unknown"),
    );
    if let Some(used) = info
        .get("utilization")
        .and_then(Value::as_f64)
        .filter(|fraction| (0.0..=1.0).contains(fraction))
    {
        bucket.limit = Some(1000);
        bucket.used = Some((used * 1000.0).round() as u64);
    }
    bucket.refill = Refill::FixedWindow {
        length: None,
        resets_at: info
            .get("resetsAt")
            .and_then(Value::as_i64)
            .map(unix_seconds),
    };
    bucket.status = match info.get("status").and_then(Value::as_str) {
        Some("allowed") => BucketStatus::Ok,
        Some("allowed_warning") => BucketStatus::Warning,
        Some("rejected") => BucketStatus::Exhausted,
        _ => BucketStatus::Unknown,
    };
    vec![bucket]
}

/// A Unix timestamp that may be in seconds or milliseconds.
fn unix_seconds(value: i64) -> i64 {
    if value > 100_000_000_000 {
        value / 1000
    } else {
        value
    }
}

fn decode_event(value: &Value, line: Vec<u8>) -> Option<AgentEvent> {
    let event_type = value.get("type").and_then(Value::as_str).unwrap_or("event");
    if event_type == "user" {
        return None;
    }
    if let Some((limit, text)) = decode_limit(value) {
        return Some(AgentEvent {
            kind: LIMIT_EVENT.to_owned(),
            text,
            data: Some(line),
            limit: Some(limit),
            tools: Vec::new(),
            report: decode_report(value),
        });
    }
    // Claude Code retries a gateway's refusal for hours (`api_retry`); a token-cap refusal is the
    // same every time, so the turn ends with the gateway's own words.
    if event_type == "system"
        && value.get("subtype").and_then(Value::as_str) == Some("api_retry")
        && let Some(words) = ai6::token_cap_refusal(value)
    {
        return Some(AgentEvent {
            data: Some(line),
            ..event("failed", Some(words))
        });
    }
    let tools = decode_tools(value);
    let error_result = event_type == "result" && result_is_error(value);
    let kind = match event_type {
        "result" if error_result => "failed",
        "result" => "completed",
        "error" => "failed",
        "assistant" if !tools.is_empty() => "tool",
        "assistant" | "stream_event" => "text",
        other => other,
    };
    let text = value
        .pointer("/result")
        .and_then(Value::as_str)
        .or_else(|| {
            value
                .pointer("/message/content/0/text")
                .and_then(Value::as_str)
        })
        .or_else(|| value.pointer("/event/delta/text").and_then(Value::as_str))
        .map(str::to_string)
        .or_else(|| error_result.then(|| result_errors(value)).flatten());
    Some(AgentEvent {
        kind: kind.to_string(),
        text,
        data: Some(line),
        limit: None,
        tools,
        report: decode_report(value),
    })
}

/// The event for the calls a `result` lists under `permission_denials`, a turn that otherwise
/// reads as a success: its text names each tool once, in the order first refused, and its data
/// lists every call as `{"tool", "target"}`, the target being the one field of the call's input
/// that says what it reached (a path, a command, an address or a pattern). The rest of the input
/// stays out, since it may hold anything the model wrote; the reader cuts and screens the target.
fn decode_denials(value: &Value) -> Option<AgentEvent> {
    if value.get("type").and_then(Value::as_str) != Some("result") {
        return None;
    }
    let mut tools: Vec<&str> = Vec::new();
    let mut calls: Vec<Value> = Vec::new();
    for denial in value.get("permission_denials")?.as_array()? {
        if let Some(tool) = denial.get("tool_name").and_then(Value::as_str) {
            if !tools.contains(&tool) {
                tools.push(tool);
            }
            let target = denial.get("tool_input").and_then(|input| {
                [
                    "file_path",
                    "notebook_path",
                    "path",
                    "command",
                    "url",
                    "pattern",
                ]
                .iter()
                .find_map(|field| input.get(*field).and_then(Value::as_str))
            });
            calls.push(json!({"tool": tool, "target": target}));
        }
    }
    let mut denied = (!tools.is_empty()).then(|| event(DENIED_EVENT, Some(tools.join(", "))))?;
    denied.data = serde_json::to_vec(&calls).ok();
    Some(denied)
}

/// Whether a `result` reports that the turn did not do its work: `is_error`, which Claude Code
/// 2.1.316 sets with `subtype: success` when no login reached a model, or an `error_*` subtype.
fn result_is_error(value: &Value) -> bool {
    value.get("is_error").and_then(Value::as_bool) == Some(true)
        || value
            .get("subtype")
            .and_then(Value::as_str)
            .is_some_and(|subtype| subtype.starts_with("error"))
}

/// The `errors` of a `result` with no `result` text, one per line.
fn result_errors(value: &Value) -> Option<String> {
    let errors: Vec<&str> = value
        .get("errors")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    (!errors.is_empty()).then(|| errors.join("\n"))
}

/// The tools an `assistant` message calls, one per tool-call content block: a `tool_use`
/// block (a tool Claude Code runs) by its `name`; any other `*_tool_use` block, which the
/// Messages API runs itself (`server_tool_use` for the advisor, web search or code execution,
/// `mcp_tool_use` for its MCP connector), as `TYPE:NAME`, which no `mcp__` rule matches.
fn decode_tools(value: &Value) -> Vec<String> {
    if value.get("type").and_then(Value::as_str) != Some("assistant") {
        return Vec::new();
    }
    value
        .pointer("/message/content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| {
            let kind = block.get("type").and_then(Value::as_str)?;
            let name = block.get("name").and_then(Value::as_str).unwrap_or("");
            match kind {
                "tool_use" => Some(name.to_owned()),
                kind if kind.ends_with("_tool_use") => Some(format!("{kind}:{name}")),
                _ => None,
            }
        })
        .collect()
}

/// The content block types an `assistant` message of a restricted Run may hold: prose,
/// reasoning, and a call of a tool Claude Code runs (checked by name).
const EXPECTED_BLOCKS: [&str; 4] = ["text", "thinking", "redacted_thinking", "tool_use"];

/// Every content block of an `assistant` message whose type is not [`EXPECTED_BLOCKS`], as
/// `TYPE` or `TYPE:NAME`: a call the Messages API runs itself (`server_tool_use`,
/// `mcp_tool_use`), its result (`web_search_tool_result`, `mcp_tool_result`), a block with no
/// type, or one of a type Claude Code adds later.
fn unexpected_blocks(value: &Value) -> Vec<String> {
    if value.get("type").and_then(Value::as_str) != Some("assistant") {
        return Vec::new();
    }
    value
        .pointer("/message/content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| {
            let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
            if EXPECTED_BLOCKS.contains(&kind) {
                return None;
            }
            let kind = if kind.is_empty() { "untyped" } else { kind };
            Some(match block.get("name").and_then(Value::as_str) {
                Some(name) => format!("{kind}:{name}"),
                None => kind.to_owned(),
            })
        })
        .collect()
}

fn lock<T>(mutex: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, ProviderError> {
    mutex
        .lock()
        .map_err(|_| refuse(Status::GUATIAO_ERR_INTERNAL, "run lock was poisoned"))
}

#[cfg(test)]
fn internal(error: impl std::fmt::Display) -> ProviderError {
    refuse(Status::GUATIAO_ERR_INTERNAL, error)
}

fn refuse(status: Status, error: impl std::fmt::Display) -> ProviderError {
    ProviderError::new(status, &error.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_harness_the_station_closed_is_not_reported_as_having_exited() {
        let shared = Arc::new(Shared::new(None, None, Arc::new(Link::default())));
        let run = ClaudeRun {
            session: None,
            shared: Arc::clone(&shared),
            _private: None,
        };
        run.close().unwrap();
        shared.ended("Claude Code exited with code 1 before completing the session");
        assert!(
            run.next_event(0).unwrap().is_none(),
            "the exit the close caused is no failed event"
        );
        // One that ends by itself still is reported.
        let alone = Arc::new(Shared::new(None, None, Arc::new(Link::default())));
        let run = ClaudeRun {
            session: None,
            shared: Arc::clone(&alone),
            _private: None,
        };
        alone.ended("Claude Code exited with code 1 before completing the session");
        assert_eq!(run.next_event(0).unwrap().unwrap().kind, "failed");
    }

    use super::*;
    use ai6::LimitKind;
    use ai6::directorates::q::terminal::{
        ExitInfo, READ_TIMED_OUT, STREAM_COLS, Spec, TerminalRun,
    };
    use ai6::guatiao::{FromValue, ToValue};
    use std::collections::VecDeque;

    #[test]
    fn a_runs_transcript_is_found_under_its_configuration_directory() {
        let config = tempfile::tempdir().unwrap();
        let project = config.path().join("projects").join("-work-repo");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("abc-123.jsonl"), "{}\n").unwrap();
        let query = |run: &str| RunRecordQuery {
            run_id: run.to_owned(),
            working_directory: "/work/repo".to_owned(),
            environment: BTreeMap::from([(
                "CLAUDE_CONFIG_DIR".to_owned(),
                config.path().to_string_lossy().into_owned(),
            )]),
        };
        let found = claude_record(&query("abc-123")).unwrap();
        assert_eq!(
            std::path::PathBuf::from(found.path),
            project.join("abc-123.jsonl")
        );
        assert_eq!(found.format, RECORD_FORMAT);
        assert!(claude_record(&query("other")).is_none());
        assert!(claude_record(&query("../abc-123")).is_none());
    }

    /// Claude Code 2.1.316's answer to `initialize`, cut to what the listing reads, with the
    /// `account` it also carries: that is never read.
    fn initialize_answer() -> Value {
        json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": "ai6-models",
                "response": {
                    "account": {"email": "someone@example.invalid"},
                    "models": [
                        {"value": "default", "resolvedModel": "claude-opus-5-5",
                         "displayName": "Default (recommended)",
                         "description": "Use the default model", "supportsEffort": true},
                        {"value": "claude-haiku-5-5", "resolvedModel": "claude-haiku-5-5",
                         "displayName": "Haiku"},
                        {"value": "opus", "displayName": "Opus", "supportsEffort": true,
                         "supportedEffortLevels": ["low", "high"]},
                        {"displayName": "no value: not a model"}
                    ]
                }
            }
        })
    }

    #[test]
    fn the_models_claude_code_lists_are_read_from_its_initialize_answer() {
        let answer = models_of(&initialize_answer());
        let models = answer.value().expect("the models are known");
        let ids: Vec<_> = models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, ["default", "claude-haiku-5-5", "opus"]);
        assert_eq!(models[0].name.as_deref(), Some("Default (recommended)"));
        assert_eq!(
            models[0].description.as_deref(),
            Some("Use the default model (resolves to claude-opus-5-5)")
        );
        assert_eq!(models[1].description, None, "an id that resolves to itself");
        assert!(
            !format!("{answer:?}").contains("someone@example"),
            "the account is never read"
        );
    }

    #[test]
    fn a_model_lists_the_efforts_it_takes_and_none_where_it_takes_none() {
        let answer = models_of(&initialize_answer());
        let models = answer.value().unwrap();
        assert_eq!(
            models[0].efforts, EFFORTS,
            "it says it takes effort and names no levels: the command line's own"
        );
        assert!(models[1].efforts.is_empty(), "it does not take effort");
        assert_eq!(models[2].efforts, ["low", "high"], "the levels it names");
    }

    #[test]
    fn an_answer_without_models_or_a_refusal_is_unknown_never_empty() {
        for answer in [
            json!({"type": "control_response", "response": {"subtype": "error", "request_id": "ai6-models"}}),
            json!({"type": "control_response", "response": {"subtype": "success", "response": {"commands": []}}}),
        ] {
            let models = models_of(&answer);
            assert!(
                matches!(&models, Answer::Unknown { reason } if !reason.is_empty()),
                "{models:?}"
            );
        }
    }

    #[test]
    fn what_the_command_line_takes_is_known_and_what_claude_code_has_no_such_thing_as_is_declared()
    {
        let options = start_options_of(Answer::unknown("it did not answer"));
        assert!(
            matches!(&options.models, Answer::Unknown { reason } if reason == "it did not answer")
        );
        let efforts: Vec<_> = options
            .efforts
            .value()
            .unwrap()
            .iter()
            .map(|choice| choice.id.as_str())
            .collect();
        assert_eq!(efforts, ["low", "medium", "high", "xhigh", "max"]);
        let modes: Vec<_> = options
            .modes
            .value()
            .unwrap()
            .iter()
            .map(|choice| choice.id.as_str())
            .collect();
        assert_eq!(modes, ["manual", "accept_edits", "auto", "plan", "bypass"]);
        assert_eq!(options.config, Answer::NotSupported);
        assert_eq!(options.sessions, Answer::NotSupported);
    }

    #[test]
    fn a_claude_code_that_cannot_run_has_unknown_models_and_the_rest_as_declared() {
        let config = ClaudeConfig {
            executable: "ai6-no-such-claude".to_owned(),
            ..ClaudeConfig::default()
        };
        let options = ClaudeHandler::try_from(config)
            .unwrap()
            .start_options(BTreeMap::new())
            .unwrap();
        assert!(
            matches!(options.models, Answer::Unknown { .. }),
            "{options:?}"
        );
        assert!(options.efforts.is_known() && options.modes.is_known());
        assert_eq!(options.sessions, Answer::NotSupported);
    }

    /// Against the real Claude Code on this machine, with no login and no network: the harness
    /// answers `initialize` before any turn. Run with `AI6_TEST_LIVE_HARNESSES=1`.
    #[test]
    #[ignore = "needs Claude Code installed; set AI6_TEST_LIVE_HARNESSES=1 and run with --ignored"]
    fn live_claude_code_lists_models_with_no_login_and_no_turn() {
        assert!(
            std::env::var_os("AI6_TEST_LIVE_HARNESSES").is_some(),
            "set AI6_TEST_LIVE_HARNESSES=1"
        );
        let home = tempfile::tempdir().unwrap();
        let path = std::env::var("PATH").unwrap_or_default();
        let environment = BTreeMap::from([
            ("PATH".to_owned(), path),
            (
                "SYSTEMROOT".to_owned(),
                std::env::var("SYSTEMROOT").unwrap_or_default(),
            ),
            ("HOME".to_owned(), home.path().display().to_string()),
            ("USERPROFILE".to_owned(), home.path().display().to_string()),
            ("APPDATA".to_owned(), home.path().display().to_string()),
            ("LOCALAPPDATA".to_owned(), home.path().display().to_string()),
            (
                "CLAUDE_CONFIG_DIR".to_owned(),
                home.path().join(".claude").display().to_string(),
            ),
            ("ANTHROPIC_API_KEY".to_owned(), "dummy-not-a-key".to_owned()),
            (
                "ANTHROPIC_BASE_URL".to_owned(),
                "http://127.0.0.1:9".to_owned(),
            ),
        ]);
        let handler = ClaudeHandler::try_from(ClaudeConfig::default()).unwrap();
        let options = handler.start_options(environment).unwrap();
        let models = options
            .models
            .value()
            .unwrap_or_else(|| panic!("{options:?}"));
        assert!(models.iter().any(|model| model.id == "opus"), "{options:?}");
    }
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::sync::Arc;
    use std::sync::mpsc::{self, Receiver};
    use std::thread;
    use std::time::{Duration, Instant};

    #[derive(Clone)]
    struct ProcessTerminal {
        specs: Arc<Mutex<Vec<Spec>>>,
        /// The text of the `--append-system-prompt-file` each spawn named, read as it spawned:
        /// the Run removes the file when it ends.
        contexts: Arc<Mutex<Vec<Option<String>>>>,
        /// Keeps the output open after the child exits, as ConPTY does.
        keep_open: bool,
    }

    impl ProcessTerminal {
        fn new() -> Self {
            Self {
                specs: Arc::new(Mutex::new(Vec::new())),
                contexts: Arc::new(Mutex::new(Vec::new())),
                keep_open: false,
            }
        }

        fn kept_open() -> Self {
            Self {
                keep_open: true,
                ..Self::new()
            }
        }
    }

    /// A line the fake child writes that the fixture hands over although it is not JSON: the
    /// harness's own diagnostics.
    const FAKE_TEXT: &str = "fake-claude: ";

    impl AgentTerminal for ProcessTerminal {
        fn spawn_private(
            &self,
            value: &ai6::guatiao::Value,
        ) -> Result<Object<dyn TerminalRun>, ProviderError> {
            self.spawn(value)
        }

        fn spawn(
            &self,
            value: &ai6::guatiao::Value,
        ) -> Result<Object<dyn TerminalRun>, ProviderError> {
            let spec = Spec::from_value(value).map_err(internal)?;
            self.specs.lock().unwrap().push(spec.clone());
            let file = spec
                .argv
                .iter()
                .position(|argument| argument == "--append-system-prompt-file")
                .map(|at| std::fs::read_to_string(&spec.argv[at + 1]).unwrap());
            self.contexts.lock().unwrap().push(file);

            let mut child = Command::new(std::env::current_exe().map_err(internal)?)
                .args(["--exact", "tests::fake_claude_child", "--nocapture"])
                .env("AI6_FAKE_CLAUDE_CHILD", "1")
                .envs(spec.env.unwrap_or_default())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(internal)?;
            let stdin = child.stdin.take().ok_or_else(|| {
                refuse(
                    Status::GUATIAO_ERR_INTERNAL,
                    "fake Claude stdin is unavailable",
                )
            })?;
            let stdout = child.stdout.take().ok_or_else(|| {
                refuse(
                    Status::GUATIAO_ERR_INTERNAL,
                    "fake Claude stdout is unavailable",
                )
            })?;
            let (sender, receiver) = mpsc::channel();
            let held_open = self.keep_open.then(|| sender.clone());
            thread::spawn(move || forward_json_lines(stdout, sender));

            Ok(ProcessTerminalRun {
                child: Mutex::new(child),
                stdin: Mutex::new(stdin),
                receiver: Mutex::new(receiver),
                pending: Mutex::new(VecDeque::new()),
                _held_open: held_open,
            }
            .into_object())
        }
    }

    fn forward_json_lines(mut stdout: impl Read, sender: mpsc::Sender<Vec<u8>>) {
        let mut reader = BufReader::new(&mut stdout);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => return,
                Ok(_)
                    if serde_json::from_slice::<Value>(&line).is_ok()
                        || line.starts_with(FAKE_TEXT.as_bytes()) =>
                {
                    if sender.send(line.clone()).is_err() {
                        return;
                    }
                }
                Ok(_) => {}
            }
        }
    }

    struct ProcessTerminalRun {
        child: Mutex<Child>,
        stdin: Mutex<ChildStdin>,
        receiver: Mutex<Receiver<Vec<u8>>>,
        pending: Mutex<VecDeque<u8>>,
        _held_open: Option<mpsc::Sender<Vec<u8>>>,
    }

    impl TerminalRun for ProcessTerminalRun {
        fn pid(&self) -> i64 {
            i64::from(self.child.lock().unwrap().id())
        }

        fn read(&self, dst: &mut [u8], timeout_ms: i64) -> Result<i64, ProviderError> {
            let mut pending = self.pending.lock().unwrap();
            if pending.is_empty() {
                match self
                    .receiver
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_millis(timeout_ms.max(0) as u64))
                {
                    Ok(bytes) => pending.extend(bytes),
                    Err(mpsc::RecvTimeoutError::Timeout) => return Ok(READ_TIMED_OUT),
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(0),
                }
            }
            let count = dst.len().min(pending.len());
            for byte in &mut dst[..count] {
                *byte = pending
                    .pop_front()
                    .expect("count is bounded by pending bytes");
            }
            Ok(count as i64)
        }

        fn write(&self, data: &[u8]) -> Result<(), ProviderError> {
            self.stdin.lock().unwrap().write_all(data).map_err(internal)
        }

        fn resize(&self, _rows: i64, _cols: i64) -> Result<(), ProviderError> {
            Ok(())
        }

        fn kill(&self) -> Result<(), ProviderError> {
            let mut child = self.child.lock().unwrap();
            match child.kill() {
                Ok(()) => child.wait().map(|_| ()).map_err(internal),
                Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => Ok(()),
                Err(error) => Err(internal(error)),
            }
        }

        fn exit_status(&self, timeout_ms: i64) -> Result<ai6::guatiao::Value, ProviderError> {
            let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
            loop {
                if let Some(status) = self.child.lock().unwrap().try_wait().map_err(internal)? {
                    return ExitInfo {
                        running: false,
                        code: status.code().map(i64::from),
                        signal: None,
                    }
                    .to_value()
                    .map_err(internal);
                }
                if Instant::now() >= deadline {
                    return ExitInfo {
                        running: true,
                        ..ExitInfo::default()
                    }
                    .to_value()
                    .map_err(internal);
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    #[test]
    fn fake_claude_child() {
        if std::env::var_os("AI6_FAKE_CLAUDE_CHILD").is_none() {
            return;
        }
        let stdout = std::io::stdout();
        let mut stdout = stdout.lock();
        // Claude Code reads its first input before it writes anything (stream-json input); one
        // that cannot go on then says why and exits.
        if let Ok(code) = std::env::var("CLAUDE_FIXTURE_EXIT") {
            let mut first = String::new();
            std::io::stdin().lock().read_line(&mut first).unwrap();
            writeln!(stdout, "{FAKE_TEXT}Error: the stored login has expired").unwrap();
            stdout.flush().unwrap();
            std::process::exit(code.parse().unwrap());
        }
        let run_id = std::env::var("CLAUDE_FIXTURE_RUN_ID").unwrap();
        let mut initialized = false;
        for line in std::io::stdin().lock().lines() {
            let message: Value = serde_json::from_str(&line.unwrap()).unwrap();
            if message["type"] == "control_request" {
                if message.pointer("/request/subtype") == Some(&json!("initialize")) {
                    let answer = json!({"type": "control_response", "response": {
                        "subtype": "success", "request_id": message["request_id"],
                        "response": {}}});
                    writeln!(stdout, "{answer}").unwrap();
                    stdout.flush().unwrap();
                }
                continue;
            }
            if !std::mem::replace(&mut initialized, true) {
                writeln!(
                    stdout,
                    "{}",
                    json!({"type":"system","subtype":"init","session_id":run_id})
                )
                .unwrap();
            }
            let Some(text) = message
                .pointer("/message/content/0/text")
                .and_then(Value::as_str)
            else {
                continue;
            };
            writeln!(
                stdout,
                "{}",
                json!({"type":"assistant","session_id":run_id,"message":{"content":[{"type":"text","text":text}]}})
            )
            .unwrap();
            writeln!(
                stdout,
                "{}",
                json!({"type":"result","session_id":run_id,"result":text})
            )
            .unwrap();
            stdout.flush().unwrap();
        }
    }

    fn read_to_completion(run: &Object<dyn AgentSession>) -> Vec<AgentEvent> {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut events = Vec::new();
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if let Some(event) = run
                .next_event(remaining.as_millis().min(i64::MAX as u128) as i64)
                .unwrap()
            {
                let completed = event.kind == "completed";
                events.push(event);
                if completed {
                    return events;
                }
            }
        }
        panic!("fake Claude did not complete the Run")
    }

    #[test]
    fn process_run_restarts_and_resumes_with_the_same_provider_id() {
        let terminal = ProcessTerminal::new();
        let run_id = RunId::try_new("claude-process-session-42").unwrap();
        let environment =
            BTreeMap::from([("CLAUDE_FIXTURE_RUN_ID".to_owned(), run_id.to_string())]);
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-process-fixture".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();

        let started = handler
            .start(
                AgentStart {
                    mission_id: "mission-process-42".parse().unwrap(),
                    agent_id: "007".to_owned(),
                    prompt: "first process turn".to_owned(),
                    initial_context: vec!["context before the prompt".to_owned()],
                    working_directory: std::env::current_dir()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    clearance: "field".to_owned(),
                    environment: environment.clone(),
                    model: Some("sonnet".to_owned()),
                    effort: Some("high".to_owned()),
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    overlays: Default::default(),
                    loadout: Default::default(),
                    ledger: None,
                },
                terminal.clone().into_object(),
            )
            .unwrap();
        let first_events = read_to_completion(&started);
        assert_eq!(started.session_id().unwrap(), Some(run_id.to_string()));
        assert!(first_events.iter().any(|event| {
            event.kind == "completed" && event.text.as_deref() == Some("first process turn")
        }));
        started.close().unwrap();

        let resumed = handler
            .resume(
                AgentResume {
                    clearance: "field".to_owned(),
                    mission_id: "mission-process-42".parse().unwrap(),
                    run_id: run_id.clone(),
                    message: Some("resumed process turn".to_owned()),
                    working_directory: std::env::current_dir()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    environment,
                    model: Some("sonnet".to_owned()),
                    effort: Some("high".to_owned()),
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    initial_context: Vec::new(),
                    overlays: Default::default(),
                    loadout: Default::default(),
                },
                terminal.clone().into_object(),
            )
            .unwrap();
        let resumed_events = read_to_completion(&resumed);
        assert_eq!(resumed.session_id().unwrap(), Some(run_id.to_string()));
        assert!(resumed_events.iter().any(|event| {
            event.kind == "completed" && event.text.as_deref() == Some("resumed process turn")
        }));
        resumed.close().unwrap();

        let specs = terminal.specs.lock().unwrap();
        assert_eq!(specs.len(), 2);
        assert!(
            specs[0]
                .argv
                .iter()
                .all(|arg| !arg.starts_with("--append-system-prompt=")),
            "the context goes through a file"
        );
        assert_eq!(
            terminal.contexts.lock().unwrap()[0].as_deref(),
            Some("context before the prompt")
        );
        assert!(
            specs[1]
                .argv
                .iter()
                .any(|argument| *argument == format!("--resume={run_id}"))
        );
    }

    /// A model, effort or context starting with `-` stays the value of its own option.
    #[test]
    fn launch_option_values_are_never_read_as_options() {
        let mut argv = Vec::new();
        add_launch_options(
            &mut argv,
            Some("--dangerously-skip-permissions"),
            Some("-p"),
        );
        assert_eq!(
            argv,
            ["--model=--dangerously-skip-permissions", "--effort=-p"]
        );
    }

    /// A standing context of 40 KB, as a charge's logbook makes one, stays out of the command
    /// line (Windows refuses one over 32,767 characters, os error 206): the argument names a file
    /// that holds all of it, nobody but the owner may read it, and it is gone with the Run.
    #[test]
    fn a_large_context_reaches_claude_through_a_private_file_not_the_command_line() {
        let big = "- 1700000000 failed: the turn did not end\n".repeat(1000);
        assert!(big.len() > 40_000);
        let mut argv = Vec::new();
        let private = add_context(&mut argv, &["standing".to_owned(), big.clone()], None)
            .unwrap()
            .expect("a context makes a file");
        let length: usize = argv.iter().map(|argument| argument.len() + 1).sum();
        assert!(length < 1024, "{length} characters: {argv:?}");
        assert_eq!(argv[0], "--append-system-prompt-file");
        let path = std::path::PathBuf::from(&argv[1]);
        assert!(path.starts_with(private.path()));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("standing\n\n{big}")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &std::path::Path| {
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777
            };
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(private.path()), 0o700);
        }
        drop(private);
        assert!(!path.exists(), "removed with the Run");
        let mut none = Vec::new();
        assert!(add_context(&mut none, &[], None).unwrap().is_none());
        assert!(none.is_empty());
    }

    /// Her default network is `denied`: no web tool is offered, and the harness says it can be
    /// kept to AI6's tools.
    #[test]
    fn her_default_network_offers_no_web_tool() {
        let mode = AssistantMode::moneypenny();
        assert_eq!(mode.network.policy, "denied");
        let tools = offered_tools(&mode);
        assert!(
            !tools.contains(&"WebFetch") && !tools.contains(&"WebSearch"),
            "{tools:?}"
        );
        let handler = ClaudeHandler::try_from(ClaudeConfig::default()).unwrap();
        assert_eq!(handler.assistant_network().unwrap(), None);
    }

    /// An assistant's harness makes no connection but the model's and its MCP servers': the
    /// nonessential-traffic switch is set, an operator's own value for it wins, and a Run that
    /// is not an assistant keeps Claude Code's default.
    #[test]
    fn an_assistants_harness_turns_off_nonessential_traffic() {
        let mode = AssistantMode::moneypenny();
        let plain = BTreeMap::new();
        let set = harness_environment(&plain, true, Some(&mode));
        assert_eq!(
            set.get(DISABLE_NONESSENTIAL_TRAFFIC_ENV)
                .map(String::as_str),
            Some("1")
        );
        let mut own = BTreeMap::new();
        own.insert(DISABLE_NONESSENTIAL_TRAFFIC_ENV.to_owned(), String::new());
        assert_eq!(
            harness_environment(&own, true, Some(&mode))
                .get(DISABLE_NONESSENTIAL_TRAFFIC_ENV)
                .map(String::as_str),
            Some("")
        );
        assert_eq!(
            harness_environment(&plain, false, None).get(DISABLE_NONESSENTIAL_TRAFFIC_ENV),
            None
        );
        assert_eq!(
            harness_environment(&plain, true, None).get(DISABLE_NONESSENTIAL_TRAFFIC_ENV),
            None
        );
    }

    /// The Run's file holds the context and the assistant mode's file, in that order, and the
    /// command line names one file only.
    #[test]
    fn the_assistants_context_file_joins_the_standing_context_in_one_file() {
        let directory = tempfile::tempdir().unwrap();
        let theirs = directory.path().join("assistant.md");
        std::fs::write(&theirs, "her notes").unwrap();
        let mode = AssistantMode {
            context_file: Some(theirs.to_string_lossy().into_owned()),
            ..AssistantMode::moneypenny()
        };
        let mut argv = Vec::new();
        let private = add_context(&mut argv, &["standing".to_owned()], Some(&mode))
            .unwrap()
            .unwrap();
        assert_eq!(argv.len(), 2, "{argv:?}");
        assert_eq!(
            std::fs::read_to_string(&argv[1]).unwrap(),
            "standing\n\nher notes"
        );
        drop(private);
        let missing = AssistantMode {
            context_file: Some(
                directory
                    .path()
                    .join("gone.md")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ..AssistantMode::moneypenny()
        };
        assert!(add_context(&mut Vec::new(), &[], Some(&missing)).is_err());
    }

    /// A terminal whose Claude Code answers `initialize` as the real one does, with no message
    /// written, and then writes `input`, so a stream is read once the driver waits for it.
    struct ResumeTerminal {
        spec: Arc<Mutex<Option<Spec>>>,
        input: Vec<u8>,
        writes: Arc<Mutex<Vec<u8>>>,
    }

    impl AgentTerminal for ResumeTerminal {
        fn spawn_private(
            &self,
            value: &ai6::guatiao::Value,
        ) -> Result<Object<dyn TerminalRun>, ProviderError> {
            self.spawn(value)
        }

        fn spawn(
            &self,
            value: &ai6::guatiao::Value,
        ) -> Result<Object<dyn TerminalRun>, ProviderError> {
            *self.spec.lock().unwrap() = Some(Spec::from_value(value).map_err(internal)?);
            Ok(
                ResumeTerminalRun::new(self.input.clone(), self.writes.clone(), false)
                    .into_object(),
            )
        }
    }

    /// A terminal whose Claude Code reads `initialize` and never answers it.
    struct MuteTerminal;

    impl AgentTerminal for MuteTerminal {
        fn spawn_private(
            &self,
            value: &ai6::guatiao::Value,
        ) -> Result<Object<dyn TerminalRun>, ProviderError> {
            self.spawn(value)
        }

        fn spawn(
            &self,
            _value: &ai6::guatiao::Value,
        ) -> Result<Object<dyn TerminalRun>, ProviderError> {
            let mut run = ResumeTerminalRun::new(Vec::new(), Arc::default(), false);
            run.mute = true;
            Ok(run.into_object())
        }
    }

    /// A terminal that answers `initialize` and then closes its output.
    struct EofTerminal;

    impl AgentTerminal for EofTerminal {
        fn spawn_private(
            &self,
            value: &ai6::guatiao::Value,
        ) -> Result<Object<dyn TerminalRun>, ProviderError> {
            self.spawn(value)
        }

        fn spawn(
            &self,
            _value: &ai6::guatiao::Value,
        ) -> Result<Object<dyn TerminalRun>, ProviderError> {
            Ok(ResumeTerminalRun::new(Vec::new(), Arc::default(), true).into_object())
        }
    }

    /// Like [`ResumeTerminal`], with the stream held back until `hold` is cleared.
    struct HeldTerminal {
        spec: Arc<Mutex<Option<Spec>>>,
        input: Vec<u8>,
        writes: Arc<Mutex<Vec<u8>>>,
        hold: Arc<AtomicBool>,
    }

    impl AgentTerminal for HeldTerminal {
        fn spawn_private(
            &self,
            value: &ai6::guatiao::Value,
        ) -> Result<Object<dyn TerminalRun>, ProviderError> {
            self.spawn(value)
        }

        fn spawn(
            &self,
            value: &ai6::guatiao::Value,
        ) -> Result<Object<dyn TerminalRun>, ProviderError> {
            *self.spec.lock().unwrap() = Some(Spec::from_value(value).map_err(internal)?);
            let mut run = ResumeTerminalRun::new(self.input.clone(), self.writes.clone(), false);
            run.hold = self.hold.clone();
            Ok(run.into_object())
        }
    }

    struct Script {
        answers: VecDeque<u8>,
        output: VecDeque<u8>,
        released: bool,
    }

    struct ResumeTerminalRun {
        script: Mutex<Script>,
        arrived: Condvar,
        stream: Vec<u8>,
        writes: Arc<Mutex<Vec<u8>>>,
        eof: bool,
        /// While set, the stream is not read: only the answers to what was written.
        hold: Arc<AtomicBool>,
        /// The version Claude Code's answer to `initialize` reports.
        version: Option<String>,
        /// Claude Code never answers `initialize`.
        mute: bool,
    }

    impl ResumeTerminalRun {
        fn new(stream: Vec<u8>, writes: Arc<Mutex<Vec<u8>>>, eof: bool) -> Self {
            Self {
                script: Mutex::new(Script {
                    answers: VecDeque::new(),
                    output: VecDeque::new(),
                    released: false,
                }),
                arrived: Condvar::new(),
                stream,
                writes,
                eof,
                hold: Arc::new(AtomicBool::new(false)),
                version: None,
                mute: false,
            }
        }
    }

    impl TerminalRun for ResumeTerminalRun {
        fn pid(&self) -> i64 {
            7
        }

        fn read(&self, dst: &mut [u8], timeout_ms: i64) -> Result<i64, ProviderError> {
            let mut script = self.script.lock().unwrap();
            let held = |script: &Script| {
                script.answers.is_empty()
                    && (script.output.is_empty() || self.hold.load(Ordering::Acquire))
            };
            if held(&script) {
                // Short waits, so a stream let go of is read at once.
                let wait = Duration::from_millis(timeout_ms.clamp(0, 20) as u64);
                script = self.arrived.wait_timeout(script, wait).unwrap().0;
            }
            if held(&script) {
                return Ok(if self.eof && script.released && script.output.is_empty() {
                    0
                } else {
                    READ_TIMED_OUT
                });
            }
            let from_answers = !script.answers.is_empty();
            let source = if from_answers {
                &mut script.answers
            } else {
                &mut script.output
            };
            let count = dst.len().min(source.len());
            for byte in &mut dst[..count] {
                *byte = source.pop_front().unwrap();
            }
            Ok(count as i64)
        }

        fn write(&self, data: &[u8]) -> Result<(), ProviderError> {
            self.writes.lock().unwrap().extend_from_slice(data);
            if self.mute {
                return Ok(());
            }
            for line in data.split(|byte| *byte == b'\n') {
                let Ok(message) = serde_json::from_slice::<Value>(line) else {
                    continue;
                };
                if message["type"] != "control_request"
                    || message.pointer("/request/subtype") != Some(&json!("initialize"))
                {
                    continue;
                }
                let mut script = self.script.lock().unwrap();
                let answer = json!({"type": "control_response", "response": {
                    "subtype": "success", "request_id": message["request_id"],
                    "response": {"claude_code_version": self.version}}});
                script.answers.extend(format!("{answer}\n").into_bytes());
                if !script.released {
                    script.released = true;
                    script.output.extend(self.stream.iter().copied());
                }
                self.arrived.notify_all();
            }
            Ok(())
        }

        fn resize(&self, _rows: i64, _cols: i64) -> Result<(), ProviderError> {
            Ok(())
        }

        fn kill(&self) -> Result<(), ProviderError> {
            Ok(())
        }

        fn exit_status(&self, _timeout_ms: i64) -> Result<ai6::guatiao::Value, ProviderError> {
            Err(refuse(
                Status::GUATIAO_ERR_INTERNAL,
                "unused in resume test",
            ))
        }
    }

    /// Claude Code, started with the settings of a Run that is not gated, on `terminal`.
    fn open_on(terminal: impl AgentTerminal + 'static, allowed: Option<Allowed>) -> ClaudeRun {
        let config = ClaudeConfig::default();
        open(Opening {
            config: &config,
            terminal: terminal.into_object(),
            flags: Vec::new(),
            cwd: "/work",
            environment: BTreeMap::new(),
            session: SessionStart::Chosen,
            expected_run_id: None,
            restricted: allowed,
            private: None,
            minimum_version: None,
        })
        .unwrap()
    }

    /// The wait for Claude Code's `initialize` answer is the configured one, not a fixed 30 s: a
    /// host whose Claude Code runs several `SessionStart` hooks first needs more, and a test
    /// needs less.
    #[test]
    fn a_claude_code_that_never_answers_initialize_fails_the_start_after_the_configured_wait() {
        let config = ClaudeConfig {
            initialize_wait_ms: 300,
            ..ClaudeConfig::default()
        };
        let started = Instant::now();
        let error = match open(Opening {
            config: &config,
            terminal: MuteTerminal.into_object(),
            flags: Vec::new(),
            cwd: "/work",
            environment: BTreeMap::new(),
            session: SessionStart::Chosen,
            expected_run_id: None,
            restricted: None,
            private: None,
            minimum_version: None,
        }) {
            Ok(_) => panic!("a Claude Code that never answered started"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("did not answer"), "{error}");
        assert!(
            error.contains("300ms"),
            "the configured wait is named: {error}"
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_start_from_a_ledger_that_fails_leaves_no_transcript_behind() {
        let config_dir = tempfile::tempdir().unwrap();
        let ledger = ai6::StartLedger::from_text(&format!("{}\n", [r#"{"format":"coqui-acp-history","version":1,"id":"5f0f6d6e-3f3c-4f1a-8a52-1c1e6f0b9a77","origin":{"harness":"codex"}}"#,
                r#"{"method":"session/prompt","params":{"prompt":[{"type":"text","text":"fix the parser"}]}}"#,
                r#"{"method":"history/turn_end","params":{"stopReason":"end_turn"}}"#,
            ].join("\n"))).unwrap();
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-test".to_owned(),
            initialize_wait_ms: 300,
            ..ClaudeConfig::default()
        })
        .unwrap();
        let mut request = start_request("continue", None);
        request.working_directory = "/work".to_owned();
        request.environment.insert(
            "CLAUDE_CONFIG_DIR".to_owned(),
            config_dir.path().to_string_lossy().into_owned(),
        );
        request.ledger = Some(ledger);
        assert!(handler.start(request, MuteTerminal.into_object()).is_err());
        let mut left = Vec::new();
        for project in std::fs::read_dir(config_dir.path().join("projects"))
            .into_iter()
            .flatten()
            .flatten()
        {
            left.extend(std::fs::read_dir(project.path()).unwrap().flatten());
        }
        assert!(left.is_empty(), "{left:?}");
    }

    /// A Run that reads `input` after its start, restricted to what `allowed` names.
    fn restricted_run(input: Vec<u8>, allowed: Option<Allowed>) -> ClaudeRun {
        open_on(
            ResumeTerminal {
                spec: Arc::new(Mutex::new(None)),
                input,
                writes: Arc::new(Mutex::new(Vec::new())),
            },
            allowed,
        )
    }

    /// A terminal whose Claude Code reports `version` and writes what it is sent to `writes`.
    struct VersionedTerminal {
        version: Option<&'static str>,
        writes: Arc<Mutex<Vec<u8>>>,
    }

    impl AgentTerminal for VersionedTerminal {
        fn spawn_private(
            &self,
            value: &ai6::guatiao::Value,
        ) -> Result<Object<dyn TerminalRun>, ProviderError> {
            self.spawn(value)
        }

        fn spawn(
            &self,
            _value: &ai6::guatiao::Value,
        ) -> Result<Object<dyn TerminalRun>, ProviderError> {
            let mut run = ResumeTerminalRun::new(Vec::new(), self.writes.clone(), false);
            run.version = self.version.map(str::to_owned);
            Ok(run.into_object())
        }
    }

    fn start_request(prompt: &str, minimum: Option<&str>) -> AgentStart {
        let mut environment = BTreeMap::new();
        if let Some(minimum) = minimum {
            environment.insert(
                THEATER_PLUGIN_MIN_VERSION_ENV.to_owned(),
                minimum.to_owned(),
            );
        }
        AgentStart {
            mission_id: "mission-42".parse().unwrap(),
            agent_id: "007".to_owned(),
            prompt: prompt.to_owned(),
            initial_context: Vec::new(),
            working_directory: "/work".to_owned(),
            clearance: "field".to_owned(),
            environment,
            model: None,
            effort: None,
            max_cost_micro_usd: None,
            project_settings: false,
            project_mcp: false,
            answer_only: false,
            assistant: None,
            overlays: Default::default(),
            loadout: Default::default(),
            ledger: None,
        }
    }

    /// A start's outcome and the bytes Claude Code was sent.
    type Started = (
        Result<Object<dyn ai6::AgentSession>, ProviderError>,
        Arc<Mutex<Vec<u8>>>,
    );

    fn start_on(version: Option<&'static str>, request: AgentStart) -> Started {
        let writes = Arc::new(Mutex::new(Vec::new()));
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-test".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let started = handler.start(
            request,
            VersionedTerminal {
                version,
                writes: writes.clone(),
            }
            .into_object(),
        );
        (started, writes)
    }

    /// What Claude Code was sent so far, after giving the driver's writer a moment.
    fn written(writes: &Arc<Mutex<Vec<u8>>>) -> String {
        std::thread::sleep(Duration::from_millis(300));
        String::from_utf8_lossy(&writes.lock().unwrap()).into_owned()
    }

    #[test]
    fn versions_are_compared_by_their_numbers() {
        assert!(older_than("2.1.294", "2.1.295"));
        assert!(older_than("2.0.999", "2.1.295"));
        assert!(older_than("1.9.9", "2.1.295"));
        assert!(!older_than("2.1.295", "2.1.295"));
        assert!(!older_than("2.1.326 (Claude Code)", "2.1.295"));
        assert!(!older_than("2.10.0", "2.9.9"));
        assert!(older_than("not a version", "2.1.295"), "unknown is refused");
    }

    #[test]
    fn a_taken_over_run_on_a_claude_code_below_the_hooks_minimum_is_refused() {
        let (started, writes) = start_on(Some("2.1.294"), start_request("go", Some("2.1.295")));
        let Err(error) = started else {
            panic!("an old Claude Code is refused");
        };
        assert!(error.to_string().contains("2.1.295"), "{error}");
        let written = written(&writes);
        assert!(
            !written.contains("\"type\":\"user\""),
            "nothing was sent: {written}"
        );
        // Its version unknown is as bad: the hook's behaviour on failure is not known.
        let (started, _) = start_on(None, start_request("go", Some("2.1.295")));
        assert!(started.is_err());
        // A new enough one starts, and so does any version when no hook is taking over.
        assert!(
            start_on(Some("2.1.295"), start_request("go", Some("2.1.295")))
                .0
                .is_ok()
        );
        assert!(start_on(Some("1.0.0"), start_request("go", None)).0.is_ok());
    }

    #[test]
    fn an_empty_prompt_sends_nothing_and_a_prompt_is_sent() {
        let (started, writes) = start_on(Some("2.1.326"), start_request("", None));
        let run = started.unwrap();
        assert!(!written(&writes).contains("\"type\":\"user\""));
        run.send_message(AgentMessage {
            text: "now".to_owned(),
        })
        .unwrap();
        // The positive control: a prompt is seen written, so the silence above means nothing was sent.
        let (started, writes) = start_on(Some("2.1.326"), start_request("hello", None));
        started.unwrap();
        let written = written(&writes);
        assert!(
            written.contains("\"type\":\"user\"") && written.contains("hello"),
            "{written}"
        );
    }

    #[test]
    fn resume_uses_the_provider_id_and_stream_json_message() {
        let run_id = RunId::try_new("claude-session-42").unwrap();
        let spec = Arc::new(Mutex::new(None));
        let writes = Arc::new(Mutex::new(Vec::new()));
        let hold = Arc::new(AtomicBool::new(true));
        let terminal = HeldTerminal {
            spec: spec.clone(),
            input:
                b"{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"claude-session-42\"}\n"
                    .to_vec(),
            writes: writes.clone(),
            hold: hold.clone(),
        };
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-test".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let run = handler
            .resume(
                AgentResume {
                    clearance: "field".to_owned(),
                    mission_id: "mission-42".parse().unwrap(),
                    run_id: run_id.clone(),
                    message: Some("continue the same Run".to_owned()),
                    working_directory: "C:\\station\\mission-42".to_owned(),
                    environment: BTreeMap::from([("TOKEN".to_owned(), "fresh".to_owned())]),
                    model: Some("sonnet".to_owned()),
                    effort: Some("high".to_owned()),
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    initial_context: Vec::new(),
                    overlays: Default::default(),
                    loadout: Default::default(),
                },
                terminal.into_object(),
            )
            .unwrap();

        assert_eq!(
            run.session_id().unwrap(),
            None,
            "unknown until Claude reports it"
        );
        hold.store(false, Ordering::Release);
        let event = run.next_event(2_000).unwrap().unwrap();
        assert_eq!(event.kind, "system");
        assert_eq!(run.session_id().unwrap(), Some(run_id.to_string()));

        let spec = spec.lock().unwrap().clone().unwrap();
        assert!(
            spec.argv
                .iter()
                .any(|argument| argument == "--resume=claude-session-42")
        );
        assert!(spec.argv.iter().any(|arg| arg == "--model=sonnet"));
        assert!(spec.argv.iter().any(|arg| arg == "--effort=high"));
        assert_eq!(spec.cwd.as_deref(), Some("C:\\station\\mission-42"));
        assert_eq!(
            spec.env.as_ref().unwrap().get("TOKEN").map(String::as_str),
            Some("fresh")
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline
            && !String::from_utf8_lossy(&writes.lock().unwrap()).contains("\"user\"")
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let written = String::from_utf8(writes.lock().unwrap().clone()).unwrap();
        let message = written
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|message| message["type"] == "user")
            .expect("the message was written");
        assert_eq!(message["type"], "user");
        assert_eq!(
            message["message"]["content"][0]["text"],
            "continue the same Run"
        );
    }

    /// Claude Code's stream as ConPTY renders it on Windows: mode and title sequences first, a
    /// CRLF after each line, the echoed input, and a line longer than the terminal broken
    /// with CRLF and a cursor move.
    #[test]
    fn a_stream_rendered_by_conpty_reads_as_the_lines_claude_wrote() {
        let long = "w".repeat(20_000);
        let assistant = format!(
            "{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"{long}\"}}]}}}}"
        );
        let (head, tail) = assistant.split_at(9_000);
        let mut input =
            b"\x1b[?9001h\x1b[?1004h\x1b[m\x1b]0;C:\\bin\\claude.exe\x07\x1b[?25h\r\n".to_vec();
        input.extend_from_slice(
            b"{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"claude-session-42\"}\r\n",
        );
        input.extend_from_slice(b"{\"type\":\"user\",\"message\":{\"role\":\"user\"}}\r\n");
        input.extend_from_slice(head.as_bytes());
        input.extend_from_slice(b"\r\n\x1b[23;9000H");
        input.extend_from_slice(tail.as_bytes());
        input.extend_from_slice(b"\r\n\x1b[?25l{\"type\":\"result\",\"result\":\"done\"}\r\n");
        let spec = Arc::new(Mutex::new(None));
        let terminal = ResumeTerminal {
            spec: spec.clone(),
            input,
            writes: Arc::new(Mutex::new(Vec::new())),
        };
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-test".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let run = handler
            .resume(
                AgentResume {
                    clearance: "field".to_owned(),
                    mission_id: "mission-42".parse().unwrap(),
                    run_id: RunId::try_new("claude-session-42").unwrap(),
                    message: None,
                    working_directory: "C:\\station\\mission-42".to_owned(),
                    environment: BTreeMap::new(),
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    initial_context: Vec::new(),
                    overlays: Default::default(),
                    loadout: Default::default(),
                },
                terminal.into_object(),
            )
            .unwrap();
        let kinds_and_texts = std::iter::from_fn(|| run.next_event(400).unwrap())
            .map(|event| (event.kind, event.text))
            .collect::<Vec<_>>();
        assert_eq!(
            kinds_and_texts,
            [
                ("system".to_owned(), None),
                ("text".to_owned(), Some(long)),
                ("completed".to_owned(), Some("done".to_owned())),
            ]
        );
        assert_eq!(spec.lock().unwrap().as_ref().unwrap().cols, STREAM_COLS);
    }

    /// An interrupt is one stream-json control request; Claude's answers to it, the idle
    /// `success` Claude Code 2.1.310 sends and an `error`, are consumed, never events.
    #[test]
    fn interrupt_writes_a_control_request_and_consumes_its_response() {
        let mut input =
            b"{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"claude-session-42\"}\n"
                .to_vec();
        input.extend_from_slice(
            b"{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\
              \"request_id\":\"ai6-interrupt-1\",\"response\":{\"still_queued\":[]}}}\n",
        );
        input.extend_from_slice(
            b"{\"type\":\"control_response\",\"response\":{\"subtype\":\"error\",\
              \"request_id\":\"ai6-interrupt-2\",\"error\":\"no turn to interrupt\"}}\n",
        );
        input.extend_from_slice(b"{\"type\":\"result\",\"result\":\"stopped\"}\n");
        let writes = Arc::new(Mutex::new(Vec::new()));
        let terminal = ResumeTerminal {
            spec: Arc::new(Mutex::new(None)),
            input,
            writes: writes.clone(),
        };
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-test".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let run = handler
            .resume(
                AgentResume {
                    clearance: "field".to_owned(),
                    mission_id: "mission-42".parse().unwrap(),
                    run_id: RunId::try_new("claude-session-42").unwrap(),
                    message: None,
                    working_directory: "C:\\station\\mission-42".to_owned(),
                    environment: BTreeMap::new(),
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    initial_context: Vec::new(),
                    overlays: Default::default(),
                    loadout: Default::default(),
                },
                terminal.into_object(),
            )
            .unwrap();

        run.interrupt().unwrap();
        run.interrupt().unwrap();

        // The driver writes on a thread of its own.
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline
            && String::from_utf8_lossy(&writes.lock().unwrap())
                .matches("\"interrupt\"")
                .count()
                < 2
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let written = String::from_utf8(writes.lock().unwrap().clone()).unwrap();
        assert!(!written.contains('\u{3}'), "no ^C byte reaches the stream");
        // The driver numbers its own requests: the shape is the contract, the id is its own.
        let mut requests = written
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|request| request.pointer("/request/subtype") == Some(&json!("interrupt")))
            .collect::<Vec<_>>();
        assert!(requests.iter().all(|request| {
            request["request_id"]
                .as_str()
                .is_some_and(|id| !id.is_empty())
        }));
        for request in &mut requests {
            request.as_object_mut().unwrap().remove("request_id");
        }
        let interrupt = json!({"type": "control_request", "request": { "subtype": "interrupt" }});
        assert_eq!(requests, [interrupt.clone(), interrupt]);
        assert!(written.ends_with('\n'));

        let kinds_and_texts = std::iter::from_fn(|| run.next_event(400).unwrap())
            .map(|event| (event.kind, event.text))
            .collect::<Vec<_>>();
        assert_eq!(
            kinds_and_texts,
            [
                ("system".to_owned(), None),
                ("completed".to_owned(), Some("stopped".to_owned())),
            ]
        );
    }

    /// A resumed Run on a terminal whose Claude Code writes `stream`; the writes are kept.
    fn resumed_on(stream: &str) -> (Object<dyn ai6::AgentSession>, Arc<Mutex<Vec<u8>>>) {
        let writes = Arc::new(Mutex::new(Vec::new()));
        let terminal = ResumeTerminal {
            spec: Arc::new(Mutex::new(None)),
            input: stream.as_bytes().to_vec(),
            writes: writes.clone(),
        };
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-test".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let run = handler
            .resume(
                AgentResume {
                    clearance: "field".to_owned(),
                    mission_id: "mission-42".parse().unwrap(),
                    run_id: RunId::try_new("claude-session-42").unwrap(),
                    message: None,
                    working_directory: "C:\\station\\mission-42".to_owned(),
                    environment: BTreeMap::new(),
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    initial_context: Vec::new(),
                    overlays: Default::default(),
                    loadout: Default::default(),
                },
                terminal.into_object(),
            )
            .unwrap();
        (run, writes)
    }

    /// What the driver wrote as user messages, by text.
    fn written_texts(writes: &Arc<Mutex<Vec<u8>>>) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let written = String::from_utf8(writes.lock().unwrap().clone()).unwrap();
            let texts = written
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter(|value| value["type"] == "user")
                .filter_map(|value| {
                    value
                        .pointer("/message/content/0/text")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .collect::<Vec<_>>();
            if !texts.is_empty() || Instant::now() > deadline {
                return texts;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// `/compact` is a user turn in stream-json input. Claude Code 2.1.326 answers it with
    /// `status: compacting`, a `compact_boundary` that counts the tokens before and after, and a
    /// `result`; the lines here are those it wrote, cut to what the handler reads.
    #[test]
    fn a_compaction_is_a_slash_command_and_its_boundary_counts_the_tokens() {
        let stream = concat!(
            "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"claude-session-42\"}\n",
            "{\"type\":\"system\",\"subtype\":\"status\",\"status\":\"compacting\",\"session_id\":\"claude-session-42\"}\n",
            "{\"type\":\"system\",\"subtype\":\"status\",\"status\":null,\"compact_result\":\"success\",\"session_id\":\"claude-session-42\"}\n",
            "{\"type\":\"system\",\"subtype\":\"compact_boundary\",\"session_id\":\"claude-session-42\",\"compact_metadata\":{\"trigger\":\"manual\",\"pre_tokens\":23879,\"post_tokens\":2830,\"cumulative_dropped_tokens\":21049}}\n",
            "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"num_turns\":0,\"session_id\":\"claude-session-42\"}\n",
        );
        let (run, writes) = resumed_on(stream);
        run.send_message(AgentMessage {
            text: SessionCommand::Compact {
                focus: Some("keep the\nfruit words".to_owned()),
            }
            .encode(),
        })
        .unwrap();
        assert_eq!(
            written_texts(&writes),
            ["/compact keep the fruit words".to_owned()]
        );
        let events = std::iter::from_fn(|| run.next_event(400).unwrap()).collect::<Vec<_>>();
        let kinds = events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>();
        assert_eq!(
            kinds,
            ["system", "system", "system", "compacted", "completed"]
        );
        let change = SessionChange::of(&events[3]).unwrap();
        assert_eq!(change.trigger.as_deref(), Some("manual"));
        assert_eq!(
            (change.tokens_before, change.tokens_after),
            (Some(23879), Some(2830))
        );
    }

    /// A compaction Claude Code could not make is a `compact_result: failed` status, and its
    /// `result` is still a success: the event is what tells the Station nothing changed.
    #[test]
    fn a_failed_compaction_is_reported_and_the_turn_still_ends() {
        let stream = concat!(
            "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"claude-session-42\"}\n",
            "{\"type\":\"system\",\"subtype\":\"status\",\"status\":null,\"compact_result\":\"failed\",\"compact_error\":\"Not enough messages to compact.\"}\n",
            "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"num_turns\":0}\n",
        );
        let (run, _writes) = resumed_on(stream);
        run.send_message(AgentMessage {
            text: SessionCommand::Compact { focus: None }.encode(),
        })
        .unwrap();
        let events = std::iter::from_fn(|| run.next_event(400).unwrap()).collect::<Vec<_>>();
        let failed = events
            .iter()
            .find(|event| event.kind == ai6::COMPACT_FAILED_EVENT)
            .expect("the failure is an event");
        assert_eq!(
            failed.text.as_deref(),
            Some("Not enough messages to compact.")
        );
        assert_eq!(events.last().unwrap().kind, "completed");
    }

    /// `/clear` keeps the process and gives the conversation a new session id, which `session_id`
    /// then answers. The line order is Claude Code 2.1.326's.
    #[test]
    fn a_clear_keeps_the_run_and_takes_the_new_session_id() {
        let stream = concat!(
            "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"claude-session-42\"}\n",
            "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"session_id\":\"claude-session-42\"}\n",
            "{\"type\":\"conversation_reset\",\"new_conversation_id\":\"conv-9\",\"trigger\":\"clear\",\"session_id\":\"claude-session-42\"}\n",
            "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"claude-session-43\"}\n",
            "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"num_turns\":0,\"session_id\":\"claude-session-43\"}\n",
        );
        let writes = Arc::new(Mutex::new(Vec::new()));
        let terminal = ResumeTerminal {
            spec: Arc::new(Mutex::new(None)),
            input: stream.as_bytes().to_vec(),
            writes: writes.clone(),
        };
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-test".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let run = handler
            .start(
                AgentStart {
                    mission_id: "mission-42".parse().unwrap(),
                    agent_id: "007".to_owned(),
                    prompt: "first".to_owned(),
                    initial_context: Vec::new(),
                    working_directory: "C:\\station\\mission-42".to_owned(),
                    clearance: "field".to_owned(),
                    environment: BTreeMap::new(),
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    overlays: Default::default(),
                    loadout: Default::default(),
                    ledger: None,
                },
                terminal.into_object(),
            )
            .unwrap();
        run.send_message(AgentMessage {
            text: SessionCommand::Clear.encode(),
        })
        .unwrap();
        assert!(written_texts(&writes).contains(&"first".to_owned()));
        let events = std::iter::from_fn(|| run.next_event(400).unwrap()).collect::<Vec<_>>();
        let kinds = events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>();
        assert_eq!(
            kinds,
            ["system", "completed", "cleared", "system", "completed"]
        );
        assert_eq!(
            SessionChange::of(&events[2]).unwrap().trigger.as_deref(),
            Some("clear")
        );
        assert_eq!(
            run.session_id().unwrap().as_deref(),
            Some("claude-session-43")
        );
    }

    /// A resumed Run clears too: the new session id, which Claude Code reports after the reset the
    /// Station asked for, is the one the Run holds from then on, and no line of it is refused.
    #[test]
    fn a_resumed_run_clears_and_takes_the_new_session_id() {
        let stream = concat!(
            "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"claude-session-42\"}\n",
            "{\"type\":\"conversation_reset\",\"new_conversation_id\":\"conv-9\",\"trigger\":\"clear\",\"session_id\":\"claude-session-42\"}\n",
            "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"claude-session-43\"}\n",
            "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"num_turns\":0,\"session_id\":\"claude-session-43\"}\n",
        );
        let (run, writes) = resumed_on(stream);
        run.send_message(AgentMessage {
            text: SessionCommand::Clear.encode(),
        })
        .unwrap();
        assert_eq!(written_texts(&writes), ["/clear".to_owned()]);
        let events = std::iter::from_fn(|| run.next_event(400).unwrap()).collect::<Vec<_>>();
        let kinds = events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>();
        assert_eq!(
            kinds,
            ["system", "cleared", "system", "completed"],
            "{events:?}"
        );
        assert_eq!(
            run.session_id().unwrap().as_deref(),
            Some("claude-session-43")
        );
    }

    /// A session id that differs with no clear asked for is still the wrong Run.
    #[test]
    fn another_session_without_a_clear_is_still_refused() {
        let stream =
            "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"claude-session-99\"}\n";
        let (run, _writes) = resumed_on(stream);
        let error = loop {
            match run.next_event(400) {
                Err(error) => break error,
                Ok(Some(_)) => {}
                Ok(None) => panic!("the wrong Run was not refused"),
            }
        };
        assert!(error.to_string().contains("different Run"), "{error}");
    }

    #[test]
    fn a_command_form_that_is_not_a_command_is_refused_not_sent() {
        let (run, writes) = resumed_on("");
        let refused = run
            .send_message(AgentMessage {
                text: format!("{}{{\"command\":\"reboot\"}}", ai6::SESSION_COMMAND_PREFIX),
            })
            .unwrap_err();
        assert!(refused.to_string().contains("session command"), "{refused}");
        assert!(written_texts_now(&writes).is_empty());
    }

    fn written_texts_now(writes: &Arc<Mutex<Vec<u8>>>) -> Vec<String> {
        let written = String::from_utf8(writes.lock().unwrap().clone()).unwrap();
        written
            .lines()
            .filter(|line| line.contains("\"user\""))
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn the_handler_says_it_compacts_and_clears() {
        let handler = ClaudeHandler::try_from(ClaudeConfig::default()).unwrap();
        let commands = handler.session_commands().unwrap();
        assert!(commands.compact && commands.clear);
    }

    #[test]
    fn a_restricted_run_that_calls_a_tool_is_ended() {
        let call = |tool: &str| {
            format!(
                "{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"tool_use\",\
                 \"name\":\"{tool}\"}}]}}}}\n"
            )
        };
        for (answer_only, assistant, tool, ends) in [
            (true, None, "Bash", true),
            (true, None, "mcp__moneypenny__board", true),
            (
                false,
                Some(AssistantMode::moneypenny()),
                "mcp__moneypenny__board",
                false,
            ),
            (
                false,
                Some(AssistantMode::moneypenny()),
                "mcp__other__read",
                true,
            ),
            (false, None, "Bash", false),
        ] {
            let mut input =
                b"{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s-1\"}\n".to_vec();
            input.extend_from_slice(call(tool).as_bytes());
            input.extend_from_slice(b"{\"type\":\"result\",\"result\":\"done\"}\n");
            let handler = ClaudeHandler::try_from(ClaudeConfig {
                executable: "claude-test".to_owned(),
                ..ClaudeConfig::default()
            })
            .unwrap();
            let run = handler
                .resume(
                    AgentResume {
                        clearance: "desk".to_owned(),
                        mission_id: "mission-42".parse().unwrap(),
                        run_id: RunId::try_new("s-1").unwrap(),
                        message: None,
                        working_directory: "C:\\station\\mission-42".to_owned(),
                        environment: assistant_environment(),
                        model: None,
                        effort: None,
                        max_cost_micro_usd: None,
                        project_settings: false,
                        project_mcp: false,
                        answer_only,
                        assistant,
                        initial_context: Vec::new(),
                        overlays: Default::default(),
                        loadout: Default::default(),
                    },
                    ResumeTerminal {
                        spec: Arc::new(Mutex::new(None)),
                        input,
                        writes: Arc::new(Mutex::new(Vec::new())),
                    }
                    .into_object(),
                )
                .unwrap();
            let kinds = std::iter::from_fn(|| run.next_event(400).unwrap())
                .map(|event| (event.kind, event.text))
                .collect::<Vec<_>>();
            if ends {
                assert_eq!(kinds.len(), 2, "{tool}: {kinds:?}");
                assert_eq!(kinds[1].0, "failed");
                let reason = kinds[1].1.as_deref().unwrap();
                assert!(reason.contains(tool), "{reason}");
            } else {
                assert_eq!(
                    kinds.last().map(|(kind, _)| kind.as_str()),
                    Some("completed"),
                    "{tool}: {kinds:?}"
                );
            }
        }
    }

    #[test]
    fn resume_rejects_a_different_run_reported_by_claude() {
        let terminal = ResumeTerminal {
            spec: Arc::new(Mutex::new(None)),
            input: b"{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"different-run\"}\n"
                .to_vec(),
            writes: Arc::new(Mutex::new(Vec::new())),
        };
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-test".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let run = handler
            .resume(
                AgentResume {
                    clearance: "field".to_owned(),
                    mission_id: "mission-42".parse().unwrap(),
                    run_id: RunId::try_new("claude-session-42").unwrap(),
                    message: None,
                    working_directory: "C:\\station\\mission-42".to_owned(),
                    environment: BTreeMap::new(),
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    initial_context: Vec::new(),
                    overlays: Default::default(),
                    loadout: Default::default(),
                },
                terminal.into_object(),
            )
            .unwrap();
        let error = match run.next_event(400) {
            Ok(event) => panic!("a different provider ID was read as {event:?}"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("different Run"), "{error}");
        assert_eq!(run.session_id().unwrap().as_deref(), Some("different-run"));
    }

    /// Claude Code with stream-json input writes nothing until it has read a message, so a
    /// resume that waited for its output before sending one would never see any.
    #[test]
    fn resume_sends_its_message_at_once_to_a_harness_silent_until_it_reads_input() {
        let terminal = ProcessTerminal::new();
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-silent-fixture".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let resumed = handler
            .resume(
                AgentResume {
                    clearance: "field".to_owned(),
                    mission_id: "mission-silent".parse().unwrap(),
                    run_id: RunId::try_new("claude-silent-run").unwrap(),
                    message: Some("are you there?".to_owned()),
                    working_directory: std::env::current_dir()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    environment: BTreeMap::from([(
                        "CLAUDE_FIXTURE_RUN_ID".to_owned(),
                        "claude-silent-run".to_owned(),
                    )]),
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    initial_context: Vec::new(),
                    overlays: Default::default(),
                    loadout: Default::default(),
                },
                terminal.into_object(),
            )
            .unwrap();
        // Completing at all shows it sent the message before waiting for output.
        let events = read_to_completion(&resumed);
        assert!(events.iter().any(|event| {
            event.kind == "completed" && event.text.as_deref() == Some("are you there?")
        }));
        assert_eq!(
            resumed.session_id().unwrap().as_deref(),
            Some("claude-silent-run")
        );
        resumed.close().unwrap();
    }

    #[test]
    fn a_message_with_images_reaches_claude_as_image_blocks_before_its_text() {
        let message = ai6::MessageContent {
            text: "What is wrong here?".to_owned(),
            images: vec![ai6::MessageImage {
                media_type: "image/png".to_owned(),
                data: "iVBORw0KGgo=".to_owned(),
            }],
        }
        .encode();
        assert_eq!(
            user_input(&message),
            serde_json::json!({
                "type": "user",
                "message": {
                    "role": "user",
                    "content": [
                        {"type": "image", "source": {"type": "base64",
                            "media_type": "image/png", "data": "iVBORw0KGgo="}},
                        {"type": "text", "text": "What is wrong here?"}
                    ]
                }
            })
        );
        assert_eq!(
            ClaudeHandler::try_from(ClaudeConfig::default())
                .unwrap()
                .image_input()
                .unwrap(),
            None
        );
    }

    #[test]
    fn input_fixture_keeps_the_provider_stream_json_message_shape() {
        let encoded = user_input("continue the Mission");
        assert_eq!(
            encoded,
            serde_json::json!({
                "type": "user",
                "message": {
                    "role": "user",
                    "content": [{ "type": "text", "text": "continue the Mission" }]
                }
            })
        );
    }

    #[test]
    fn result_fixture_maps_to_a_completed_event() {
        let value = serde_json::json!({
            "type": "result",
            "session_id": "claude-session-7",
            "result": "Mission work finished"
        });
        let event = decode_event(&value, br#"{"type":"result"}"#.to_vec()).unwrap();
        assert_eq!(event.kind, "completed");
        assert_eq!(event.text.as_deref(), Some("Mission work finished"));
        assert_eq!(value["session_id"], "claude-session-7");
    }

    #[test]
    fn a_rejected_rate_limit_event_becomes_a_limit_with_its_reset_time() {
        let value = json!({
            "type": "rate_limit_event",
            "session_id": "claude-session-7",
            "rate_limit_info": {
                "status": "rejected",
                "resetsAt": 1_790_000_000,
                "rateLimitType": "five_hour"
            }
        });
        let event = decode_event(&value, b"{}".to_vec()).unwrap();
        assert_eq!(event.kind, LIMIT_EVENT);
        let limit = event.limit.expect("a limit");
        assert_eq!(limit.resets_at, Some(1_790_000_000));
        assert_eq!(limit.bucket.as_deref(), Some("five_hour"));
        assert_eq!(limit.kind, Some(LimitKind::UsageQuota));
        assert_eq!(limit.continuable, Some(true));
        assert!(limit.can_continue());
    }

    #[test]
    fn a_limit_carries_the_kind_claude_code_names_or_its_words_say() {
        let overage = json!({
            "type": "rate_limit_event",
            "rate_limit_info": { "status": "rejected", "rateLimitType": "overage" }
        });
        let limit = decode_event(&overage, b"{}".to_vec())
            .unwrap()
            .limit
            .unwrap();
        assert_eq!(limit.kind, Some(LimitKind::Credit));
        assert_eq!(limit.continuable, Some(true));

        let result = |text: &str, status: Option<i64>| {
            let mut value = json!({ "type": "result", "is_error": true, "result": text });
            if let Some(status) = status {
                value["api_error_status"] = json!(status);
            }
            decode_event(&value, b"{}".to_vec()).unwrap().limit.unwrap()
        };
        let quota = result("Claude AI usage limit reached|1790000000", None);
        assert_eq!(quota.kind, Some(LimitKind::UsageQuota));
        assert_eq!(quota.continuable, Some(true));
        assert_eq!(quota.resets_at, Some(1_790_000_000));
        let rate = result("API Error: Request rejected (429)", Some(429));
        assert_eq!(rate.kind, Some(LimitKind::RateLimit));
        assert!(rate.can_continue());
        let window = result(
            "API Error: 429 prompt is too long for the context window",
            Some(429),
        );
        assert_eq!(window.kind, Some(LimitKind::ContextWindow));
        assert_eq!(window.continuable, Some(false));
        assert!(!window.can_continue());
    }

    #[test]
    fn every_rate_limit_event_reports_its_window_as_quota() {
        let rejected = json!({
            "type": "rate_limit_event",
            "session_id": "claude-session-7",
            "rate_limit_info": {
                "status": "rejected",
                "resetsAt": 1_790_000_000,
                "rateLimitType": "five_hour"
            }
        });
        let rejected = quota_of(&rejected);
        assert_eq!(rejected[0].id, "five_hour");
        assert_eq!(UsageReport::fraction_permille(&rejected[0]), None);
        assert_eq!(rejected[0].status, BucketStatus::Exhausted);
        assert_eq!(
            rejected[0].refill,
            Refill::FixedWindow {
                length: None,
                resets_at: Some(1_790_000_000)
            }
        );
        let warning = json!({
            "type": "rate_limit_event",
            "rate_limit_info": { "status": "allowed_warning", "resetsAt": 1_790_000_000 }
        });
        let quota = quota_of(&warning);
        assert_eq!(quota[0].id, "unknown");
        assert_eq!(quota[0].status, BucketStatus::Warning);
        // `utilization` is in the SDK's published SDKRateLimitInfo type; only a fraction is
        // taken, since its scale is not documented there.
        let measured = json!({
            "type": "rate_limit_event",
            "rate_limit_info": {
                "status": "allowed",
                "rateLimitType": "seven_day",
                "utilization": 0.25
            }
        });
        assert_eq!(
            UsageReport::fraction_permille(&quota_of(&measured)[0]),
            Some(250)
        );
        let percent = json!({
            "type": "rate_limit_event",
            "rate_limit_info": { "status": "allowed", "utilization": 25 }
        });
        assert_eq!(UsageReport::fraction_permille(&quota_of(&percent)[0]), None);
        let result = json!({ "type": "result", "result": "done" });
        assert!(quota_of(&result).is_empty());
    }

    fn quota_of(value: &Value) -> Vec<Bucket> {
        decode_event(value, b"{}".to_vec())
            .unwrap()
            .report
            .map(|report| report.buckets)
            .unwrap_or_default()
    }

    fn spend_of(value: &Value) -> Option<Spend> {
        decode_event(value, b"{}".to_vec())?.report?.spend
    }

    #[test]
    fn an_allowed_rate_limit_event_is_not_a_limit() {
        let value = json!({
            "type": "rate_limit_event",
            "rate_limit_info": { "status": "allowed_warning", "resetsAt": 1_790_000_000 }
        });
        let event = decode_event(&value, b"{}".to_vec()).unwrap();
        assert_eq!(event.kind, "rate_limit_event");
        assert_eq!(event.limit, None);
    }

    #[test]
    fn a_usage_limit_result_carries_the_reset_time_after_the_pipe() {
        for (reset, expected) in [
            ("1790000000", 1_790_000_000),
            ("1790000000000", 1_790_000_000),
        ] {
            let value = json!({
                "type": "result",
                "is_error": true,
                "result": format!("Claude AI usage limit reached|{reset}")
            });
            let event = decode_event(&value, b"{}".to_vec()).unwrap();
            assert_eq!(
                event.kind, LIMIT_EVENT,
                "not completed: the Run did not finish"
            );
            assert_eq!(event.limit.unwrap().resets_at, Some(expected));
            assert!(event.text.unwrap().contains("usage limit reached"));
        }
    }

    #[test]
    fn a_limit_without_a_parsable_reset_time_still_parks_the_run() {
        let value = json!({
            "type": "result",
            "is_error": true,
            "result": "5-hour limit reached \u{2219} resets 3pm"
        });
        let limit = decode_event(&value, b"{}".to_vec()).unwrap().limit.unwrap();
        assert_eq!(limit.resets_at, None);
        assert_eq!(limit.bucket.as_deref(), Some("five_hour"));
    }

    /// As Claude Code 2.1.316 reports a 429 from a LiteLLM gateway, past its retries.
    #[test]
    fn a_gateway_refusing_for_quota_is_a_limit_with_no_reset_time() {
        let (limit, text) = decode_limit(&serde_json::json!({
            "type": "result",
            "subtype": "success",
            "is_error": true,
            "api_error_status": 429,
            "terminal_reason": "api_error",
            "result": "API Error: Request rejected (429) · litellm.RateLimitError: GeminiException \
                       - quota exceeded. Received Model Group=gemini-free",
        }))
        .expect("a limit");
        assert_eq!(limit.resets_at, None);
        assert_eq!(limit.retry_after, None);
        assert!(text.unwrap().contains("Request rejected (429)"));
        assert!(
            decode_limit(&serde_json::json!({
                "type": "result",
                "is_error": true,
                "api_error_status": 500,
                "result": "API Error: 500 upstream",
            }))
            .is_none(),
            "another status is no limit"
        );
    }

    /// Claude Code reports each retry of a gateway's refusal as `system`/`api_retry`; a token-cap
    /// refusal ends the turn at the first one, and a transient error is left to its retries.
    #[test]
    fn a_token_cap_refusal_in_a_retry_fails_the_turn_once_with_the_gateways_words() {
        let words = "400 Request rejected: Current cap is 300000 tokens";
        let capped = json!({
            "type": "system",
            "subtype": "api_retry",
            "attempt": 10,
            "max_retries": 300,
            "error_status": 400,
            "error": words,
        });
        let event = decode_event(&capped, b"{}".to_vec()).unwrap();
        assert_eq!(event.kind, "failed");
        assert_eq!(event.text.as_deref(), Some(words));

        let transient = json!({
            "type": "system",
            "subtype": "api_retry",
            "attempt": 1,
            "max_retries": 300,
            "error_status": 529,
            "error": "overloaded",
        });
        assert_eq!(
            decode_event(&transient, b"{}".to_vec()).unwrap().kind,
            "system"
        );
    }

    #[test]
    fn an_ordinary_error_result_is_not_mistaken_for_a_limit() {
        let value = json!({
            "type": "result",
            "is_error": true,
            "result": "Tool call failed"
        });
        let event = decode_event(&value, b"{}".to_vec()).unwrap();
        assert_eq!(event.kind, "failed");
        assert_eq!(event.text.as_deref(), Some("Tool call failed"));
        assert_eq!(event.limit, None);
    }

    /// As Claude Code 2.1.316 writes them. One that never logged in reaches no model and still
    /// says `success`; an interrupted turn has no `result` at all, only `errors`.
    #[test]
    fn a_result_reporting_an_error_does_not_complete_the_turn() {
        let not_logged_in = json!({
            "type": "result",
            "subtype": "success",
            "is_error": true,
            "result": "Not logged in \u{b7} Please run /login",
            "stop_reason": "stop_sequence",
            "terminal_reason": "api_error",
            "session_id": "c75d9e6e-f5fe-45d2-b05d-f2c88f0d132b",
            "total_cost_usd": 0,
        });
        let event = decode_event(&not_logged_in, b"{}".to_vec()).unwrap();
        assert_eq!(event.kind, "failed");
        assert_eq!(
            event.text.as_deref(),
            Some("Not logged in \u{b7} Please run /login")
        );

        let interrupted = json!({
            "type": "result",
            "subtype": "error_during_execution",
            "is_error": true,
            "result": null,
            "errors": ["[ede_diagnostic] result_type=user last_content_type=n/a stop_reason=null"],
            "terminal_reason": "aborted_streaming",
            "stop_reason": null,
            "session_id": "b46e80da-b2eb-4336-b717-a18df95b965b",
        });
        let event = decode_event(&interrupted, b"{}".to_vec()).unwrap();
        assert_eq!(event.kind, "failed");
        assert!(event.text.unwrap().contains("ede_diagnostic"));

        let done =
            json!({"type": "result", "subtype": "success", "is_error": false, "result": "ok"});
        assert_eq!(
            decode_event(&done, b"{}".to_vec()).unwrap().kind,
            "completed"
        );
    }

    /// A harness that exits while its terminal keeps the output open (ConPTY) ends the Run
    /// with one `failed` event naming its exit code and quoting what it wrote last.
    #[test]
    fn a_harness_that_exits_early_fails_the_run_with_its_status_and_last_output() {
        let terminal = ProcessTerminal::kept_open();
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-exit-fixture".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let run = handler
            .start(
                AgentStart {
                    mission_id: "mission-exit".parse().unwrap(),
                    agent_id: "007".to_owned(),
                    prompt: "hello".to_owned(),
                    initial_context: Vec::new(),
                    working_directory: std::env::current_dir()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    clearance: "field".to_owned(),
                    environment: BTreeMap::from([(
                        "CLAUDE_FIXTURE_EXIT".to_owned(),
                        "3".to_owned(),
                    )]),
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    overlays: Default::default(),
                    loadout: Default::default(),
                    ledger: None,
                },
                terminal.into_object(),
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let failed = loop {
            assert!(Instant::now() < deadline, "the exit was never noticed");
            if let Some(event) = run.next_event(100).unwrap()
                && event.kind == "failed"
            {
                break event;
            }
        };
        let reason = failed.text.unwrap();
        assert!(reason.contains("exited with code 3"), "{reason}");
        assert!(
            reason.contains("Error: the stored login has expired"),
            "{reason}"
        );
        assert_eq!(run.next_event(100).unwrap(), None, "reported once");
        run.close().unwrap();
    }

    #[test]
    fn terminal_eof_emits_one_failed_event_instead_of_polling_forever() {
        let run = open_on(EofTerminal, None);

        let event = run.next_event(2_000).unwrap().unwrap();
        assert_eq!(event.kind, "failed");
        assert_eq!(run.next_event(100).unwrap(), None);
    }

    #[test]
    fn cable_mcp_config_uses_environment_placeholders_for_auth() {
        let environment = BTreeMap::from([
            (
                "AI6_CABLE_MCP_URL".to_owned(),
                "http://127.0.0.1:43210/mcp".to_owned(),
            ),
            (
                "AI6_CABLE_MCP_TOKEN".to_owned(),
                "run-secret-token".to_owned(),
            ),
        ]);
        let mut argv = vec!["claude".to_owned()];

        add_mcp(&mut argv, &environment);

        let position = |flag: &str| argv.iter().position(|argument| argument == flag).unwrap();
        let config = &argv[position("--mcp-config") + 1];
        assert!(config.contains("${AI6_CABLE_MCP_URL}"));
        assert!(config.contains("${AI6_CABLE_MCP_TOKEN}"));
        assert!(!config.contains("run-secret-token"));
    }

    #[test]
    fn the_theater_tools_get_the_clients_timeout_the_station_names() {
        let mut environment = BTreeMap::from([
            ("AI6_THEATER_MCP_URL".to_owned(), "http://b/mcp".to_owned()),
            ("AI6_THEATER_MCP_TOKEN".to_owned(), "b".to_owned()),
            (
                "AI6_THEATER_MCP_TIMEOUT_MS".to_owned(),
                "3630000".to_owned(),
            ),
        ]);
        let harness = harness_environment(&environment, false, None);
        assert_eq!(harness["MCP_TOOL_TIMEOUT"], "3630000");
        environment.insert("MCP_TOOL_TIMEOUT".to_owned(), "5000".to_owned());
        assert_eq!(
            harness_environment(&environment, false, None)["MCP_TOOL_TIMEOUT"],
            "5000",
            "the Agent's own setting stands"
        );
    }

    #[test]
    fn no_theater_tools_leave_the_clients_timeout_alone() {
        let cables = BTreeMap::from([
            ("AI6_CABLE_MCP_URL".to_owned(), "http://a/mcp".to_owned()),
            ("AI6_CABLE_MCP_TOKEN".to_owned(), "a".to_owned()),
        ]);
        assert!(!harness_environment(&cables, false, None).contains_key("MCP_TOOL_TIMEOUT"));
        let stray = BTreeMap::from([("AI6_THEATER_MCP_TIMEOUT_MS".to_owned(), "1".to_owned())]);
        assert!(!harness_environment(&stray, false, None).contains_key("MCP_TOOL_TIMEOUT"));
    }

    #[test]
    fn a_run_with_both_servers_allows_exactly_their_tools() {
        let environment = BTreeMap::from([
            ("AI6_CABLE_MCP_URL".to_owned(), "http://a/mcp".to_owned()),
            ("AI6_CABLE_MCP_TOKEN".to_owned(), "a".to_owned()),
            ("AI6_THEATER_MCP_URL".to_owned(), "http://b/mcp".to_owned()),
            ("AI6_THEATER_MCP_TOKEN".to_owned(), "b".to_owned()),
        ]);
        let mut argv = vec!["claude".to_owned()];
        add_field_tools(&mut argv, &environment, &ClaudeSettings::default(), true);
        let allowed = argv
            .iter()
            .position(|argument| argument == "--allowedTools")
            .unwrap();
        // Under dontAsk a tool no rule allows is denied, and an MCP tool is no exception. No
        // other server is named, so another server's tools stay denied.
        let rules: Vec<&str> = argv[allowed + 1].split(',').collect();
        assert_eq!(&rules[..2], ["mcp__ai6-cables", "mcp__ai6-theater"]);
        assert_eq!(
            rules
                .iter()
                .filter(|rule| rule.starts_with("mcp__"))
                .count(),
            2
        );
        assert_eq!(
            argv.iter()
                .filter(|argument| *argument == "--allowedTools")
                .count(),
            1
        );
    }

    #[test]
    fn a_run_without_ai6_servers_allows_no_server() {
        let mut argv = vec!["claude".to_owned()];
        add_mcp(&mut argv, &BTreeMap::new());
        assert_eq!(argv, ["claude"]);
        add_field_tools(
            &mut argv,
            &BTreeMap::new(),
            &ClaudeSettings::default(),
            true,
        );
        assert!(!argv.iter().any(|argument| argument.contains("mcp__")));
    }

    #[test]
    fn a_trial_denies_web_tools_whatever_the_agent_allows() {
        let environment = BTreeMap::from([(TRIAL_MAX_TURNS_ENV.to_owned(), "2".to_owned())]);
        let settings = ClaudeSettings {
            allowed_tools: vec![
                "WebFetch".to_owned(),
                "WebSearch(domain:example.test)".to_owned(),
            ],
            denied_tools: Vec::new(),
        };
        let mut argv = vec!["claude".to_owned()];
        add_field_tools(&mut argv, &environment, &settings, true);
        let after = |flag: &str| {
            let at = argv.iter().position(|argument| argument == flag).unwrap();
            argv[at + 1]
                .split(',')
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        for tool in TRIAL_DENIED {
            assert!(after("--disallowedTools").iter().any(|name| name == tool));
            assert!(!after("--tools").iter().any(|name| name == tool));
        }
        assert!(
            !after("--allowedTools")
                .iter()
                .any(|rule| rule.starts_with("Web"))
        );
        let harness = harness_environment(&environment, false, None);
        assert_eq!(
            harness.get(DISABLE_WEB_FETCH_ENV).map(String::as_str),
            Some("1")
        );
        let plain = harness_environment(&BTreeMap::new(), false, None);
        assert_eq!(plain.get(DISABLE_WEB_FETCH_ENV), None);
    }

    #[test]
    fn remote_hands_turns_off_claudes_own_tools_and_adds_the_theater_server() {
        let environment = BTreeMap::from([
            (
                "AI6_THEATER_MCP_URL".to_owned(),
                "http://127.0.0.1:43211/mcp".to_owned(),
            ),
            (
                "AI6_THEATER_MCP_TOKEN".to_owned(),
                "theater-secret-token".to_owned(),
            ),
        ]);
        let mut argv = vec!["claude".to_owned()];
        let settings = ClaudeSettings {
            allowed_tools: vec!["Bash".to_owned(), "Edit(/src/**)".to_owned()],
            denied_tools: Vec::new(),
        };

        add_field_tools(&mut argv, &environment, &settings, true);
        add_mcp(&mut argv, &environment);

        let position = |flag: &str| argv.iter().position(|argument| argument == flag).unwrap();
        let disallowed = &argv[position("--disallowedTools") + 1];
        for tool in ["Bash", "Edit", "Write", "Read", "Grep"] {
            assert!(disallowed.split(',').any(|name| name == tool), "{tool}");
        }
        let offered = &argv[position("--tools") + 1];
        for tool in OWN_TOOLS {
            assert!(!offered.split(',').any(|name| name == tool), "{offered}");
        }
        // A setting's rule goes on the list, and the deny rule beats it.
        let allowed = &argv[position("--allowedTools") + 1];
        assert_eq!(
            allowed,
            "mcp__ai6-theater,TodoWrite,TaskCreate,TaskGet,TaskList,TaskUpdate,Bash,Edit(/src/**)"
        );
        let config = &argv[position("--mcp-config") + 1];
        assert!(config.contains("ai6-theater") && !config.contains("ai6-cables"));
        assert!(config.contains("${AI6_THEATER_MCP_TOKEN}"));
        assert!(
            !argv
                .iter()
                .any(|argument| argument.contains("theater-secret-token"))
        );
        // A variadic flag is closed by the next flag, so no value runs on into another.
        assert!(position("--tools") < position("--permission-mode"));
        assert!(position("--disallowedTools") < position("--allowedTools"));
        assert!(position("--allowedTools") < position("--mcp-config"));
    }

    #[test]
    fn a_taken_over_run_keeps_its_shell_for_the_hook_and_loads_the_stations_plugin() {
        let environment = BTreeMap::from([
            ("AI6_THEATER_MCP_URL".to_owned(), "http://b/mcp".to_owned()),
            ("AI6_THEATER_MCP_TOKEN".to_owned(), "b".to_owned()),
            (
                "AI6_THEATER_PLUGIN_DIR".to_owned(),
                "/run/ai6/plugin".to_owned(),
            ),
        ]);
        let mut argv = Vec::new();
        add_field_tools(&mut argv, &environment, &ClaudeSettings::default(), true);
        add_mcp(&mut argv, &environment);
        let (offered, denied, allowed) = field_flags(&argv);
        let names = |list: &str| list.split(',').map(str::to_owned).collect::<Vec<_>>();
        for shell in ["Bash", "PowerShell"] {
            assert!(names(&offered).contains(&shell.to_owned()), "{offered}");
            assert!(!names(&denied).contains(&shell.to_owned()), "{denied}");
        }
        for file in ["Edit", "Write", "NotebookEdit", "Read", "Glob", "Grep"] {
            assert!(!names(&offered).contains(&file.to_owned()), "{offered}");
            assert!(names(&denied).contains(&file.to_owned()), "{denied}");
        }
        assert!(names(&allowed).contains(&"Bash".to_owned()), "{allowed}");
        assert!(
            argv.iter()
                .any(|argument| argument == "--plugin-dir=/run/ai6/plugin"),
            "{argv:?}"
        );
        // Without the plugin, the shell stays off: nothing would turn it to the Theater.
        let mut argv = Vec::new();
        let mut plain = environment.clone();
        plain.remove("AI6_THEATER_PLUGIN_DIR");
        add_field_tools(&mut argv, &plain, &ClaudeSettings::default(), true);
        add_mcp(&mut argv, &plain);
        let (offered, denied, _) = field_flags(&argv);
        assert!(!names(&offered).contains(&"Bash".to_owned()), "{offered}");
        assert!(names(&denied).contains(&"Bash".to_owned()), "{denied}");
        assert!(
            !argv
                .iter()
                .any(|argument| argument.starts_with("--plugin-dir"))
        );
    }

    /// What a field Run's tool flags say, as `(offered, denied, allowed)`, after a start.
    fn field_flags(argv: &[String]) -> (String, String, String) {
        assert_eq!(flag(argv, "--permission-mode").as_deref(), Some("dontAsk"));
        (
            flag(argv, "--tools").unwrap(),
            flag(argv, "--disallowedTools").unwrap(),
            flag(argv, "--allowedTools").unwrap(),
        )
    }

    const DEFAULT_OFFERED: &str = "Read,Glob,Grep,Edit,Write,NotebookEdit,Bash,PowerShell,\
                                   TodoWrite,TaskCreate,TaskGet,TaskList,TaskUpdate";
    const DEFAULT_ALLOWED: &str = "Read,Glob,Grep,Edit(/**),Bash,PowerShell,\
                                   TodoWrite,TaskCreate,TaskGet,TaskList,TaskUpdate";

    #[test]
    fn a_field_run_runs_by_the_explicit_list_on_start_and_resume() {
        let mut environment = cable_environment();
        environment.insert(
            "CLAUDE_FIXTURE_RUN_ID".to_owned(),
            "claude-field-run".to_owned(),
        );
        let terminal = ProcessTerminal::new();
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-field-fixture".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let working_directory = std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let started = handler
            .start(
                AgentStart {
                    mission_id: "mission-field".parse().unwrap(),
                    agent_id: "007".to_owned(),
                    prompt: "work".to_owned(),
                    initial_context: Vec::new(),
                    working_directory: working_directory.clone(),
                    clearance: "field".to_owned(),
                    environment: environment.clone(),
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    overlays: Default::default(),
                    loadout: Default::default(),
                    ledger: None,
                },
                terminal.clone().into_object(),
            )
            .unwrap();
        read_to_completion(&started);
        started.close().unwrap();
        let resumed = handler
            .resume(
                AgentResume {
                    clearance: "field".to_owned(),
                    mission_id: "mission-field".parse().unwrap(),
                    run_id: RunId::try_new("claude-field-run").unwrap(),
                    message: None,
                    working_directory,
                    environment,
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    initial_context: Vec::new(),
                    overlays: Default::default(),
                    loadout: Default::default(),
                },
                terminal.clone().into_object(),
            )
            .unwrap();
        resumed.close().unwrap();
        let specs = terminal.specs.lock().unwrap();
        for spec in specs.iter() {
            let (offered, denied, allowed) = field_flags(&spec.argv);
            assert_eq!(offered, DEFAULT_OFFERED);
            assert_eq!(denied, "WebFetch,WebSearch,Agent");
            assert_eq!(allowed, format!("mcp__ai6-cables,{DEFAULT_ALLOWED}"));
            // A gated Run keeps the same list: the gate decides each command.
            let settings = settings_of(&spec.argv).expect("the gate");
            let hook = &settings["hooks"]["PreToolUse"][0];
            assert_eq!(hook["matcher"], "Bash|PowerShell");
        }
        assert_eq!(specs.len(), 2);
    }

    #[test]
    fn a_field_run_without_a_station_keeps_the_list_and_has_no_gate() {
        let mut argv = Vec::new();
        add_settings(
            &mut argv,
            &BTreeMap::new(),
            "wd",
            Mode {
                project_settings: false,
                project_mcp: false,
                answer_only: false,
                commands: true,
                reads_only: false,
            },
            &ClaudeSettings::default(),
            None,
            &RunOverlays::default(),
        )
        .unwrap();
        let (offered, _, allowed) = field_flags(&argv);
        assert_eq!(offered, DEFAULT_OFFERED);
        assert_eq!(allowed, DEFAULT_ALLOWED);
        assert!(!argv.iter().any(|argument| argument == "--settings"));
    }

    /// A configuration read from TOML text, as the Station reads a record's settings.
    fn read_config(text: &str) -> Result<ClaudeConfig, String> {
        let table: toml::Table = toml::from_str(text).map_err(|error| error.to_string())?;
        let value = ai6::provider_settings::table_value(&table)?;
        ClaudeConfig::from_value(&value).map_err(|error| error.to_string())
    }

    fn config(text: &str) -> ClaudeConfig {
        read_config(text).expect("the settings are valid")
    }

    #[test]
    fn an_agents_settings_change_the_list_and_a_tool_they_add_is_offered() {
        let handler = ClaudeHandler::try_from(config(
            "allowed_tools = [\"WebFetch(domain:example.com)\", \"Skill\", \"mcp__docs\"]
denied_tools = [\"Bash(rm *)\"]
",
        ))
        .unwrap();
        let mut argv = Vec::new();
        add_field_tools(&mut argv, &BTreeMap::new(), &handler.settings, true);
        let (offered, denied, allowed) = field_flags(&argv);
        assert_eq!(offered, format!("{DEFAULT_OFFERED},WebFetch,Skill"));
        assert_eq!(
            denied, "WebSearch,Agent,Bash(rm *)",
            "the rule lifts its denial"
        );
        assert_eq!(
            allowed,
            format!("{DEFAULT_ALLOWED},WebFetch(domain:example.com),Skill,mcp__docs")
        );
        assert_eq!(
            handler.weakenings().unwrap(),
            [
                "allowed_tools adds WebFetch(domain:example.com) to what its field Runs may call",
                "allowed_tools adds Skill to what its field Runs may call",
                "allowed_tools adds mcp__docs to what its field Runs may call",
            ]
        );
    }

    #[test]
    fn only_a_rule_beyond_the_default_list_weakens_a_run() {
        let weakenings = |text: &str| {
            ClaudeHandler::try_from(config(text))
                .unwrap()
                .weakenings()
                .unwrap()
        };
        assert!(weakenings("").is_empty());
        assert!(weakenings("denied_tools = [\"Bash\", \"Read\"]").is_empty());
        assert!(weakenings("allowed_tools = [\"Read\", \"Edit(/**)\"]").is_empty());
        assert!(
            weakenings("allowed_tools = [\"WebFetch\"]\ndenied_tools = [\"WebFetch\"]").is_empty(),
            "a deny rule beats the allow rule"
        );
        assert_eq!(
            weakenings("allowed_tools = [\"Write\"]").len(),
            1,
            "a bare Write reaches outside the working directory"
        );
    }

    const DESK_OFFERED: &str = "Read,Glob,Grep,Edit,Write,NotebookEdit,\
                                TodoWrite,TaskCreate,TaskGet,TaskList,TaskUpdate";
    const DESK_ALLOWED: &str = "Read,Glob,Grep,Edit(/**),\
                                TodoWrite,TaskCreate,TaskGet,TaskList,TaskUpdate";

    /// The tool flags of a start, then a resume, at `clearance` under `text`.
    fn flags_at(clearance: &str, text: &str) -> Vec<(String, String, String)> {
        let mut environment = cable_environment();
        environment.insert(
            "CLAUDE_FIXTURE_RUN_ID".to_owned(),
            "claude-clearance-run".to_owned(),
        );
        let terminal = ProcessTerminal::new();
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-field-fixture".to_owned(),
            ..config(text)
        })
        .unwrap();
        let working_directory = std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let started = handler
            .start(
                AgentStart {
                    mission_id: "mission-clearance".parse().unwrap(),
                    agent_id: "007".to_owned(),
                    prompt: "work".to_owned(),
                    initial_context: Vec::new(),
                    working_directory: working_directory.clone(),
                    clearance: clearance.to_owned(),
                    environment: environment.clone(),
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    overlays: Default::default(),
                    loadout: Default::default(),
                    ledger: None,
                },
                terminal.clone().into_object(),
            )
            .unwrap();
        read_to_completion(&started);
        started.close().unwrap();
        let resumed = handler
            .resume(
                AgentResume {
                    mission_id: "mission-clearance".parse().unwrap(),
                    run_id: RunId::try_new("claude-clearance-run").unwrap(),
                    message: None,
                    working_directory,
                    clearance: clearance.to_owned(),
                    environment,
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    initial_context: Vec::new(),
                    overlays: Default::default(),
                    loadout: Default::default(),
                },
                terminal.clone().into_object(),
            )
            .unwrap();
        resumed.close().unwrap();
        let specs = terminal.specs.lock().unwrap();
        assert_eq!(specs.len(), 2);
        specs.iter().map(|spec| field_flags(&spec.argv)).collect()
    }

    #[test]
    fn a_runs_tools_follow_its_clearance_on_start_and_resume() {
        let field = (
            DEFAULT_OFFERED.to_owned(),
            "WebFetch,WebSearch,Agent".to_owned(),
            format!("mcp__ai6-cables,{DEFAULT_ALLOWED}"),
        );
        let desk = (
            DESK_OFFERED.to_owned(),
            "WebFetch,WebSearch,Agent,Bash,PowerShell".to_owned(),
            format!("mcp__ai6-cables,{DESK_ALLOWED}"),
        );
        for clearance in ["field", "00"] {
            assert_eq!(flags_at(clearance, ""), [field.clone(), field.clone()]);
        }
        // A value the handler does not know, an empty one included, gets the least it can give.
        for clearance in ["desk", "developer", ""] {
            assert_eq!(
                flags_at(clearance, ""),
                [desk.clone(), desk.clone()],
                "{clearance:?}"
            );
        }
    }

    #[test]
    fn a_desk_run_is_given_a_command_tool_only_by_a_rule_reported_as_a_weakening() {
        let settings = "allowed_tools = [\"Bash(git status)\"]\n";
        let flags = flags_at("desk", settings);
        assert_eq!(
            flags[0],
            (
                format!("{DESK_OFFERED},Bash"),
                "WebFetch,WebSearch,Agent,PowerShell".to_owned(),
                format!("mcp__ai6-cables,{DESK_ALLOWED},Bash(git status)"),
            ),
            "the tool it names, and no other"
        );
        assert_eq!(flags[1], flags[0]);
        let weakenings = |text: &str| {
            ClaudeHandler::try_from(config(text))
                .unwrap()
                .weakenings()
                .unwrap()
        };
        assert_eq!(
            weakenings(settings),
            ["allowed_tools adds Bash(git status) to what its desk Runs may call"]
        );
        assert_eq!(
            weakenings("allowed_tools = [\"PowerShell\"]"),
            ["allowed_tools adds PowerShell to what its desk Runs may call"]
        );
        assert_eq!(
            weakenings("allowed_tools = [\"mcp__ai6-theater__exec\"]"),
            ["allowed_tools adds mcp__ai6-theater__exec to what its desk Runs may call"]
        );
        assert!(
            weakenings("allowed_tools = [\"Bash\"]\ndenied_tools = [\"Bash\"]").is_empty(),
            "a deny rule beats the allow rule"
        );
    }

    #[test]
    fn a_desk_run_on_a_remote_theater_may_read_it_but_not_run_or_write() {
        let environment = BTreeMap::from([
            ("AI6_THEATER_MCP_URL".to_owned(), "http://b/mcp".to_owned()),
            ("AI6_THEATER_MCP_TOKEN".to_owned(), "b".to_owned()),
        ]);
        let flags = |commands: bool, settings: &ClaudeSettings| {
            let mut argv = Vec::new();
            add_field_tools(&mut argv, &environment, settings, commands);
            field_flags(&argv)
        };
        let tasks = "TodoWrite,TaskCreate,TaskGet,TaskList,TaskUpdate";
        let own = "Bash,PowerShell,Edit,Write,NotebookEdit,Read,Glob,Grep";
        assert_eq!(
            flags(false, &ClaudeSettings::default()),
            (
                tasks.to_owned(),
                format!(
                    "WebFetch,WebSearch,Agent,mcp__ai6-theater__exec,\
                     mcp__ai6-theater__fs_write,mcp__ai6-theater__edit,\
                     mcp__ai6-theater__apply_patch,{own}"
                ),
                format!("mcp__ai6-theater,{tasks}"),
            )
        );
        assert_eq!(
            flags(true, &ClaudeSettings::default()).1,
            format!("WebFetch,WebSearch,Agent,{own}"),
            "field keeps every Theater tool"
        );
        let consent = ClaudeSettings {
            allowed_tools: vec!["mcp__ai6-theater__exec".to_owned(), "Bash".to_owned()],
            denied_tools: Vec::new(),
        };
        let (offered, denied, _) = flags(false, &consent);
        assert_eq!(
            denied,
            format!(
                "WebFetch,WebSearch,Agent,mcp__ai6-theater__fs_write,mcp__ai6-theater__edit,\
                 mcp__ai6-theater__apply_patch,{own}"
            ),
            "a rule lifts the Theater tool it names, and never Claude's own shell on the Station"
        );
        assert_eq!(offered, tasks);
    }

    #[test]
    fn a_run_held_to_its_plan_reads_and_calls_ai6_and_a_resume_at_field_has_its_tools() {
        let flags = flags_at(
            ai6::READ_CLEARANCE,
            "allowed_tools = [\"Bash\", \"Edit(/**)\"]
",
        );
        assert_eq!(flags[0].0, "Read,Glob,Grep", "nothing offered but reading");
        assert_eq!(
            flags[0].2, "mcp__ai6-cables,Read(/**)",
            "reading is rooted at the working directory, and no setting adds to it"
        );
        for denied in [
            "Edit",
            "Write",
            "NotebookEdit",
            "Bash",
            "PowerShell",
            "TodoWrite",
        ] {
            assert!(
                flags[0].1.split(',').any(|tool| tool == denied),
                "{denied} denied by name: {}",
                flags[0].1
            );
        }
        assert_eq!(
            flags[1], flags[0],
            "a resume held to the plan is held the same"
        );
        let field = flags_at("field", "");
        assert_eq!(
            field[1].0, DEFAULT_OFFERED,
            "a resume at field gets the Mission's tools"
        );
        assert!(field[1].2.contains("Edit(/**)") && field[1].2.contains("Bash"));
    }

    #[test]
    fn this_handler_can_hold_a_run_to_its_plan() {
        let handler = ClaudeHandler::try_from(ClaudeConfig::default()).unwrap();
        assert_eq!(handler.read_only_refusal().unwrap(), None);
    }

    #[test]
    fn a_desk_run_without_a_station_has_no_server_and_no_command_tool() {
        let mut argv = Vec::new();
        add_settings(
            &mut argv,
            &BTreeMap::new(),
            "wd",
            Mode {
                project_settings: false,
                project_mcp: false,
                answer_only: false,
                commands: false,
                reads_only: false,
            },
            &ClaudeSettings::default(),
            None,
            &RunOverlays::default(),
        )
        .unwrap();
        let (offered, denied, allowed) = field_flags(&argv);
        assert_eq!(offered, DESK_OFFERED);
        assert_eq!(denied, "WebFetch,WebSearch,Agent,Bash,PowerShell");
        assert_eq!(allowed, DESK_ALLOWED);
    }

    #[test]
    fn answer_only_and_assistant_flags_do_not_depend_on_the_clearance() {
        let flags = |commands: bool, answer_only: bool, assistant: Option<&AssistantMode>| {
            let mut argv = Vec::new();
            add_settings(
                &mut argv,
                &assistant_environment(),
                "wd",
                Mode {
                    project_settings: false,
                    project_mcp: false,
                    answer_only,
                    commands,
                    reads_only: false,
                },
                &ClaudeSettings::default(),
                assistant,
                &RunOverlays::default(),
            )
            .unwrap();
            argv
        };
        assert_eq!(flags(true, true, None), flags(false, true, None));
        let mode = AssistantMode::moneypenny();
        assert_eq!(
            flags(true, false, Some(&mode)),
            flags(false, false, Some(&mode))
        );
    }

    #[test]
    fn handler_settings_it_cannot_read_are_refused() {
        for text in [
            "allowed = [\"Bash\"]",
            "allowed_tools = \"Bash\"",
            "allowed_tools = [\"--dangerously-skip-permissions\"]",
            "denied_tools = [\"\"]",
        ] {
            let refused = read_config(text).and_then(|config| {
                ClaudeHandler::try_from(config)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            });
            assert!(refused.is_err(), "{text} was accepted");
        }
    }

    #[test]
    fn answer_only_and_assistant_runs_ignore_the_settings() {
        let settings = ClaudeSettings {
            allowed_tools: vec!["WebFetch".to_owned()],
            denied_tools: vec!["Read".to_owned()],
        };
        let flags =
            |answer_only: bool, assistant: Option<&AssistantMode>, settings: &ClaudeSettings| {
                let mut argv = Vec::new();
                add_settings(
                    &mut argv,
                    &assistant_environment(),
                    "wd",
                    Mode {
                        project_settings: false,
                        project_mcp: false,
                        answer_only,
                        commands: true,
                        reads_only: false,
                    },
                    settings,
                    assistant,
                    &RunOverlays::default(),
                )
                .unwrap();
                argv
            };
        let answer_only = flags(true, None, &settings);
        assert_eq!(answer_only, flags(true, None, &ClaudeSettings::default()));
        assert!(
            !answer_only
                .iter()
                .any(|argument| argument == "--permission-mode")
        );
        let (_, _, mode) = script_mode("denied", &[], false);
        assert_eq!(
            flags(false, Some(&mode), &settings),
            flags(false, Some(&mode), &ClaudeSettings::default())
        );
    }

    /// Terminal output holding one `result` line, as a resumed Run reads it.
    fn result_run(result: Value) -> Object<dyn AgentSession> {
        let mut input = result.to_string().into_bytes();
        input.push(b'\n');
        let terminal = ResumeTerminal {
            spec: Arc::new(Mutex::new(None)),
            input,
            writes: Arc::new(Mutex::new(Vec::new())),
        };
        ClaudeHandler::try_from(ClaudeConfig::default())
            .unwrap()
            .resume(
                AgentResume {
                    clearance: "field".to_owned(),
                    mission_id: "mission-denied".parse().unwrap(),
                    run_id: RunId::try_new("claude-run-denied").unwrap(),
                    message: None,
                    working_directory: "wd".to_owned(),
                    environment: BTreeMap::new(),
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    initial_context: Vec::new(),
                    overlays: Default::default(),
                    loadout: Default::default(),
                },
                terminal.into_object(),
            )
            .unwrap()
    }

    /// The shape Claude Code 2.1.316 writes after a turn whose calls were refused: a success.
    #[test]
    fn a_denied_call_is_reported_before_the_turn_ends_and_names_only_its_target() {
        let run = result_run(json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "result": "finished",
            "permission_denials": [
                {"tool_name": "Write", "tool_use_id": "t1", "tool_input": {"content": "secret", "file_path": "/w/a.txt"}},
                {"tool_name": "Bash", "tool_use_id": "t2", "tool_input": {"command": "ls", "description": "secret"}},
                {"tool_name": "Write", "tool_use_id": "t3", "tool_input": {"content": "secret"}},
            ],
        }));
        let events = std::iter::from_fn(|| run.next_event(400).unwrap()).collect::<Vec<_>>();
        let kinds_and_texts = events
            .iter()
            .map(|event| (event.kind.as_str(), event.text.as_deref()))
            .collect::<Vec<_>>();
        assert_eq!(
            kinds_and_texts,
            [
                (DENIED_EVENT, Some("Write, Bash")),
                ("completed", Some("finished")),
            ]
        );
        assert!(events[0].tools.is_empty(), "a refused call did not run");
        let calls: Value = serde_json::from_slice(events[0].data.as_deref().unwrap()).unwrap();
        assert_eq!(
            calls,
            json!([
                {"tool": "Write", "target": "/w/a.txt"},
                {"tool": "Bash", "target": "ls"},
                {"tool": "Write", "target": null},
            ]),
            "only the target of each call, never the rest of its input"
        );
    }

    #[test]
    fn a_turn_with_nothing_denied_reports_only_its_end() {
        for denials in [json!([]), Value::Null] {
            let run = result_run(json!({
                "type": "result",
                "subtype": "success",
                "result": "finished",
                "permission_denials": denials,
            }));
            let kinds = std::iter::from_fn(|| run.next_event(400).unwrap())
                .map(|event| event.kind)
                .collect::<Vec<_>>();
            assert_eq!(kinds, ["completed"]);
        }
    }

    fn cable_environment() -> BTreeMap<String, String> {
        BTreeMap::from([
            (
                "AI6_CABLE_MCP_URL".to_owned(),
                "http://127.0.0.1:43210/mcp".to_owned(),
            ),
            ("AI6_CABLE_MCP_TOKEN".to_owned(), "cable-token".to_owned()),
        ])
    }

    /// The hook as the Claude Code hooks reference describes a `PreToolUse` command hook: a
    /// regex matcher over tool names, exec form `command` + `args`, `timeout` in seconds.
    #[test]
    fn a_run_with_a_station_gets_the_green_ink_hook_in_its_settings() {
        let mut environment = cable_environment();
        environment.insert(GATE_PROGRAM_ENV.to_owned(), "/opt/ai6/bin/ai6".to_owned());
        let mut argv = vec!["claude".to_owned()];
        add_mission_settings(&mut argv, &environment, &RunOverlays::default());

        assert_eq!(argv[1], "--settings");
        let settings: Value = serde_json::from_str(&argv[2]).unwrap();
        assert_eq!(settings["disableAllHooks"], false);
        let entry = &settings["hooks"]["PreToolUse"][0];
        let matcher = entry["matcher"].as_str().unwrap();
        for tool in ["Bash", "PowerShell"] {
            assert!(matcher.split('|').any(|name| name == tool), "{tool}");
        }
        let hook = &entry["hooks"][0];
        assert_eq!(hook["type"], "command");
        assert_eq!(hook["command"], "/opt/ai6/bin/ai6");
        assert_eq!(
            hook["args"],
            json!([
                "green-ink",
                "gate",
                "--cable-url",
                "http://127.0.0.1:43210/mcp"
            ]),
            "the endpoint is pinned in the hook itself"
        );
        assert_eq!(hook["onFailure"], "block");
        assert!(hook["timeout"].as_u64().unwrap() >= 30);
        assert!(
            !argv[2].contains("cable-token"),
            "the hook reads the token from its environment"
        );

        // Unnamed, the gate is the program hosting the handler.
        let mut argv = vec!["claude".to_owned()];
        add_mission_settings(&mut argv, &cable_environment(), &RunOverlays::default());
        let settings: Value = serde_json::from_str(&argv[2]).unwrap();
        assert_eq!(
            settings["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
            std::env::current_exe().unwrap().to_string_lossy().as_ref()
        );

        // Without a Station to ask there is no gate.
        let mut argv = vec!["claude".to_owned()];
        add_mission_settings(&mut argv, &BTreeMap::new(), &RunOverlays::default());
        assert_eq!(argv, ["claude"]);
    }

    #[test]
    fn start_and_resume_both_pass_the_gate() {
        let mut environment = cable_environment();
        environment.insert(
            "CLAUDE_FIXTURE_RUN_ID".to_owned(),
            "claude-gate-run".to_owned(),
        );
        let terminal = ProcessTerminal::new();
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-gate-fixture".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let working_directory = std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let started = handler
            .start(
                AgentStart {
                    mission_id: "mission-gate".parse().unwrap(),
                    agent_id: "007".to_owned(),
                    prompt: "push when approved".to_owned(),
                    initial_context: Vec::new(),
                    working_directory: working_directory.clone(),
                    clearance: "field".to_owned(),
                    environment: environment.clone(),
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    overlays: Default::default(),
                    loadout: Default::default(),
                    ledger: None,
                },
                terminal.clone().into_object(),
            )
            .unwrap();
        read_to_completion(&started);
        started.close().unwrap();
        let resumed = handler
            .resume(
                AgentResume {
                    clearance: "field".to_owned(),
                    mission_id: "mission-gate".parse().unwrap(),
                    run_id: RunId::try_new("claude-gate-run").unwrap(),
                    message: Some("approved".to_owned()),
                    working_directory,
                    environment,
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    initial_context: Vec::new(),
                    overlays: Default::default(),
                    loadout: Default::default(),
                },
                terminal.clone().into_object(),
            )
            .unwrap();
        read_to_completion(&resumed);
        resumed.close().unwrap();
        for spec in terminal.specs.lock().unwrap().iter() {
            let position = spec
                .argv
                .iter()
                .position(|argument| argument == "--settings")
                .expect("the gate is passed");
            assert!(spec.argv[position + 1].contains("green-ink"));
        }
    }

    /// `--setting-sources` takes `user`, `project` and `local`; `--strict-mcp-config` keeps only
    /// `--mcp-config`'s servers; `--settings` sits above the setting files and is not one of
    /// them (Claude Code CLI reference and settings precedence, code.claude.com/docs).
    #[test]
    fn project_settings_are_shut_out_unless_allowed_and_the_gate_stays_either_way() {
        let mut environment = cable_environment();
        environment.insert(
            "CLAUDE_FIXTURE_RUN_ID".to_owned(),
            "claude-settings-run".to_owned(),
        );
        let terminal = ProcessTerminal::new();
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-settings-fixture".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let working_directory = std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let start = |(project_settings, project_mcp, answer_only)| AgentStart {
            mission_id: "mission-settings".parse().unwrap(),
            agent_id: "007".to_owned(),
            prompt: "work".to_owned(),
            initial_context: Vec::new(),
            working_directory: working_directory.clone(),
            clearance: "field".to_owned(),
            environment: environment.clone(),
            model: None,
            effort: None,
            max_cost_micro_usd: None,
            project_settings,
            project_mcp,
            answer_only,
            assistant: None,
            overlays: Default::default(),
            loadout: Default::default(),
            ledger: None,
        };
        for mode in [
            (false, false, false),
            (true, true, false),
            (true, false, false),
            (true, true, true),
        ] {
            let started = handler
                .start(start(mode), terminal.clone().into_object())
                .unwrap();
            read_to_completion(&started);
            started.close().unwrap();
        }
        let resumed = handler
            .resume(
                AgentResume {
                    clearance: "field".to_owned(),
                    mission_id: "mission-settings".parse().unwrap(),
                    run_id: RunId::try_new("claude-settings-run").unwrap(),
                    message: None,
                    working_directory: working_directory.clone(),
                    environment: environment.clone(),
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: None,
                    initial_context: Vec::new(),
                    overlays: Default::default(),
                    loadout: Default::default(),
                },
                terminal.clone().into_object(),
            )
            .unwrap();
        resumed.close().unwrap();

        let specs = terminal.specs.lock().unwrap();
        let shut_out = |argv: &[String]| {
            argv.windows(2)
                .any(|pair| pair[0] == "--setting-sources" && pair[1] == "user")
                && argv
                    .iter()
                    .any(|argument| argument == "--strict-mcp-config")
        };
        let has = |argv: &[String], flag: &str| argv.iter().any(|argument| argument == flag);
        let (ignored, loaded, pinned, answer_only, resumed) = (
            &specs[0].argv,
            &specs[1].argv,
            &specs[2].argv,
            &specs[3].argv,
            &specs[4].argv,
        );
        // Answer-only wins over everything else asked for: no tool, no server, no gate.
        assert!(shut_out(answer_only), "{answer_only:?}");
        assert!(has(answer_only, "--restricted") && has(answer_only, "--tools="));
        let position = |flag: &str| answer_only.iter().position(|a| a == flag).unwrap();
        assert_eq!(
            answer_only[position("--disallowedTools") + 1],
            ANSWER_ONLY_DENIED
        );
        assert_eq!(
            answer_only[position("--mcp-config") + 1],
            r#"{"mcpServers":{}}"#
        );
        assert!(!has(answer_only, "--settings"), "no gate: nothing to gate");
        assert!(!answer_only.iter().any(|a| a.contains("ai6-cables")));
        assert!(shut_out(ignored), "{ignored:?}");
        assert!(
            !answer_only.iter().any(|a| a.contains("dontAsk")),
            "answer-only has no mode"
        );
        assert!(has(ignored, "--settings") && has(ignored, "--mcp-config"));
        assert!(!has(loaded, "--setting-sources") && !has(loaded, "--strict-mcp-config"));
        assert!(
            has(loaded, "--settings"),
            "the gate does not depend on the mode"
        );
        assert!(
            !has(pinned, "--setting-sources") && has(pinned, "--strict-mcp-config"),
            "settings without .mcp.json keep only AI6's servers: {pinned:?}"
        );
        assert!(shut_out(resumed), "{resumed:?}");
        let advisor = |index: usize| {
            specs[index]
                .env
                .as_ref()
                .unwrap()
                .get(DISABLE_ADVISOR_ENV)
                .cloned()
        };
        assert_eq!(
            advisor(3).as_deref(),
            Some("1"),
            "answer-only has no advisor"
        );
        assert_eq!(advisor(0), None, "an Operation's Run keeps its own");
        let instructions = |index: usize| {
            specs[index]
                .env
                .as_ref()
                .unwrap()
                .get("CLAUDE_CODE_DISABLE_CLAUDE_MDS")
                .cloned()
        };
        assert_eq!(
            instructions(3).as_deref(),
            Some("1"),
            "answer-only loads no CLAUDE.md, the user's own included"
        );
        assert_eq!(instructions(0), None, "an Operation's Run keeps its own");
    }

    /// Claude Code 2.1.310 warns that a deny rule naming `MultiEdit` or `LS` matches no known
    /// tool.
    #[test]
    fn deny_lists_name_only_tools_claude_code_knows() {
        let lists = [
            OWN_TOOLS.join(","),
            ANSWER_ONLY_DENIED.to_owned(),
            ASSISTANT_DENIED.to_owned(),
            FIELD_DENIED.join(","),
        ];
        for list in lists {
            for gone in ["MultiEdit", "LS"] {
                assert!(
                    !list.split(',').any(|name| name == gone),
                    "{gone} in {list}"
                );
            }
        }
    }

    fn assistant_environment() -> BTreeMap<String, String> {
        let mut environment = cable_environment();
        environment.insert(
            "AI6_MONEYPENNY_MCP_URL".to_owned(),
            "https://exports.example/v1/moneypenny/mcp".to_owned(),
        );
        environment.insert(
            "AI6_MONEYPENNY_MCP_TOKEN".to_owned(),
            "conversation-token".to_owned(),
        );
        environment.insert(
            "CLAUDE_FIXTURE_RUN_ID".to_owned(),
            "claude-assistant-run".to_owned(),
        );
        environment
    }

    /// `--tools ""` removes every built-in tool and does not touch MCP tools;
    /// `--disallowedTools` with a bare name removes that tool; `--allowedTools` lets a tool run
    /// without a prompt; `--strict-mcp-config` keeps only `--mcp-config`'s servers;
    /// `--restricted` removes command tools and WebFetch and loads only managed settings and
    /// `--settings` (Claude Code CLI reference, code.claude.com/docs/en/cli-reference,
    /// read 2026-10-26).
    #[test]
    fn an_assistant_has_only_its_mcp_servers_and_no_built_in_tool_on_start_and_resume() {
        let environment = assistant_environment();
        let terminal = ProcessTerminal::new();
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-assistant-fixture".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let working_directory = std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let started = handler
            .start(
                AgentStart {
                    mission_id: "assistant-conversation".parse().unwrap(),
                    agent_id: "moneypenny".to_owned(),
                    prompt: "Which Stations are busy?".to_owned(),
                    initial_context: vec!["You are Moneypenny.".to_owned()],
                    working_directory: working_directory.clone(),
                    clearance: "desk".to_owned(),
                    environment: environment.clone(),
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: true,
                    project_mcp: true,
                    answer_only: false,
                    assistant: Some(AssistantMode::moneypenny()),
                    overlays: Default::default(),
                    loadout: Default::default(),
                    ledger: None,
                },
                terminal.clone().into_object(),
            )
            .unwrap();
        read_to_completion(&started);
        started.close().unwrap();
        let resumed = handler
            .resume(
                AgentResume {
                    clearance: "desk".to_owned(),
                    mission_id: "assistant-conversation".parse().unwrap(),
                    run_id: RunId::try_new("claude-assistant-run").unwrap(),
                    message: Some("And now?".to_owned()),
                    working_directory,
                    environment,
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: true,
                    project_mcp: true,
                    answer_only: false,
                    assistant: Some(AssistantMode::moneypenny()),
                    initial_context: vec!["You are Moneypenny.".to_owned()],
                    overlays: Default::default(),
                    loadout: Default::default(),
                },
                terminal.clone().into_object(),
            )
            .unwrap();
        read_to_completion(&resumed);
        resumed.close().unwrap();
        assert_eq!(
            *terminal.contexts.lock().unwrap(),
            [
                Some("You are Moneypenny.".to_owned()),
                Some("You are Moneypenny.".to_owned())
            ]
        );
        let specs = terminal.specs.lock().unwrap();
        assert_eq!(specs.len(), 2);
        for spec in specs.iter() {
            let argv = &spec.argv;
            let after = |flag: &str| {
                let position = argv.iter().position(|a| a == flag).unwrap_or_else(|| {
                    panic!("{flag} missing from {argv:?}");
                });
                argv[position + 1].clone()
            };
            assert!(argv.iter().any(|a| a == "--restricted"), "{argv:?}");
            assert!(argv.iter().any(|a| a == "--tools="), "{argv:?}");
            assert!(argv.iter().any(|a| a == "--strict-mcp-config"), "{argv:?}");
            assert_eq!(after("--setting-sources"), "user");
            assert_eq!(after("--disallowedTools"), ASSISTANT_DENIED);
            assert!(!ASSISTANT_DENIED.contains("mcp__"));
            assert_eq!(
                spec.env
                    .as_ref()
                    .unwrap()
                    .get(DISABLE_ADVISOR_ENV)
                    .map(String::as_str),
                Some("1"),
                "no server-side advisor"
            );
            assert_eq!(
                spec.env
                    .as_ref()
                    .unwrap()
                    .get(DISABLE_AUTO_MEMORY_ENV)
                    .map(String::as_str),
                Some("1"),
                "no auto memory beside hers"
            );
            assert!(!argv.iter().any(|a| a == "--permission-mode"), "{argv:?}");
            assert_eq!(after("--allowedTools"), "mcp__moneypenny");
            let servers: Value = serde_json::from_str(&after("--mcp-config")).unwrap();
            assert_eq!(
                servers,
                json!({"mcpServers": {"moneypenny": {
                    "type": "http",
                    "url": "${AI6_MONEYPENNY_MCP_URL}",
                    "headers": {"Authorization": "Bearer ${AI6_MONEYPENNY_MCP_TOKEN}"}
                }}}),
                "only Moneypenny's server, the Cable server of the environment left out"
            );
            assert_eq!(
                argv.iter().filter(|a| *a == "--mcp-config").count(),
                1,
                "{argv:?}"
            );
            assert!(!argv.iter().any(|a| a == "--settings"), "no gate to pass");
            assert!(
                argv.iter()
                    .all(|a| !a.starts_with("--append-system-prompt=")),
                "the instructions go through a file"
            );
            assert!(
                !argv.iter().any(|a| a.contains("conversation-token")),
                "the token stays in the environment"
            );
        }
    }

    /// Measured with Claude Code 2.1.310 against a loopback stand-in for the API: under these
    /// flags Write and Edit under `personal/` ran, and Write to another directory, to the
    /// working directory's own `CLAUDE.md`, to `personal/.git/hooks` and to `personal/../x`
    /// were denied, as was Read outside the working directory.
    #[test]
    fn an_assistant_with_files_gets_the_file_tools_under_dont_ask_on_start_and_resume() {
        let environment = assistant_environment();
        let terminal = ProcessTerminal::new();
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-assistant-fixture".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let working_directory = std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let context_directory = tempfile::tempdir().unwrap();
        let context_path = context_directory.path().join("assistant-context.md");
        std::fs::write(&context_path, "her notes").unwrap();
        let context = context_path.to_string_lossy().into_owned();
        let mode = AssistantMode {
            files: vec!["personal".to_owned(), "scratch".to_owned()],
            context_file: Some(context.clone()),
            ..AssistantMode::moneypenny()
        };
        let started = handler
            .start(
                AgentStart {
                    mission_id: "assistant-conversation".parse().unwrap(),
                    agent_id: "moneypenny".to_owned(),
                    prompt: "Remember that I like tables.".to_owned(),
                    initial_context: Vec::new(),
                    working_directory: working_directory.clone(),
                    clearance: "desk".to_owned(),
                    environment: environment.clone(),
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: Some(mode.clone()),
                    overlays: Default::default(),
                    loadout: Default::default(),
                    ledger: None,
                },
                terminal.clone().into_object(),
            )
            .unwrap();
        read_to_completion(&started);
        started.close().unwrap();
        let resumed = handler
            .resume(
                AgentResume {
                    clearance: "desk".to_owned(),
                    mission_id: "assistant-conversation".parse().unwrap(),
                    run_id: RunId::try_new("claude-assistant-run").unwrap(),
                    message: Some("And now?".to_owned()),
                    working_directory,
                    environment,
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: Some(mode),
                    initial_context: Vec::new(),
                    overlays: Default::default(),
                    loadout: Default::default(),
                },
                terminal.clone().into_object(),
            )
            .unwrap();
        read_to_completion(&resumed);
        resumed.close().unwrap();
        assert_eq!(
            *terminal.contexts.lock().unwrap(),
            [Some("her notes".to_owned()), Some("her notes".to_owned())]
        );
        let specs = terminal.specs.lock().unwrap();
        assert_eq!(specs.len(), 2);
        for spec in specs.iter() {
            let argv = &spec.argv;
            let after = |flag: &str| {
                let position = argv.iter().position(|a| a == flag).unwrap_or_else(|| {
                    panic!("{flag} missing from {argv:?}");
                });
                argv[position + 1].clone()
            };
            assert!(argv.iter().any(|a| a == "--restricted"), "{argv:?}");
            assert!(!argv.iter().any(|a| a == "--tools="), "{argv:?}");
            assert_eq!(after("--tools"), "Read,Write,Edit,Glob,Grep");
            assert_eq!(after("--permission-mode"), "dontAsk");
            let denied = after("--disallowedTools");
            for tool in [
                "Bash",
                "PowerShell",
                "WebFetch",
                "WebSearch",
                "Task",
                "Skill",
                "Edit(**/.*)",
                "Edit(**/.*/**)",
            ] {
                assert!(denied.split(',').any(|name| name == tool), "{denied}");
            }
            for tool in ["Read", "Write", "Edit", "Glob", "Grep"] {
                assert!(!denied.split(',').any(|name| name == tool), "{denied}");
            }
            assert_eq!(
                after("--allowedTools"),
                "mcp__moneypenny,Read,Glob,Grep,Edit(/personal/**),Edit(/scratch/**)"
            );
            assert_eq!(after("--setting-sources"), "user");
            assert_eq!(
                argv.iter()
                    .filter(|a| *a == "--append-system-prompt-file")
                    .count(),
                1,
                "{argv:?}"
            );
            assert_eq!(
                spec.env
                    .as_ref()
                    .unwrap()
                    .get("CLAUDE_CODE_DISABLE_AUTO_MEMORY")
                    .map(String::as_str),
                Some("1")
            );
        }
    }

    #[test]
    fn an_assistant_with_files_may_call_them_and_nothing_else_built_in() {
        let mode = AssistantMode {
            files: vec!["personal".to_owned()],
            ..AssistantMode::moneypenny()
        };
        for (mode, tool, ends) in [
            (mode.clone(), "Write", false),
            (mode.clone(), "Read", false),
            (mode, "Bash", true),
            (AssistantMode::moneypenny(), "Write", true),
        ] {
            let mut input =
                b"{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s-1\"}\n".to_vec();
            input.extend_from_slice(
                format!(
                    "{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"tool_use\",\
                     \"id\":\"t\",\"name\":\"{tool}\",\"input\":{{}}}}]}}}}\n"
                )
                .as_bytes(),
            );
            input.extend_from_slice(b"{\"type\":\"result\",\"result\":\"done\"}\n");
            let run = restricted_run(input, restriction(false, Some(&mode)));
            let kinds = std::iter::from_fn(|| run.next_event(400).unwrap())
                .map(|event| event.kind)
                .collect::<Vec<_>>();
            assert_eq!(
                kinds.contains(&"failed".to_owned()),
                ends,
                "{tool} with files {:?}: {kinds:?}",
                mode.files
            );
        }
    }

    #[test]
    fn an_assistant_with_cable_grants_gets_the_cable_server_beside_her_own() {
        let mut environment = assistant_environment();
        let cables = AssistantMode::moneypenny().with_cables();
        let mut argv = Vec::new();
        assert!(
            add_assistant(&mut argv, &environment, "/wd", &cables).is_err(),
            "no Cable endpoint in the environment"
        );
        environment.insert(
            "AI6_ASSISTANT_CABLE_MCP_URL".to_owned(),
            "http://127.0.0.1:4100/mcp".to_owned(),
        );
        environment.insert(
            "AI6_ASSISTANT_CABLE_MCP_TOKEN".to_owned(),
            "cable-token".to_owned(),
        );
        let mut argv = Vec::new();
        add_assistant(&mut argv, &environment, "/wd", &cables).unwrap();
        let after = |flag: &str| {
            let position = argv.iter().position(|a| a == flag).unwrap();
            argv[position + 1].clone()
        };
        assert_eq!(after("--allowedTools"), "mcp__moneypenny,mcp__cables");
        let servers: Value = serde_json::from_str(&after("--mcp-config")).unwrap();
        assert_eq!(
            servers,
            json!({"mcpServers": {
                "moneypenny": {
                    "type": "http",
                    "url": "${AI6_MONEYPENNY_MCP_URL}",
                    "headers": {"Authorization": "Bearer ${AI6_MONEYPENNY_MCP_TOKEN}"}
                },
                "cables": {
                    "type": "http",
                    "url": "${AI6_ASSISTANT_CABLE_MCP_URL}",
                    "headers": {"Authorization": "Bearer ${AI6_ASSISTANT_CABLE_MCP_TOKEN}"}
                }
            }}),
            "a Mission's Cable server of the environment stays out"
        );
        assert!(!argv.iter().any(|a| a.contains("cable-token")));
    }

    /// Measured with Claude Code 2.1.311 against a loopback stand-in for the API: under
    /// `--restricted` only a `--plugin-dir` plugin's skills loaded, and with
    /// `disableSkillShellExecution` a skill's injected command was replaced, not run.
    #[test]
    fn an_assistant_with_skills_loads_only_its_plugin_directory_and_runs_no_command() {
        let environment = assistant_environment();
        let dir = std::env::temp_dir()
            .join("conversation")
            .join(".claude")
            .to_string_lossy()
            .into_owned();
        let skills = AssistantMode {
            skills: vec!["report-writer".to_owned(), "charts".to_owned()],
            skills_dir: Some(dir.clone()),
            ..AssistantMode::moneypenny()
        };
        let with_files = AssistantMode {
            files: vec!["personal".to_owned()],
            ..skills.clone()
        };
        let commands = AssistantMode {
            skill_commands: true,
            ..skills.clone()
        };
        for (mode, tools, allowed) in [
            (
                &skills,
                "Skill",
                "mcp__moneypenny,Skill(ai6:report-writer),Skill(ai6:charts)",
            ),
            (
                &with_files,
                "Read,Write,Edit,Glob,Grep,Skill",
                "mcp__moneypenny,Read,Glob,Grep,Edit(/personal/**),Skill(ai6:report-writer),\
                 Skill(ai6:charts)",
            ),
            (
                &commands,
                "Skill",
                "mcp__moneypenny,Skill(ai6:report-writer),Skill(ai6:charts)",
            ),
        ] {
            let mut argv = Vec::new();
            add_assistant(&mut argv, &environment, "/wd", mode).unwrap();
            let after = |flag: &str| {
                let position = argv.iter().position(|a| a == flag);
                position.map(|position| argv[position + 1].clone())
            };
            assert!(argv.iter().any(|a| a == "--restricted"), "{argv:?}");
            assert_eq!(after("--tools").as_deref(), Some(tools));
            assert_eq!(after("--permission-mode").as_deref(), Some("dontAsk"));
            let denied = after("--disallowedTools").unwrap();
            assert!(!denied.split(',').any(|tool| tool == "Skill"), "{denied}");
            for tool in ["Bash", "WebFetch", "Task", "Agent"] {
                assert!(denied.split(',').any(|name| name == tool), "{denied}");
            }
            assert_eq!(after("--allowedTools").as_deref(), Some(allowed));
            assert_eq!(after("--setting-sources").as_deref(), Some("user"));
            assert_eq!(after("--plugin-dir").as_deref(), Some(dir.as_str()));
            let settings = after("--settings");
            if mode.skill_commands {
                assert_eq!(settings, None, "{argv:?}");
            } else {
                assert_eq!(
                    serde_json::from_str::<Value>(&settings.unwrap()).unwrap(),
                    json!({"disableSkillShellExecution": true})
                );
            }
        }
        let mut nowhere = skills.clone();
        nowhere.skills_dir = None;
        let mut argv = Vec::new();
        assert!(add_assistant(&mut argv, &environment, "/wd", &nowhere).is_err());
        assert!(argv.is_empty());

        // The tripwire lets `Skill` through only for a mode with skills.
        for (mode, ends) in [(&skills, false), (&AssistantMode::moneypenny(), true)] {
            let mut input =
                b"{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s-1\"}\n".to_vec();
            input.extend_from_slice(
                b"{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\
                  \"id\":\"t\",\"name\":\"Skill\",\"input\":{\"skill\":\"ai6:charts\"}}]}}\n",
            );
            input.extend_from_slice(b"{\"type\":\"result\",\"result\":\"done\"}\n");
            let run = restricted_run(input, restriction(false, Some(mode)));
            let kinds = std::iter::from_fn(|| run.next_event(400).unwrap())
                .map(|event| event.kind)
                .collect::<Vec<_>>();
            assert_eq!(kinds.contains(&"failed".to_owned()), ends, "{kinds:?}");
        }
    }

    #[test]
    fn skills_beside_scripts_share_one_settings_value() {
        let environment = assistant_environment();
        let mode = AssistantMode {
            interpreters: vec!["python3".to_owned()],
            files: vec!["personal".to_owned()],
            skills: vec!["charts".to_owned()],
            skills_dir: Some(
                std::env::temp_dir()
                    .join("conversation")
                    .join(".claude")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ..AssistantMode::moneypenny()
        };
        let mut argv = Vec::new();
        add_assistant(&mut argv, &environment, "/wd", &mode).unwrap();
        let flags: Vec<usize> = argv
            .iter()
            .enumerate()
            .filter(|(_, a)| *a == "--settings")
            .map(|(at, _)| at)
            .collect();
        assert_eq!(flags.len(), 1, "one --settings: {argv:?}");
        let settings: Value = serde_json::from_str(&argv[flags[0] + 1]).unwrap();
        assert_eq!(settings["sandbox"]["enabled"], true);
        assert_eq!(settings["disableSkillShellExecution"], true);
        let tools = &argv[argv.iter().position(|a| a == "--tools").unwrap() + 1];
        assert_eq!(tools, "Read,Write,Edit,Glob,Grep,Bash,Skill");
    }

    #[test]
    fn an_assistant_mode_the_handler_cannot_confine_is_refused() {
        let environment = assistant_environment();
        let mut skills = AssistantMode::moneypenny();
        skills.skills.push("pdf".to_owned());
        let mut wildcard = AssistantMode::moneypenny();
        wildcard.network.allowed_hosts.push("*".to_owned());
        let mut path = AssistantMode::moneypenny();
        path.interpreters.push("/bin/sh".to_owned());
        for mode in [skills, wildcard, path] {
            let mut argv = Vec::new();
            assert!(add_assistant(&mut argv, &environment, "/wd", &mode).is_err());
            assert!(argv.is_empty());
        }
        let mut argv = Vec::new();
        assert!(
            add_assistant(
                &mut argv,
                &BTreeMap::new(),
                "/wd",
                &AssistantMode::moneypenny()
            )
            .is_err(),
            "no endpoint in the environment"
        );
    }

    /// The working directory, an unreadable directory and the mode of a fixture: `policy` with
    /// `hosts`, `python3` when `scripts`, and her workspace's directories.
    #[allow(clippy::type_complexity)]
    fn script_mode(policy: &str, hosts: &[&str], scripts: bool) -> (String, String, AssistantMode) {
        let root = std::env::temp_dir().join("ai6-claude-fixture");
        let working_directory = root.join("conversation").to_string_lossy().into_owned();
        let home = root.join("home").to_string_lossy().into_owned();
        let mode = AssistantMode {
            interpreters: if scripts {
                vec!["python3".to_owned()]
            } else {
                Vec::new()
            },
            network: ai6::AssistantNetwork {
                policy: policy.to_owned(),
                allowed_hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
                ..Default::default()
            },
            files: vec!["personal".to_owned(), "scratch".to_owned()],
            read_only: vec![
                "shared".to_owned(),
                "CLAUDE.md".to_owned(),
                "AGENTS.md".to_owned(),
            ],
            ..AssistantMode::moneypenny()
        };
        (working_directory, home, mode)
    }

    /// The argv and environment Claude Code is started with for `mode`.
    fn started_with(
        working_directory: &str,
        mode: AssistantMode,
    ) -> (Vec<String>, BTreeMap<String, String>) {
        let mut environment = assistant_environment();
        environment.insert("ANTHROPIC_API_KEY".to_owned(), "model-key".to_owned());
        environment.insert("LANG".to_owned(), "C".to_owned());
        // The desk gives each conversation its own configuration directory; the handler denies
        // reading it and hides the variable from scripts.
        environment.insert(
            "CLAUDE_CONFIG_DIR".to_owned(),
            format!("{working_directory}.config"),
        );
        let terminal = ProcessTerminal::new();
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-assistant-fixture".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let started = handler
            .start(
                AgentStart {
                    mission_id: "assistant-conversation".parse().unwrap(),
                    agent_id: "moneypenny".to_owned(),
                    prompt: "Work it out.".to_owned(),
                    initial_context: Vec::new(),
                    working_directory: working_directory.to_owned(),
                    clearance: "desk".to_owned(),
                    environment,
                    model: None,
                    effort: None,
                    max_cost_micro_usd: None,
                    project_settings: false,
                    project_mcp: false,
                    answer_only: false,
                    assistant: Some(mode),
                    overlays: Default::default(),
                    loadout: Default::default(),
                    ledger: None,
                },
                terminal.clone().into_object(),
            )
            .unwrap();
        read_to_completion(&started);
        started.close().unwrap();
        let spec = terminal.specs.lock().unwrap().remove(0);
        (spec.argv, spec.env.unwrap())
    }

    fn flag(argv: &[String], flag: &str) -> Option<String> {
        argv.iter()
            .position(|a| a == flag)
            .map(|position| argv[position + 1].clone())
    }

    /// The `--settings` Claude Code is started with, parsed; `None` when none is passed.
    fn settings_of(argv: &[String]) -> Option<Value> {
        flag(argv, "--settings").map(|settings| serde_json::from_str(&settings).unwrap())
    }

    /// The string members of a JSON array.
    fn strings(value: &Value) -> Vec<String> {
        value
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .map(|item| item.as_str().unwrap_or_default().to_owned())
            .collect()
    }

    /// Each network policy with and without scripts, as code.claude.com/docs/en/sandboxing,
    /// /permissions and /settings-reference describe the flags and keys. Reads are denied
    /// everywhere but the working directory and the platform's paths an interpreter needs, and
    /// with no deny list nothing is refused, under `open` too.
    #[test]
    fn scripts_and_the_network_policy_give_exactly_their_tools_rules_and_sandbox() {
        let files = "mcp__moneypenny,Read,Glob,Grep,Edit(/personal/**),Edit(/scratch/**)";
        let dots = "Edit(**/.*),Edit(**/.*/**)";
        // (policy, hosts, scripts, --tools, --disallowedTools, --allowedTools, WebFetch off)
        let cases = [
            (
                "limited",
                &["docs.python.org", "*.pypi.org"][..],
                true,
                "Read,Write,Edit,Glob,Grep,Bash,WebFetch",
                format!("PowerShell,NotebookEdit,WebSearch,Task,Agent,TodoWrite,Skill,{dots}"),
                format!(
                    "{files},Bash(python3 *),WebFetch(domain:docs.python.org),\
                     WebFetch(domain:*.pypi.org)"
                ),
                false,
            ),
            (
                "limited",
                &["docs.python.org", "*.pypi.org"][..],
                false,
                "Read,Write,Edit,Glob,Grep,WebFetch",
                format!("Bash,PowerShell,NotebookEdit,WebSearch,Task,Agent,TodoWrite,Skill,{dots}"),
                format!("{files},WebFetch(domain:docs.python.org),WebFetch(domain:*.pypi.org)"),
                false,
            ),
            (
                "denied",
                &[][..],
                true,
                "Read,Write,Edit,Glob,Grep,Bash",
                format!(
                    "PowerShell,NotebookEdit,WebFetch,WebSearch,Task,Agent,TodoWrite,Skill,{dots}"
                ),
                format!("{files},Bash(python3 *)"),
                true,
            ),
            (
                "denied",
                &[][..],
                false,
                "Read,Write,Edit,Glob,Grep",
                format!(
                    "Bash,PowerShell,NotebookEdit,WebFetch,WebSearch,Task,Agent,TodoWrite,Skill,\
                     {dots}"
                ),
                files.to_owned(),
                true,
            ),
            (
                "open",
                &[][..],
                true,
                "Read,Write,Edit,Glob,Grep,Bash,WebFetch,WebSearch",
                format!("PowerShell,NotebookEdit,Task,Agent,TodoWrite,Skill,{dots}"),
                format!("{files},Bash(python3 *),WebFetch(domain:*),WebSearch"),
                false,
            ),
            (
                "open",
                &[][..],
                false,
                "Read,Write,Edit,Glob,Grep,WebFetch,WebSearch",
                format!("Bash,PowerShell,NotebookEdit,Task,Agent,TodoWrite,Skill,{dots}"),
                format!("{files},WebFetch(domain:*),WebSearch"),
                false,
            ),
        ];
        for (policy, hosts, scripts, tools, denied, allowed, fetch_off) in cases {
            let case = format!("{policy} {hosts:?} scripts={scripts}");
            let (working_directory, _home, mode) = script_mode(policy, hosts, scripts);
            let (argv, environment) = started_with(&working_directory, mode);
            assert_eq!(flag(&argv, "--tools").as_deref(), Some(tools), "{case}");
            assert_eq!(flag(&argv, "--permission-mode").as_deref(), Some("dontAsk"));
            assert_eq!(flag(&argv, "--disallowedTools"), Some(denied), "{case}");
            assert_eq!(flag(&argv, "--allowedTools"), Some(allowed), "{case}");
            assert_eq!(
                environment.get(DISABLE_WEB_FETCH_ENV).map(String::as_str),
                fetch_off.then_some("1"),
                "{case}"
            );
            // `--settings` is present when there is a sandbox (scripts) or a WebFetch gate
            // (any policy but `denied`); `denied` with no scripts has neither.
            let has_settings = scripts || policy != "denied";
            let settings = settings_of(&argv);
            assert_eq!(settings.is_some(), has_settings, "{case}");
            let Some(settings) = settings else {
                continue;
            };
            let under = |path: &str| {
                std::path::Path::new(&working_directory)
                    .join(path)
                    .to_string_lossy()
                    .into_owned()
            };
            if scripts {
                let fs = &settings["sandbox"]["filesystem"];
                assert_eq!(settings["sandbox"]["enabled"], json!(true), "{case}");
                assert_eq!(
                    settings["sandbox"]["failIfUnavailable"],
                    json!(true),
                    "{case}"
                );
                let deny_read = strings(&fs["denyRead"]);
                assert_eq!(deny_read[0], "/", "reads denied everywhere: {case}");
                let station =
                    programs::station_paths(std::path::Path::new(&working_directory), &[], &[]);
                assert!(!station.is_empty(), "{case}");
                for path in station {
                    let path = path.to_string_lossy().into_owned();
                    assert!(deny_read.contains(&path), "{case}: {path} denied again");
                }
                let allow_read = strings(&fs["allowRead"]);
                assert!(
                    allow_read.contains(&working_directory),
                    "{case}: {allow_read:?}"
                );
                for root in script_read_roots(std::env::consts::OS) {
                    assert!(allow_read.contains(&(*root).to_owned()), "{case}: {root}");
                }
                for wide in [
                    "/etc",
                    "/opt",
                    "/dev",
                    "/var",
                    "/Library",
                    "/proc",
                    "/private/var/db",
                ] {
                    assert!(
                        !allow_read.iter().any(|dir| dir == wide),
                        "{case}: {wide} is not re-opened whole"
                    );
                }
                assert_eq!(
                    strings(&fs["allowWrite"]),
                    [under("personal"), under("scratch")],
                    "{case}"
                );
                let deny_write = strings(&fs["denyWrite"]);
                for path in [
                    under("shared"),
                    under("CLAUDE.md"),
                    under("AGENTS.md"),
                    under(".claude"),
                    under(".git"),
                    under("personal/.git"),
                    under("scratch/.git"),
                ] {
                    assert!(deny_write.contains(&path), "{case}: {path}");
                }
                let listed: &[&str] = match policy {
                    "limited" => hosts,
                    "open" => &["*"],
                    _ => &[],
                };
                assert_eq!(
                    strings(&settings["sandbox"]["network"]["allowedDomains"]),
                    listed,
                    "{case}"
                );
                assert!(
                    strings(&settings["sandbox"]["network"]["deniedDomains"]).is_empty(),
                    "{case}: no deny list, nothing denied"
                );
                assert_eq!(
                    settings["sandbox"]["network"]["strictAllowlist"],
                    json!(true),
                    "{case}"
                );
                let hidden: Vec<String> = settings["sandbox"]["credentials"]["envVars"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|entry| entry["name"].as_str().unwrap().to_owned())
                    .collect();
                for name in [
                    "ANTHROPIC_API_KEY",
                    "AI6_MONEYPENNY_MCP_TOKEN",
                    "CLAUDE_CONFIG_DIR",
                ] {
                    assert!(hidden.contains(&name.to_owned()), "{case}: {name} hidden");
                }
                let files: Vec<String> = settings["sandbox"]["credentials"]["files"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|entry| entry["path"].as_str().unwrap().to_owned())
                    .collect();
                assert!(
                    files.iter().any(|path| path.ends_with(".config")),
                    "{case}: the config dir is a denied file: {files:?}"
                );
                assert_eq!(
                    settings["permissions"]["blockReadsOutsideWorkingDirectories"],
                    json!(true),
                    "{case}"
                );
            } else {
                assert!(
                    settings.get("sandbox").is_none(),
                    "no sandbox without scripts: {case}"
                );
            }
            // Every policy but `denied` gates WebFetch; with no deny list it passes none.
            let hooks = settings.pointer("/hooks/PreToolUse");
            if policy == "denied" {
                assert!(hooks.is_none(), "no WebFetch under denied: {case}");
            } else {
                let args = strings(&hooks.unwrap()[0]["hooks"][0]["args"]);
                assert_eq!(&args[..2], ["assistant", "web-gate"], "{case}");
                assert!(
                    !args.iter().any(|arg| arg == "--deny"),
                    "{case}: no deny list"
                );
                assert_eq!(
                    args.iter().any(|arg| arg == "--hosts"),
                    policy == "limited",
                    "{case}: an allow list only under limited"
                );
            }
            assert!(
                !argv
                    .iter()
                    .any(|a| a.contains("conversation-token") || a.contains("model-key")),
                "secrets stay out of the command line: {case}"
            );
        }
    }

    /// Without a workspace, scripts and the web still get their tools, and an assistant whose
    /// network reaches no host and runs no script keeps `--tools=` with no permission mode.
    #[test]
    fn scripts_without_a_workspace_and_a_mode_with_nothing_built_in() {
        let mode = AssistantMode {
            interpreters: vec!["python3".to_owned(), "node".to_owned()],
            network: ai6::AssistantNetwork {
                policy: "limited".to_owned(),
                allowed_hosts: vec!["docs.python.org".to_owned()],
                ..Default::default()
            },
            ..AssistantMode::moneypenny()
        };
        let (argv, environment) = started_with("/conversation", mode);
        assert_eq!(flag(&argv, "--tools").as_deref(), Some("Bash,WebFetch"));
        assert_eq!(
            flag(&argv, "--allowedTools").as_deref(),
            Some("mcp__moneypenny,Bash(python3 *),Bash(node *),WebFetch(domain:docs.python.org)")
        );
        assert!(
            !flag(&argv, "--disallowedTools")
                .unwrap()
                .contains("Edit(**/.*)")
        );
        let settings: Value = serde_json::from_str(&flag(&argv, "--settings").unwrap()).unwrap();
        // No workspace: nothing writable, but reads are still denied everywhere but the system
        // directories, and the WebFetch gate still applies.
        assert_eq!(settings["sandbox"]["filesystem"]["allowWrite"], json!([]));
        assert_eq!(settings["sandbox"]["filesystem"]["denyRead"][0], json!("/"));
        let allow_read = strings(&settings["sandbox"]["filesystem"]["allowRead"]);
        for root in script_read_roots(std::env::consts::OS) {
            assert!(allow_read.contains(&(*root).to_owned()), "{root}");
        }
        assert!(
            settings.pointer("/hooks/PreToolUse").is_some(),
            "the web gate"
        );
        assert_eq!(environment.get(DISABLE_WEB_FETCH_ENV), None);

        let (argv, environment) = started_with("/conversation", AssistantMode::moneypenny());
        assert!(argv.iter().any(|a| a == "--tools="), "{argv:?}");
        assert_eq!(flag(&argv, "--permission-mode"), None);
        assert_eq!(flag(&argv, "--settings"), None);
        assert_eq!(
            environment.get(DISABLE_WEB_FETCH_ENV).map(String::as_str),
            Some("1"),
            "limited with no host reaches nothing"
        );
    }

    #[test]
    fn managed_settings_are_found_in_each_platforms_system_directory() {
        let only = |wanted: &'static str| move |path: &std::path::Path| path.ends_with(wanted);
        assert_eq!(
            managed_settings_at("linux", only("managed-settings.json")),
            Some(std::path::PathBuf::from(
                "/etc/claude-code/managed-settings.json"
            ))
        );
        assert_eq!(
            managed_settings_at("macos", only("managed-settings.d")),
            Some(
                std::path::Path::new("/Library/Application Support/ClaudeCode")
                    .join("managed-settings.d")
            )
        );
        assert!(managed_settings_at("windows", only("managed-settings.json")).is_some());
        assert_eq!(
            managed_settings_at("linux", |_: &std::path::Path| false),
            None
        );
        assert_eq!(
            managed_settings_at("freebsd", |_: &std::path::Path| true),
            None
        );
    }

    /// Reads are denied everywhere but the sandbox's own relay sockets in `/tmp`, and, with a
    /// temporary directory of the Run's own, the relay sockets there, by name: the whole
    /// directory is not re-opened (that covers the writable `$TMPDIR` read-only and `bwrap`
    /// fails to start).
    #[test]
    fn the_network_relay_sockets_are_the_only_temp_paths_reopened() {
        let (working_directory, _, mode) = script_mode("limited", &["docs.python.org"], true);
        let mut environment = assistant_environment();
        let base = std::env::temp_dir()
            .join("conv.t")
            .to_string_lossy()
            .into_owned();
        environment.insert("CLAUDE_CODE_TMPDIR".to_owned(), base.clone());
        let settings =
            Value::Object(script_settings(&mode, &working_directory, &environment).unwrap());
        let allow_read = strings(&settings["sandbox"]["filesystem"]["allowRead"]);
        let under = |name: &str| {
            std::path::Path::new(&base)
                .join(name)
                .to_string_lossy()
                .into_owned()
        };
        assert!(
            allow_read.contains(&under("claude-http-*.sock")),
            "{allow_read:?}"
        );
        assert!(
            allow_read.contains(&under("srt-mux-*.sock")),
            "{allow_read:?}"
        );
        assert!(
            !allow_read.contains(&base),
            "not the whole directory: {allow_read:?}"
        );
        if cfg!(target_os = "linux") {
            assert!(allow_read.contains(&"/tmp/claude-http-*.sock".to_owned()));
            assert!(!allow_read.contains(&"/tmp".to_owned()), "not all of /tmp");
        }
    }

    /// A deny list reaches the sandbox as the names and single addresses it holds and the
    /// WebFetch gate whole; with scripts that reach a host, a network or a range category is
    /// refused, since the sandbox's proxy matches names and single addresses only (measured with
    /// Claude Code 2.1.310: `127.0.0.0/8` in `deniedDomains` left `127.0.0.2` reachable).
    #[test]
    fn a_deny_list_reaches_the_sandbox_and_the_gate_and_a_range_with_scripts_is_refused() {
        let (working_directory, _, mut mode) = script_mode("open", &[], true);
        mode.network.denied = vec![
            "metadata".to_owned(),
            "intranet.example".to_owned(),
            "192.0.2.7".to_owned(),
        ];
        let (argv, _) = started_with(&working_directory, mode.clone());
        let settings = settings_of(&argv).unwrap();
        assert_eq!(
            strings(&settings["sandbox"]["network"]["deniedDomains"]),
            [
                "169.254.169.254",
                "192.0.2.7",
                "[fd00:ec2::254]",
                "intranet.example",
                "metadata.google.internal",
            ]
        );
        let args = strings(&settings.pointer("/hooks/PreToolUse").unwrap()[0]["hooks"][0]["args"]);
        let at = args.iter().position(|arg| arg == "--deny").unwrap();
        assert_eq!(args[at + 1], "metadata,intranet.example,192.0.2.7");

        for range in ["loopback", "private", "10.0.0.0/8"] {
            let mut ranged = mode.clone();
            ranged.network.denied = vec![range.to_owned()];
            let mut argv = Vec::new();
            let error = add_assistant(
                &mut argv,
                &assistant_environment(),
                &working_directory,
                &ranged,
            )
            .unwrap_err();
            assert!(
                error.to_string().contains("by name and by single address"),
                "{range}: {error}"
            );
            // Without scripts only the gate holds the list, and it resolves names itself.
            ranged.interpreters.clear();
            let mut argv = Vec::new();
            add_assistant(
                &mut argv,
                &assistant_environment(),
                &working_directory,
                &ranged,
            )
            .unwrap();
            // A network that reaches nothing cannot reach a range either.
            let mut quiet = mode.clone();
            quiet.network.policy = "denied".to_owned();
            quiet.network.denied = vec![range.to_owned()];
            let mut argv = Vec::new();
            add_assistant(
                &mut argv,
                &assistant_environment(),
                &working_directory,
                &quiet,
            )
            .unwrap();
        }
    }

    /// A variable `credentials.envVars` cannot name would reach scripts, so the start is
    /// refused rather than the variable silently left visible.
    #[test]
    fn an_environment_variable_the_sandbox_cannot_hide_is_refused() {
        let (working_directory, _, mode) = script_mode("limited", &[], true);
        let mut environment = assistant_environment();
        environment.insert("SECRET-TOKEN".to_owned(), "x".to_owned());
        let mut argv = Vec::new();
        let error = add_assistant(&mut argv, &environment, &working_directory, &mode).unwrap_err();
        assert!(error.to_string().contains("SECRET-TOKEN"), "{error}");
        let mut unsandboxed = mode.clone();
        unsandboxed.unsandboxed = true;
        let mut argv = Vec::new();
        add_assistant(&mut argv, &environment, &working_directory, &unsandboxed).unwrap();
    }

    /// The configuration directory the desk sets is denied to scripts twice over: it is not in
    /// `allowRead` (reads are denied everywhere else), and it is a `credentials.files` deny
    /// entry, so a stored login and other conversations' transcripts stay unreadable.
    #[test]
    fn the_config_directory_is_denied_to_scripts() {
        let (working_directory, _, mode) = script_mode("denied", &[], true);
        let (argv, _) = started_with(&working_directory, mode);
        let settings: Value = serde_json::from_str(&flag(&argv, "--settings").unwrap()).unwrap();
        let allow_read = strings(&settings["sandbox"]["filesystem"]["allowRead"]);
        let config = format!("{working_directory}.config");
        assert!(
            !allow_read.contains(&config),
            "the config dir is not readable: {allow_read:?}"
        );
        let files: Vec<String> = settings["sandbox"]["credentials"]["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["path"].as_str().unwrap().to_owned())
            .collect();
        assert!(
            files.contains(&config),
            "the config dir is a denied file: {files:?}"
        );
    }

    /// With `unsandboxed`, scripts run with the sandbox off; Bash is still allowed only for
    /// the interpreters.
    #[test]
    fn unsandboxed_scripts_turn_the_sandbox_off_and_keep_the_interpreter_rules() {
        let (working_directory, _, mut mode) = script_mode("limited", &[], true);
        mode.unsandboxed = true;
        let (argv, _) = started_with(&working_directory, mode);
        let settings: Value = serde_json::from_str(&flag(&argv, "--settings").unwrap()).unwrap();
        assert_eq!(
            settings,
            json!({
                "sandbox": { "enabled": false },
                "permissions": { "blockReadsOutsideWorkingDirectories": true }
            })
        );
        assert!(
            flag(&argv, "--allowedTools")
                .unwrap()
                .contains("Bash(python3 *)")
        );
    }

    #[test]
    fn the_sandbox_is_found_on_macos_and_on_linux_with_bwrap_and_socat() {
        let bin = std::env::temp_dir().join(format!("ai6-claude-sandbox-{}", std::process::id()));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("bwrap"), "").unwrap();
        let path = Some(std::env::join_paths([&bin]).unwrap());
        let missing = script_sandbox_missing("linux", path.clone()).unwrap();
        assert!(
            missing.contains("socat") && !missing.contains("bwrap and"),
            "{missing}"
        );
        std::fs::write(bin.join("socat"), "").unwrap();
        assert_eq!(script_sandbox_missing("linux", path.clone()), None);
        assert!(script_sandbox_missing("linux", None).is_some());
        assert_eq!(script_sandbox_missing("macos", None), None);
        let windows = script_sandbox_missing("windows", path).unwrap();
        assert!(windows.contains("native Windows"), "{windows}");
        assert!(script_sandbox_missing("freebsd", None).is_some());
        std::fs::remove_dir_all(&bin).unwrap();
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let here = handler.assistant_scripts(BTreeMap::new()).unwrap();
        if cfg!(windows) {
            assert!(here.is_some());
        }
    }

    #[test]
    fn an_assistant_may_call_the_built_in_tools_its_mode_offers_and_no_other() {
        let (_, _, scripts) = script_mode("limited", &["docs.python.org"], true);
        let (_, _, denied) = script_mode("denied", &[], false);
        let (_, _, open) = script_mode("open", &[], false);
        for (mode, tool, ends) in [
            (scripts.clone(), "Bash", false),
            (scripts.clone(), "WebFetch", false),
            (scripts, "WebSearch", true),
            (denied.clone(), "Bash", true),
            (denied, "WebFetch", true),
            (open.clone(), "WebSearch", false),
            (open, "PowerShell", true),
        ] {
            let mut input =
                b"{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s-1\"}\n".to_vec();
            input.extend_from_slice(
                format!(
                    "{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"tool_use\",\
                     \"id\":\"t\",\"name\":\"{tool}\",\"input\":{{}}}}]}}}}\n"
                )
                .as_bytes(),
            );
            input.extend_from_slice(b"{\"type\":\"result\",\"result\":\"done\"}\n");
            let run = restricted_run(input, restriction(false, Some(&mode)));
            let kinds = std::iter::from_fn(|| run.next_event(400).unwrap())
                .map(|event| event.kind)
                .collect::<Vec<_>>();
            assert_eq!(
                kinds.contains(&"failed".to_owned()),
                ends,
                "{tool} under {:?} with {:?}: {kinds:?}",
                mode.network.policy,
                mode.interpreters
            );
        }
    }

    #[test]
    fn without_a_theater_server_claude_keeps_its_own_tools() {
        let mut argv = vec!["claude".to_owned()];
        add_mcp(&mut argv, &BTreeMap::new());
        assert_eq!(argv, ["claude"]);
    }

    /// The shape Claude Code 2.1 prints for a finished turn. The field names follow its
    /// stream-json output; the figures are invented.
    fn result_with_usage() -> Value {
        json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "result": "done",
            "session_id": "claude-session-7",
            "total_cost_usd": 0.0123456,
            "usage": {
                "input_tokens": 12,
                "output_tokens": 345,
                "cache_creation_input_tokens": 6789,
                "cache_read_input_tokens": 101112
            }
        })
    }

    #[test]
    fn a_result_reports_tokens_and_cost_as_running_totals() {
        let event = decode_event(&result_with_usage(), b"{}".to_vec()).unwrap();
        assert_eq!(event.kind, "completed");
        let spend = event.report.unwrap().spend.unwrap();
        assert_eq!(
            (
                spend.input,
                spend.output,
                spend.cache_read,
                spend.cache_write,
                spend.cost_micro_usd
            ),
            (12, 345, 101_112, 6_789, Some(12_346))
        );
    }

    #[test]
    fn only_a_result_carries_usage_and_a_cost_alone_is_enough() {
        let assistant = json!({ "type": "assistant", "usage": { "input_tokens": 5 } });
        assert_eq!(spend_of(&assistant), None);
        let bare = json!({ "type": "result", "result": "ok" });
        assert_eq!(spend_of(&bare), None);
        let cost_only = json!({ "type": "result", "total_cost_usd": 1.5 });
        let usage = spend_of(&cost_only).unwrap();
        assert_eq!((usage.input, usage.cost_micro_usd), (0, Some(1_500_000)));
    }

    #[test]
    fn a_429_that_states_its_wait_carries_it_as_retry_after() {
        let (limit, _) = decode_limit(&json!({
            "type": "result",
            "is_error": true,
            "api_error_status": 429,
            "result": "API Error: Request rejected (429) - quota exceeded, retry after 90 seconds",
        }))
        .expect("a limit");
        assert_eq!(limit.retry_after, Some(std::time::Duration::from_secs(90)));
    }

    #[test]
    fn an_assistant_message_names_the_tools_it_calls() {
        let value = json!({
            "type": "assistant",
            "message": { "content": [
                { "type": "text", "text": "Fetching the page" },
                { "type": "tool_use", "id": "toolu_1", "name": "WebFetch", "input": {} },
                { "type": "tool_use", "id": "toolu_2", "name": "mcp__ai6-cables__read_cables", "input": {} }
            ] }
        });
        let event = decode_event(&value, b"{}".to_vec()).unwrap();
        assert_eq!(event.kind, "tool");
        assert_eq!(event.text.as_deref(), Some("Fetching the page"));
        assert_eq!(event.tools, ["WebFetch", "mcp__ai6-cables__read_cables"]);
        let plain = json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": "hi" }] } });
        let event = decode_event(&plain, b"{}".to_vec()).unwrap();
        assert_eq!((event.kind.as_str(), event.tools.len()), ("text", 0));
        // Blocks the Messages API runs itself (platform.claude.com/docs, advisor tool and MCP
        // connector): `server_tool_use`, `mcp_tool_use`. Their results are not calls.
        let server = json!({
            "type": "assistant",
            "message": { "content": [
                { "type": "server_tool_use", "id": "srvtoolu_1", "name": "advisor", "input": {} },
                { "type": "advisor_tool_result", "tool_use_id": "srvtoolu_1", "content": {} },
                { "type": "mcp_tool_use", "id": "mcptoolu_1", "name": "echo", "server_name": "x" }
            ] }
        });
        let event = decode_event(&server, b"{}".to_vec()).unwrap();
        assert_eq!(event.kind, "tool");
        assert_eq!(
            event.tools,
            ["server_tool_use:advisor", "mcp_tool_use:echo"]
        );
    }

    #[test]
    fn a_server_side_tool_call_ends_a_restricted_run() {
        for (block, named) in [
            (
                r#"{"type":"server_tool_use","id":"srvtoolu_1","name":"advisor","input":{}}"#,
                "server_tool_use:advisor",
            ),
            (
                r#"{"type":"mcp_tool_use","id":"mcptoolu_1","name":"board","server_name":"moneypenny"}"#,
                "mcp_tool_use:board",
            ),
            (
                r#"{"type":"web_search_tool_result","tool_use_id":"srvtoolu_1","content":[]}"#,
                "web_search_tool_result",
            ),
            (
                r#"{"type":"code_execution_tool_result","tool_use_id":"srvtoolu_2"}"#,
                "code_execution_tool_result",
            ),
            (
                r#"{"type":"container_upload","file_id":"f"}"#,
                "container_upload",
            ),
            (r#"{"text":"no type"}"#, "untyped"),
        ] {
            let mut input =
                b"{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s-1\"}\n".to_vec();
            input.extend_from_slice(
                format!("{{\"type\":\"assistant\",\"message\":{{\"content\":[{block}]}}}}\n")
                    .as_bytes(),
            );
            input.extend_from_slice(b"{\"type\":\"result\",\"result\":\"done\"}\n");
            let run = restricted_run(
                input,
                restriction(false, Some(&AssistantMode::moneypenny())),
            );
            let kinds = std::iter::from_fn(|| run.next_event(400).unwrap())
                .map(|event| (event.kind, event.text.unwrap_or_default()))
                .collect::<Vec<_>>();
            assert_eq!(kinds.len(), 2, "{block}: {kinds:?}");
            assert_eq!(kinds[1].0, "failed");
            assert!(kinds[1].1.contains(named), "{}", kinds[1].1);
        }
    }

    /// Prose, reasoning and an allowed call pass the tripwire.
    #[test]
    fn expected_blocks_keep_a_restricted_run_going() {
        let message = json!({"type": "assistant", "message": {"content": [
            {"type": "thinking", "thinking": "hm"},
            {"type": "redacted_thinking", "data": "x"},
            {"type": "text", "text": "ok"},
            {"type": "tool_use", "id": "t", "name": "mcp__moneypenny__board", "input": {}},
        ]}});
        assert!(unexpected_blocks(&message).is_empty());
        let run = restricted_run(
            Vec::new(),
            restriction(false, Some(&AssistantMode::moneypenny())),
        );
        let event = decode_event(&message, Vec::new()).unwrap();
        assert!(run.shared.tripped(&event, &message).is_none());
    }

    #[test]
    fn a_limit_error_result_keeps_its_usage() {
        let mut value = result_with_usage();
        value["is_error"] = json!(true);
        value["result"] = json!("Claude AI usage limit reached|1790000000");
        let event = decode_event(&value, b"{}".to_vec()).unwrap();
        assert_eq!(event.kind, LIMIT_EVENT);
        assert_eq!(event.report.unwrap().spend.unwrap().output, 345);
    }

    #[test]
    fn claude_code_learns_its_usage_only_from_a_turn() {
        let handler = ClaudeHandler::try_from(ClaudeConfig::default()).unwrap();
        let support = handler.usage_support().unwrap();
        assert!(support.needs_turn, "a Station never asks it to read one");
        assert!(!support.needs_session);
        assert!(support.spend);
        assert_eq!(support.sources, [UsageSource::Reported]);
    }

    #[test]
    fn a_spend_ceiling_is_passed_as_max_budget_usd() {
        let mut argv = vec!["claude".to_owned()];
        add_budget(&mut argv, Some(2_500_007));
        assert_eq!(argv[1..], ["--max-budget-usd", "2.500007"]);
        let mut none = vec!["claude".to_owned()];
        add_budget(&mut none, None);
        assert_eq!(none.len(), 1);
    }

    fn overlay_skill(name: &str, native: bool) -> ai6::OverlaySkill {
        ai6::OverlaySkill {
            name: name.to_owned(),
            overlay: "tools".to_owned(),
            description: "Does a thing.".to_owned(),
            path: format!("/store/tools/skills/{name}"),
            native,
        }
    }

    fn mission_argv(overlays: &RunOverlays, commands: bool) -> Vec<String> {
        let mut argv = Vec::new();
        add_settings(
            &mut argv,
            &cable_environment(),
            "wd",
            Mode {
                project_settings: false,
                project_mcp: false,
                answer_only: false,
                commands,
                reads_only: false,
            },
            &ClaudeSettings::default(),
            None,
            overlays,
        )
        .unwrap();
        argv
    }

    /// Measured with Claude Code 2.1.318 against a loopback stand-in for the API: under these flags
    /// the plugin's skills were listed in the request and launched, at `field` and at `desk`.
    #[test]
    fn a_missions_overlay_skills_load_from_the_plugin_directory_under_its_rules() {
        let overlays = RunOverlays {
            roots: vec!["/store/tools".to_owned()],
            skills: vec![overlay_skill("review", true), overlay_skill("audit", false)],
            plugin_dir: Some("/store/plugin".to_owned()),
            ..RunOverlays::default()
        };
        for commands in [true, false] {
            let argv = mission_argv(&overlays, commands);
            let (offered, _, allowed) = field_flags(&argv);
            assert!(offered.split(',').any(|tool| tool == "Skill"), "{offered}");
            assert!(allowed.contains("Skill(ai6:review)"), "{allowed}");
            assert!(
                !allowed.contains("audit"),
                "a routed skill is no rule: {allowed}"
            );
            assert_eq!(
                flag(&argv, "--plugin-dir").as_deref(),
                Some("/store/plugin")
            );
            let settings = settings_of(&argv).unwrap();
            assert_eq!(settings["disableSkillShellExecution"], json!(true));
            assert!(settings["hooks"]["PreToolUse"].is_array(), "the gate stays");
        }
        // What it does not load itself is named in its context.
        let context = overlays.with_routing(&["standing".to_owned()], true);
        assert_eq!(context.len(), 2);
        assert!(
            context[1].contains("/store/tools/skills/audit/SKILL.md"),
            "{context:?}"
        );
        assert!(!context[1].contains("review"), "{context:?}");
    }

    fn overlay_hook(event: &str, refuse: bool) -> ai6::RunHook {
        ai6::RunHook {
            overlay: "guard".to_owned(),
            event: event.to_owned(),
            argv: vec!["sh".to_owned(), "/store/guard/hook.sh".to_owned()],
            root: "/store/guard".to_owned(),
            state: "/state/guard".to_owned(),
            session: "run-1".to_owned(),
            select: None,
            sets: Vec::new(),
            timeout: 7,
            refuse,
        }
    }

    /// Each Claude Code event gets one entry running `ai6 overlay-hook` with that event's hooks,
    /// beside the green ink gate's, never in place of it.
    #[test]
    fn a_missions_overlay_hooks_are_claude_code_hooks_beside_the_green_ink_gate() {
        let overlays = RunOverlays {
            hooks: vec![
                overlay_hook("pre-tool", true),
                overlay_hook("session-start", false),
                overlay_hook("pre-tool", false),
                overlay_hook("cd", false),
            ],
            ..RunOverlays::default()
        };
        let argv = mission_argv(&overlays, true);
        let settings = settings_of(&argv).unwrap();
        assert_eq!(settings["disableAllHooks"], json!(false));
        let pre_tool = settings["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(
            pre_tool.len(),
            2,
            "the gate and the overlays': {pre_tool:?}"
        );
        assert_eq!(
            pre_tool[0]["matcher"], "Bash|PowerShell",
            "the gate is first"
        );
        let entry = &pre_tool[1];
        assert_eq!(entry["matcher"], "*");
        let command = &entry["hooks"][0];
        assert_eq!(command["onFailure"], "block", "a guard fails closed");
        assert_eq!(command["timeout"], 7 + 7 + 5);
        let args: Vec<&str> = command["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|arg| arg.as_str().unwrap())
            .collect();
        assert_eq!(
            &args[..4],
            ["overlay-hook", "--harness", "claude-code", "--hooks"]
        );
        let hooks: Vec<ai6::RunHook> = serde_json::from_str(args[4]).unwrap();
        assert_eq!(hooks.len(), 2);
        assert!(hooks.iter().all(|hook| hook.event == "pre-tool"));
        let start = &settings["hooks"]["SessionStart"][0]["hooks"][0];
        assert!(start.get("onFailure").is_none());
        assert!(
            settings["hooks"]["SessionStart"][0]
                .get("matcher")
                .is_none()
        );
        assert!(
            settings["hooks"].get("CwdChanged").is_none(),
            "an event Claude Code has no hook for is not invented"
        );
    }

    #[test]
    fn a_mission_with_no_overlay_hook_has_only_the_gate() {
        let argv = mission_argv(&RunOverlays::default(), true);
        let settings = settings_of(&argv).unwrap();
        assert_eq!(settings["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
        assert!(settings["hooks"].get("SessionStart").is_none());
    }

    #[test]
    fn a_mission_with_no_overlay_skill_is_offered_no_skill_tool() {
        for overlays in [
            RunOverlays::default(),
            RunOverlays {
                roots: vec!["/store/tools".to_owned()],
                skills: vec![overlay_skill("audit", false)],
                plugin_dir: None,
                ..RunOverlays::default()
            },
        ] {
            let argv = mission_argv(&overlays, true);
            let (offered, _, allowed) = field_flags(&argv);
            assert!(!offered.contains("Skill"), "{offered}");
            assert!(!allowed.contains("Skill"), "{allowed}");
            assert_eq!(flag(&argv, "--plugin-dir"), None);
            assert_eq!(
                settings_of(&argv).unwrap()["disableSkillShellExecution"],
                Value::Null
            );
        }
    }

    /// The flags Claude Code was launched with for a start with `loadout`, or why it was refused.
    fn launched_with(
        loadout: ai6::RunLoadout,
        clearance: &str,
        environment: BTreeMap<String, String>,
    ) -> Result<Vec<String>, ProviderError> {
        let spec = Arc::new(Mutex::new(None));
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-test".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let mut request = start_request("", None);
        request.loadout = loadout;
        request.clearance = clearance.to_owned();
        request.environment = environment;
        handler.start(
            request,
            HeldTerminal {
                spec: spec.clone(),
                input: Vec::new(),
                writes: Arc::default(),
                hold: Arc::new(AtomicBool::new(true)),
            }
            .into_object(),
        )?;
        let argv = spec.lock().unwrap().clone().unwrap().argv;
        Ok(argv)
    }

    fn files_server(deny: &[&str]) -> ai6::LoadoutMcp {
        ai6::LoadoutMcp {
            name: "files".to_owned(),
            command: vec!["mcp-files".to_owned(), "$WORKTREE".to_owned()],
            deny: deny.iter().map(|tool| (*tool).to_owned()).collect(),
        }
    }

    #[test]
    fn a_missions_loadout_server_is_started_allowed_and_kept_from_its_denied_tools() {
        let loadout = ai6::RunLoadout {
            mcp_servers: vec![files_server(&["delete"])],
            ..ai6::RunLoadout::default()
        };
        let argv = launched_with(loadout, "field", BTreeMap::new()).unwrap();
        let config: Value = serde_json::from_str(&flag(&argv, "--mcp-config").unwrap()).unwrap();
        assert_eq!(config["mcpServers"]["files"]["command"], "mcp-files");
        assert_eq!(config["mcpServers"]["files"]["args"][0], "/work");
        let (_, denied, allowed) = field_flags(&argv);
        assert!(
            allowed.split(',').any(|rule| rule == "mcp__files"),
            "{allowed}"
        );
        assert!(
            denied.split(',').any(|rule| rule == "mcp__files__delete"),
            "{denied}"
        );
        // The positive control: with no loadout there is neither.
        let argv = launched_with(ai6::RunLoadout::default(), "field", BTreeMap::new()).unwrap();
        assert_eq!(flag(&argv, "--mcp-config"), None);
    }

    #[test]
    fn a_loadout_server_on_a_run_that_works_through_a_theater_is_refused_with_the_reason() {
        let loadout = ai6::RunLoadout {
            mcp_servers: vec![files_server(&[])],
            ..ai6::RunLoadout::default()
        };
        let environment = BTreeMap::from([
            (
                "AI6_THEATER_MCP_URL".to_owned(),
                "http://127.0.0.1:1/mcp".to_owned(),
            ),
            ("AI6_THEATER_MCP_TOKEN".to_owned(), "t".to_owned()),
        ]);
        let Err(error) = launched_with(loadout, "field", environment) else {
            panic!("the server would start on the Station");
        };
        assert!(error.to_string().contains("Theater"), "{error}");
    }

    #[test]
    fn a_loadout_handed_to_a_run_that_reads_only_is_refused_not_dropped() {
        let loadout = ai6::RunLoadout {
            mcp_servers: vec![files_server(&[])],
            ..ai6::RunLoadout::default()
        };
        assert!(launched_with(loadout, ai6::READ_CLEARANCE, BTreeMap::new()).is_err());
    }

    #[test]
    fn start_with_a_codex_ledger_writes_a_claude_transcript_and_resumes_it() {
        let config_dir = tempfile::tempdir().unwrap();
        let session = "7a1f0d3e-0c11-4a55-9d1e-2f6c4b8a9e10";
        let ledger = ai6::StartLedger::from_text(&format!("{}\n", [r#"{"format":"coqui-acp-history","version":1,"id":"5f0f6d6e-3f3c-4f1a-8a52-1c1e6f0b9a77","origin":{"harness":"codex"}}"#,
                r#"{"method":"session/prompt","params":{"prompt":[{"type":"text","text":"fix the parser"}]}}"#,
                // The tool call as the Station records it: its title, no input or output.
                r#"{"method":"session/update","params":{"update":{"sessionUpdate":"tool_call","toolCallId":"ai6-call-1","title":"Read","kind":"other","status":"completed"}}}"#,
                r#"{"method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"done"}}}}"#,
                r#"{"method":"history/turn_end","params":{"stopReason":"end_turn"}}"#,
            ].join("\n"))).unwrap()
        .with_session(session);
        let spec = Arc::new(Mutex::new(None));
        let writes = Arc::new(Mutex::new(Vec::new()));
        let hold = Arc::new(AtomicBool::new(false));
        let terminal = HeldTerminal {
            spec: spec.clone(),
            input: format!(
                "{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"{session}\"}}\n"
            )
            .into_bytes(),
            writes: writes.clone(),
            hold,
        };
        let handler = ClaudeHandler::try_from(ClaudeConfig {
            executable: "claude-test".to_owned(),
            ..ClaudeConfig::default()
        })
        .unwrap();
        let mut request = start_request("continue", None);
        request.working_directory = "/work".to_owned();
        request.environment.insert(
            "CLAUDE_CONFIG_DIR".to_owned(),
            config_dir.path().to_string_lossy().into_owned(),
        );
        request.ledger = Some(ledger);
        let run = handler.start(request, terminal.into_object()).unwrap();

        let spec = spec.lock().unwrap().clone().unwrap();
        assert!(
            spec.argv
                .iter()
                .any(|arg| arg == &format!("--resume={session}")),
            "{:?}",
            spec.argv
        );
        let event = run.next_event(2_000).unwrap().unwrap();
        assert_eq!(event.kind, "system");
        assert_eq!(run.session_id().unwrap().as_deref(), Some(session));

        let mut transcripts = Vec::new();
        for entry in std::fs::read_dir(config_dir.path().join("projects")).unwrap() {
            for file in std::fs::read_dir(entry.unwrap().path()).unwrap() {
                transcripts.push(file.unwrap().path());
            }
        }
        assert_eq!(transcripts.len(), 1, "{transcripts:?}");
        let body = std::fs::read_to_string(&transcripts[0]).unwrap();
        assert!(body.contains("fix the parser"), "{body}");
        assert!(body.contains("Read"), "the tool call by its title: {body}");
    }
}
